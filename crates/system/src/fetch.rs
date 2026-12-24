//! The download of a system's release (D247 Q8, step 4): its archive from
//! its publisher, at the `url` of the system's `system.toml`, and of it
//! the files the system names.
//!
//! A download is the user's word: `ferrite systems fetch <system>`,
//! `--fetch`, or yes to a question on a terminal; and the Support
//! Element's fetchRelease and addImage, which take a system built into
//! Ferrite only. Ferrite offers no release itself.
//!
//! [`fetch`] writes the archive beside its place in the storage root
//! `downloads`, as `.<system>-<version>.part`, which it holds locked, so
//! that a second fetch of the release is refused, and what a fetch that
//! was killed left is written over; nothing is written through a link. A
//! file system with too little room for both is refused first ([`room`]).
//! It takes HTTPS only, after a redirect too, never more than the
//! `archive_size` bytes that `system.toml` names, and unpacks nothing
//! before the archive has the SHA-256 it names. Then it unpacks the files
//! of the system, and only those (N4),
//! as `.<system>-<version>.new`: each a plain file in the archive, of its
//! size and its SHA-256, written as a new file without a bit of the
//! archive's (no exec, no setuid). That directory is renamed to
//! `<system>-<version>`, and the archive is removed. What fails, and what
//! is cancelled, leaves nothing.
//!
//! The certificates are the host's own (rustls-platform-verifier), so
//! that a company's or a test's authority that the host trusts is
//! trusted here; TLS is rustls with ring, never aws-lc-rs.

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use ferrite_command::message::{Message, number};
use ferrite_media::sha256 as sha;

use crate::space;
use crate::storage;
use crate::system::{ReleaseFile, System};

/// How long a connection may take, with TLS.
const CONNECT: Duration = Duration::from_secs(30);
/// How long the server may send nothing.
const SILENCE: Duration = Duration::from_secs(60);
/// The least that has to come in each [`WINDOW`], some 17 KiB a second: a
/// server that sends a byte now and then does not hold a fetch forever.
const LEAST: u64 = 1 << 20;
const WINDOW: Duration = Duration::from_secs(60);
/// How soon a cancel is seen while nothing comes.
const LOOK: Duration = Duration::from_millis(100);
/// The redirects followed, as GitHub's of a release file to its storage.
const REDIRECTS: u32 = 5;
/// The bytes between two messages of the progress.
const STEP: u64 = 64 << 20;

/// Why a release was not fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The system names no `url`: its publisher's page has the archive.
    NotFetchable(String),
    /// The release is there already, in this directory.
    There(PathBuf),
    /// Another process, or another job of this one, fetches it now.
    Busy(String),
    /// Cancelled; nothing is left of it.
    Cancelled,
    /// It failed; nothing is left of it.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::There(dir) => write!(
                f,
                "{}: there already; remove it to fetch the release again",
                dir.display()
            ),
            Self::Cancelled => write!(f, "the download was cancelled; nothing is left of it"),
            Self::NotFetchable(e) | Self::Busy(e) | Self::Failed(e) => write!(f, "{e}"),
        }
    }
}

/// What a fetch asks and tells its caller.
pub struct Caller<'a> {
    /// The version of Ferrite, for the request's `User-Agent`, which
    /// names nothing else.
    pub version: &'a str,
    /// Whether to end, asked at each part received or unpacked, and ten
    /// times a second while nothing comes.
    pub cancelled: &'a dyn Fn() -> bool,
    /// The bytes of the archive fetched so far, and all of them.
    pub progress: &'a mut dyn FnMut(u64, u64),
    /// The messages (FE0830I).
    pub out: &'a mut dyn FnMut(Message),
}

/// Whether the release of `system` can be fetched: its `system.toml`
/// names the archive's `url`.
pub fn fetchable(system: &System) -> bool {
    system.manifest.url.is_some()
}

/// The bytes of the files of `system` once they are unpacked.
pub fn unpacked(system: &System) -> u64 {
    let sizes = system.manifest.files.iter().map(|f| f.size);
    sizes.fold(0, u64::saturating_add)
}

/// Refuses the fetch of the release of `system` into the directory of the
/// downloads, there or yet to be made, where its file system has too
/// little room ([`space::enough`]) for the archive and what is unpacked of
/// it, which are there together until the archive is removed.
pub fn room(system: &System, downloads: &Path) -> Result<(), String> {
    let archive = system.manifest.archive_size.unwrap_or(0);
    let needs = archive.saturating_add(unpacked(system));
    space::enough(
        downloads,
        needs.saturating_sub(left_over(system, downloads)),
        &format!("the release of {}", system.manifest.system),
    )
}

/// The bytes that a killed fetch of the release of `system` left in the
/// directory of the downloads, which count as free: the next writes over
/// them.
pub(crate) fn left_over(system: &System, downloads: &Path) -> u64 {
    left(&part_file(system, downloads)) + left(&unpacked_to(system, downloads))
}

/// The bytes of the file `path`, or of the files under it; none where
/// it is not there.
fn left(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        Ok(m) if m.is_dir() => std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| left(&e.path()))
            .sum(),
        _ => 0,
    }
}

/// The part file of the archive in the directory of the downloads.
fn part_file(system: &System, downloads: &Path) -> PathBuf {
    downloads.join(format!(".{}.part", system.base_name()))
}

/// The directory there that the release is unpacked to, before it has its
/// name.
fn unpacked_to(system: &System, downloads: &Path) -> PathBuf {
    downloads.join(format!(".{}.new", system.base_name()))
}

/// The message of the progress: `done` of the `size` bytes of the archive
/// of `system` are there. [`fetch`] gives one each 64 MiB; who shows a
/// terminal gives more on a slow line, from [`Caller::progress`].
pub fn progress(system: &System, done: u64, size: u64) -> Message {
    Message::info(
        number::RELEASE_FETCH,
        format!(
            "{}: {} of {} MiB fetched, {} %",
            system.manifest.system,
            done >> 20,
            size.div_ceil(1 << 20),
            done.saturating_mul(100) / size.max(1)
        ),
    )
}

/// The host a system's release is fetched from.
pub fn host(system: &System) -> Option<&str> {
    system.manifest.url.as_deref().and_then(url_host)
}

/// The host, with a port, of an `https://` URL.
pub(crate) fn url_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

/// The directory of the fetched release of `system` in the directory of
/// the downloads.
pub fn release_dir(system: &System, downloads: &Path) -> PathBuf {
    downloads.join(system.base_name())
}

/// That directory where it is there, which [`fetch`] makes whole or not
/// at all.
pub fn fetched(system: &System, downloads: &Path) -> Option<PathBuf> {
    Some(release_dir(system, downloads)).filter(|d| d.is_dir())
}

/// Fetches the release of `system` into the directory of the downloads
/// `downloads`; returns the directory with the system's files, by their
/// paths of `system.toml`.
pub fn fetch(system: &System, downloads: &Path, caller: &mut Caller) -> Result<PathBuf, Error> {
    fetch_with(system, downloads, caller, Server::Https)
}

/// Which servers a fetch speaks to.
#[derive(Clone, Debug)]
pub(crate) enum Server {
    /// HTTPS only, with a certificate the host trusts, through the proxy
    /// the environment names (`HTTPS_PROXY`, `NO_PROXY`), if any.
    Https,
    /// The tests' own on this host, plain HTTP, whatever proxy is set.
    #[cfg(test)]
    Plain,
    /// The tests' own on this host, HTTPS only, with a certificate by
    /// this authority alone, whatever proxy is set.
    #[cfg(test)]
    Root(Vec<u8>),
}

/// [`fetch`] from `server`.
pub(crate) fn fetch_with(
    system: &System,
    downloads: &Path,
    caller: &mut Caller,
    server: Server,
) -> Result<PathBuf, Error> {
    let m = &system.manifest;
    let (Some(url), Some(size)) = (&m.url, m.archive_size) else {
        return Err(Error::NotFetchable(format!(
            "the system {} names no url to fetch its release from: get {} from {} and unpack it",
            m.system, m.archive, m.page
        )));
    };
    let dir = release_dir(system, downloads);
    if std::fs::symlink_metadata(&dir).is_ok() {
        return Err(Error::There(dir));
    }
    let made = storage::make(&[downloads.to_path_buf()]).map_err(Error::Failed)?;
    let result = part(system, downloads, url, size, &dir, caller, server);
    if result.is_err() {
        storage::unmake(&made);
    }
    result?;
    (caller.out)(Message::info(
        number::RELEASE_FETCH,
        format!(
            "{}: {} has the SHA-256 that the system names; {} files of it unpacked to {}, which \
             may be removed once the bases are placed",
            m.system,
            m.archive,
            m.files.len(),
            dir.display()
        ),
    ));
    Ok(dir)
}

/// The archive fetched into its part file, held locked, and unpacked to
/// `dir`; the part file is removed whatever comes of it.
fn part(
    system: &System,
    downloads: &Path,
    url: &str,
    size: u64,
    dir: &Path,
    caller: &mut Caller,
    server: Server,
) -> Result<(), Error> {
    let path = part_file(system, downloads);
    let mut file = locked(
        &path,
        &format!(
            "the release of {} is being fetched already",
            system.manifest.system
        ),
    )?;
    // Under the lock, as another fetch may have ended meanwhile.
    let result = if std::fs::symlink_metadata(dir).is_ok() {
        Err(Error::There(dir.to_path_buf()))
    } else {
        // What a fetch that was killed left: the lock is ours.
        file.set_len(0)
            .map_err(|e| failed(&path, e))
            .and_then(|()| removed(&unpacked_to(system, downloads)))
            .and_then(|()| room(system, downloads).map_err(Error::Failed))
            .and_then(|()| download(system, url, size, &mut file, &path, caller, server))
            .and_then(|()| unpack(system, &mut file, downloads, dir, caller))
    };
    unlocked(&path, file);
    result
}

/// Removes the file `path`, which [`locked`] gave as `file`, and frees it.
pub(crate) fn unlocked(path: &Path, file: File) {
    // Emptied first, for the case that it cannot be removed. On Windows
    // that is while anyone has it open, this process too ([`opened`]).
    let _ = file.set_len(0);
    if cfg!(windows) {
        drop(file);
        let _ = std::fs::remove_file(path);
    } else {
        let _ = std::fs::remove_file(path);
        drop(file);
    }
}

/// The file `path`, new or as a killed process left it, and locked, or
/// refused as `busy` says: a fetch's part file, or the lock of the bases
/// placed for one image ([`crate::place::Own`]). It is the file that has
/// the name now, not one that its holder before removed between the
/// opening and the lock. Another would lock a new file of that name, and
/// both would go on.
pub(crate) fn locked(path: &Path, busy: &str) -> Result<File, Error> {
    let busy = || Error::Busy(format!("{}: {busy}", path.display()));
    for _ in 0..16 {
        match std::fs::symlink_metadata(path) {
            Ok(m) if !m.is_file() => {
                return Err(failed(path, "there, and not a plain file: remove it first"));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(path, e)),
            _ => {}
        }
        let file = opened(path).map_err(|e| failed(path, e))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(busy()),
            Err(TryLockError::Error(e)) => return Err(failed(path, e)),
        }
        if names(path, &file).map_err(|e| failed(path, e))? {
            return Ok(file);
        }
    }
    Err(busy())
}

/// Opens the part file `path`, or makes it. A link put there since it was
/// looked at is found by [`names`], before anything is written.
#[cfg(not(windows))]
fn opened(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Opens the part file `path`, or makes it: a link itself, not what it
/// leads to, and without the leave to remove it while it is open.
#[cfg(windows)]
fn opened(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ_WRITE: u32 = 3;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Whether `path` is the plain file `file` that is open.
#[cfg(unix)]
pub(crate) fn names(path: &Path, file: &File) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let ours = file.metadata()?;
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(m.is_file() && (m.dev(), m.ino()) == (ours.dev(), ours.ino())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether the file open is a plain one: it has its name while it is open
/// ([`opened`]).
#[cfg(not(unix))]
pub(crate) fn names(_path: &Path, file: &File) -> std::io::Result<bool> {
    file.metadata().map(|m| m.is_file())
}

fn failed(path: &Path, e: impl fmt::Display) -> Error {
    Error::Failed(format!("{}: {e}", path.display()))
}

/// The archive at `url` into the empty file `file`, checked by its size
/// and its SHA-256.
fn download(
    system: &System,
    url: &str,
    size: u64,
    file: &mut File,
    path: &Path,
    caller: &mut Caller,
    server: Server,
) -> Result<(), Error> {
    let m = &system.manifest;
    let bad = |e: String| Error::Failed(format!("{url}: {e}"));
    let another = "another archive than the system's under its name, as its publisher changed it: \
                   nothing is unpacked";
    (caller.out)(Message::info(
        number::RELEASE_FETCH,
        format!(
            "{}: fetching {}, {} MiB, from {}: {} {} of {}, under its publisher's terms ({})",
            m.system,
            m.archive,
            size.div_ceil(1 << 20),
            url_host(url).unwrap_or(url),
            m.title,
            m.version,
            m.publisher,
            m.page
        ),
    ));
    if (caller.cancelled)() {
        return Err(Error::Cancelled);
    }
    // The connection on a thread of its own, so that a cancel ends the
    // fetch at once, whatever the server does. The thread ends with the
    // next part it receives, or by its time limits.
    let (to, from) = sync_channel(4);
    let (address, agent) = (url.to_string(), agent(caller.version, server));
    std::thread::Builder::new()
        .name("fetch".into())
        .spawn(move || receive(&agent, &address, size, &to))
        .map_err(|e| bad(e.to_string()))?;
    let mut pace: Option<Pace> = None;
    let mut hash = sha::Sha256::new();
    let mut done = 0;
    let mut next = STEP;
    loop {
        if (caller.cancelled)() {
            return Err(Error::Cancelled);
        }
        let received = from.recv_timeout(LOOK);
        let bytes = match received {
            Ok(Received::Refused(e)) => {
                return Err(bad(format!("{e}; the publisher's page is {}", m.page)));
            }
            Ok(Received::Length(n)) => {
                if let Some(n) = n.filter(|n| *n != size) {
                    return Err(bad(format!("{n} bytes, not {size}: {another}")));
                }
                pace = Some(Pace::new(Instant::now()));
                continue;
            }
            Ok(Received::Broken(e)) => {
                return Err(bad(format!(
                    "{e}, after {done} of {size} bytes; fetch it again from the start"
                )));
            }
            Ok(Received::Bytes(bytes)) => bytes,
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some(p) = &mut pace
            && p.slow(bytes.len() as u64, Instant::now())
        {
            return Err(bad(format!(
                "less than {} MiB in {} s, after {done} of {size} bytes; fetch it again from the \
                 start",
                LEAST >> 20,
                WINDOW.as_secs()
            )));
        }
        if bytes.is_empty() {
            continue;
        }
        hash.update(&bytes);
        file.write_all(&bytes).map_err(|e| failed(path, e))?;
        done += bytes.len() as u64;
        if done > size {
            return Err(bad(format!("more than {size} bytes: {another}")));
        }
        (caller.progress)(done, size);
        if done >= next && done < size {
            next += STEP;
            (caller.out)(progress(system, done, size));
        }
    }
    if done != size {
        return Err(bad(format!(
            "ended after {done} of {size} bytes; fetch it again from the start"
        )));
    }
    let got = sha::hex(&hash.finish());
    if got != m.archive_sha256 {
        return Err(bad(format!(
            "SHA-256 {got}, not {}: {another}",
            m.archive_sha256
        )));
    }
    Ok(())
}

/// What the connection's thread tells of the archive.
enum Received {
    /// No answer with an archive.
    Refused(String),
    /// The answer: the length it names, if it does.
    Length(Option<u64>),
    /// The next part.
    Bytes(Vec<u8>),
    /// The connection ended with this.
    Broken(String),
}

/// Asks for `url` and hands on what comes, up to one byte more than the
/// `size` the archive has, which tells of a longer one; until its end, or
/// until nobody takes it any more.
fn receive(agent: &ureq::Agent, url: &str, size: u64, to: &SyncSender<Received>) {
    let mut body = match agent.get(url).call() {
        Ok(response) => response.into_body(),
        Err(e) => {
            let _ = to.send(Received::Refused(refusal(e.to_string())));
            return;
        }
    };
    if to.send(Received::Length(body.content_length())).is_err() {
        return;
    }
    let mut from = body.as_reader().take(size.saturating_add(1));
    let mut buffer = vec![0; 1 << 16];
    loop {
        let next = match from.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => Received::Bytes(buffer[..n].to_vec()),
            Err(e) => Received::Broken(e.to_string()),
        };
        let last = matches!(next, Received::Broken(_));
        if to.send(next).is_err() || last {
            return;
        }
    }
}

/// What `error` of the client says to the user: a host without CA
/// certificates, as a small container is, in words of its own.
pub(crate) fn refusal(error: String) -> String {
    if error.contains("No CA certificates were loaded") {
        "this host has no CA certificates, so no server's certificate can be checked: install \
         them (on Linux the package is usually ca-certificates)"
            .into()
    } else {
        error
    }
}

/// How fast the archive comes: [`LEAST`] bytes in each [`WINDOW`].
pub(crate) struct Pace {
    since: Instant,
    bytes: u64,
}

impl Pace {
    pub(crate) fn new(now: Instant) -> Pace {
        Pace {
            since: now,
            bytes: 0,
        }
    }

    /// `n` more bytes are there at `now`; whether a window has ended with
    /// too few.
    pub(crate) fn slow(&mut self, n: u64, now: Instant) -> bool {
        self.bytes += n;
        if now.duration_since(self.since) < WINDOW {
            return false;
        }
        let few = self.bytes < LEAST;
        *self = Pace::new(now);
        few
    }
}

/// The client, for `server`.
fn agent(version: &str, server: Server) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    // ring, the one provider in the binary (D247 Q8); an error is that it
    // is set already. rustls deprecates it since 0.23.48 for having no
    // post-quantum key exchange, which keeps a recorded secret from later
    // eyes: a release is no secret, and its SHA-256 is checked.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (https, roots) = match server {
        Server::Https => (true, RootCerts::PlatformVerifier),
        #[cfg(test)]
        Server::Plain => (false, RootCerts::PlatformVerifier),
        #[cfg(test)]
        Server::Root(ref ca) => (
            true,
            RootCerts::from(std::iter::once(
                ureq::tls::Certificate::from_der(ca).to_owned(),
            )),
        ),
    };
    let config = ureq::Agent::config_builder()
        .https_only(https)
        .max_redirects(REDIRECTS)
        .user_agent(format!("ferrite/{version}"))
        .timeout_connect(Some(CONNECT))
        .timeout_recv_response(Some(SILENCE))
        .timeout_per_read(Some(SILENCE))
        .tls_config(TlsConfig::builder().root_certs(roots).build());
    #[cfg(test)]
    let config = match server {
        Server::Https => config,
        Server::Plain | Server::Root(_) => config.proxy(None),
    };
    config.build().new_agent()
}

/// The directory `dir` removed, where it is there.
fn removed(dir: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(dir, e)),
        _ => Ok(()),
    }
}

/// The files of the system out of the archive `file` into `dir`, built
/// beside it and renamed there.
fn unpack(
    system: &System,
    file: &mut File,
    downloads: &Path,
    dir: &Path,
    caller: &mut Caller,
) -> Result<(), Error> {
    let temp = unpacked_to(system, downloads);
    let result = std::fs::create_dir(&temp)
        .map_err(|e| failed(&temp, e))
        .and_then(|()| file.seek(SeekFrom::Start(0)).map_err(|e| failed(&temp, e)))
        .and_then(|_| {
            if system.manifest.archive.ends_with(".zip") {
                from_zip(system, file, &temp, caller)
            } else {
                from_tar(system, file, &temp, caller)
            }
        })
        .and_then(|()| std::fs::rename(&temp, dir).map_err(|e| failed(dir, e)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&temp);
    }
    result
}

/// A release file's path in the archive: under `archive_dir`, where the
/// archive has a directory of its own (N4).
fn inside(system: &System, f: &ReleaseFile) -> String {
    match &system.manifest.archive_dir {
        Some(dir) => format!("{dir}/{}", f.path),
        None => f.path.clone(),
    }
}

fn from_zip(
    system: &System,
    file: &mut File,
    temp: &Path,
    caller: &mut Caller,
) -> Result<(), Error> {
    let bad = |e: String| Error::Failed(format!("{}: {e}", system.manifest.archive));
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| bad(e.to_string()))?;
    for f in &system.manifest.files {
        let name = inside(system, f);
        let mut entry = zip
            .by_name(&name)
            .map_err(|e| bad(format!("{name}: {e}")))?;
        if !entry.is_file() {
            return Err(bad(format!("{name}: not a plain file")));
        }
        write(f, &mut entry, temp, caller)?;
    }
    Ok(())
}

fn from_tar(
    system: &System,
    file: &mut File,
    temp: &Path,
    caller: &mut Caller,
) -> Result<(), Error> {
    let bad = |e: String| Error::Failed(format!("{}: {e}", system.manifest.archive));
    let mut wanted: Vec<(String, &ReleaseFile)> = system
        .manifest
        .files
        .iter()
        .map(|f| (inside(system, f), f))
        .collect();
    let mut tar = tar::Archive::new(BufReader::new(file));
    for entry in tar.entries_with_seek().map_err(|e| bad(e.to_string()))? {
        if (caller.cancelled)() {
            return Err(Error::Cancelled);
        }
        if wanted.is_empty() {
            break;
        }
        let mut entry = entry.map_err(|e| bad(e.to_string()))?;
        // The path as the archive has it, without tar's own `./`.
        let path = entry.path_bytes().into_owned();
        let path = path.strip_prefix(b"./").unwrap_or(&path);
        let Some(n) = wanted.iter().position(|(name, _)| name.as_bytes() == path) else {
            continue;
        };
        let (name, f) = wanted.swap_remove(n);
        if !entry.header().entry_type().is_file() {
            return Err(bad(format!("{name}: not a plain file")));
        }
        write(f, &mut entry, temp, caller)?;
    }
    match wanted.first() {
        Some((name, _)) => Err(bad(format!("{name}: not in the archive"))),
        None => Ok(()),
    }
}

/// The release file `f` from `from` as a new file in `temp`, of its size
/// and its SHA-256, or nothing.
fn write(
    f: &ReleaseFile,
    from: &mut dyn Read,
    temp: &Path,
    caller: &mut Caller,
) -> Result<(), Error> {
    let to = temp.join(&f.path);
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&to)
        .map_err(|e| failed(&to, e))?;
    let mut from = from.take(f.size + 1);
    let mut buffer = vec![0; 1 << 16];
    let mut hash = sha::Sha256::new();
    let mut done = 0;
    loop {
        if (caller.cancelled)() {
            return Err(Error::Cancelled);
        }
        let n = from.read(&mut buffer).map_err(|e| failed(&to, e))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n]).map_err(|e| failed(&to, e))?;
    }
    let got = sha::hex(&hash.finish());
    if done != f.size || got != f.sha256 {
        return Err(Error::Failed(format!(
            "{} in the archive: {}, not {} bytes with SHA-256 {}",
            f.path,
            if done > f.size {
                format!("more than {} bytes", f.size)
            } else {
                format!("{done} bytes with SHA-256 {got}")
            },
            f.size,
            f.sha256
        )));
    }
    Ok(())
}
