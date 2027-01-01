//! The configuration files through the API (D242 Q1, Q2): cpc.toml, the
//! device map (emio.toml) and its entries, the reset and load profiles,
//! and the IOCP source of each IOCDS slot.
//!
//! - A file's ETag is the FNV-1a hash (64 bits) of its bytes, 16 hex
//!   digits in quotes: one validator for its JSON and its TOML form,
//!   compared strongly. An entry of the device map carries the map's.
//! - A write is checked by the reader that the power-on reset or the load
//!   uses (422 `invalid`, its pointer the key where the TOML error has
//!   one). Its preconditions (`If-Match`, `If-None-Match: *`; 428, 412)
//!   are compared under one lock for every write of the CPC directory,
//!   and the file is written whole: `.ferrite-write-<name>` beside it,
//!   renamed over it. An SE killed on the way leaves that
//!   file, a dot-file that no listing shows, which its next write of the
//!   same file replaces.
//! - A JSON write rewrites the file without its comments and keeps the one
//!   it replaced as `<name>.1`, one generation (`StoreResult`), which no
//!   reader takes for a configuration file and no media library lists. A
//!   TOML write stores the text as sent.
//!   The IOCP source is text, not checked at its write: its build checks
//!   it.
//! - A profile and an IOCP source are found by their names as written,
//!   also where the host's file system ignores case (macOS, Windows): one
//!   of another case is not there for a read, and a name taken for a write
//!   (422 `invalid`), as on Linux.
//! - A path that a write names anew or changes stays in the CPC's media
//!   library by `MediaRef`'s rules: a file that is there by
//!   the library's rules, one that is not (a print file, a shadow file, a
//!   new tape) by those of a new name, and neither one that differs from a
//!   file there only in case. A path the file named already passes, so
//!   that a map from `ferrite import hercules`, which names its volumes by
//!   absolute paths, can be written back. The paths are those of the
//!   device map (the images, their shadow files, the decks, the print and
//!   punch files), of a load profile (its IPL list and its script) and of
//!   cpc.toml (the connect screen; the directory of the dumps at a
//!   disabled wait, which may be in `dumps/`).
//! - A disk's entry of the device map with `image` has its paths where the
//!   image's system has them (D247 step 5a): `path`, the base, in the
//!   storage root `bases`, `shadow` in `images/<IMAGE>/` or under the root
//!   `volumes`, whose directory for the image it is. A new or changed one
//!   needs `readonly`, as other CPCs read the same base: without it the
//!   base is written until the first shadow file is there (D133). Its
//!   `image` is one of the CPC's images or the one stored. A path that an
//!   entry with `image` named passes unchanged in such an entry only, so
//!   that no entry of the CPC's own comes to name a shared base.
//! - Ferrite has no partitions, so no image profiles (D242 Q2; on the real
//!   SE they come with LPAR mode). The reset profile `default` is there
//!   always, empty where it has no file, as the power-on reset reads it;
//!   it is never deleted, nor is a profile in use (409 `in-use`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrite_media::name::Library;
use ferrite_se::config::{Backend, Cpc, Emio, Load, LoadProfile, ResetProfile};
use ferrite_se_api::{
    self as api, FieldError, PathParams, Pointer, Problem, ProblemType, ProfileSummary,
    StoreResult, TomlDocument,
};
use ferrite_system::storage::Roots;

use super::settings::DEFAULT_PROFILE;
use super::{profile_name, slot_name};
use crate::library::resolve::{OUTSIDE, resolve};
use crate::library::serve::case_twin;
use crate::{Se, failed, problem};

/// The prefix of the temporary file of a write: a dot-file,
/// not the media library's `.ferrite-upload-`.
pub(crate) const TEMPORARY: &str = ".ferrite-write-";

/// How often a rename that Windows refuses for a reader that holds the
/// file open is tried, [`RENAME_PAUSE`] apart, before the write fails.
const RENAME_TRIES: u32 = 20;
/// The pause between two tries.
const RENAME_PAUSE: Duration = Duration::from_millis(10);

/// The kinds of profile that Ferrite has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A reset profile, `profiles/reset/<name>.toml`.
    Reset,
    /// A load profile, `profiles/load/<name>.toml`.
    Load,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::Load => "load",
        }
    }

    fn api(self) -> api::ProfileKind {
        match self {
            Self::Reset => api::ProfileKind::Reset,
            Self::Load => api::ProfileKind::Load,
        }
    }

    /// The kind of the path's `kind`, checked as the path.
    fn of(params: &PathParams) -> Option<Self> {
        match params.get("kind") {
            Some("reset") => Some(Self::Reset),
            Some("load") => Some(Self::Load),
            _ => None,
        }
    }
}

/// A configuration file that the API serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum File {
    /// `cpc.toml`.
    Configuration,
    /// `emio.toml`, the device map.
    DeviceMap,
    /// A profile.
    Profile(Kind, String),
    /// `iocds/<slot>.iocp`.
    IocpSource(String),
}

impl File {
    /// The file of an operation's path: 422 for a name the SE does not
    /// take.
    pub(crate) fn of(op: &str, params: &PathParams) -> Result<Self, Problem> {
        let name = || params.get("name").unwrap_or_default().to_string();
        Ok(match op {
            "getConfiguration" | "putConfiguration" => Self::Configuration,
            "getDeviceMap" | "putDeviceMap" => Self::DeviceMap,
            "getIocpSource" | "putIocpSource" => {
                let slot = params.get("slot").unwrap_or_default();
                if !slot_name(slot) {
                    return Err(Problem::invalid(vec![FieldError::parameter(
                        "slot",
                        "an IOCDS slot's name is 1 to 8 letters and digits",
                    )]));
                }
                Self::IocpSource(slot.to_string())
            }
            _ => {
                let name = name();
                if !profile_name(&name) {
                    return Err(Problem::invalid(vec![FieldError::parameter(
                        "name",
                        "a profile's name is letters, digits, `-`, `_` and `.`, not first",
                    )]));
                }
                match Kind::of(params) {
                    Some(kind) => Self::Profile(kind, name),
                    None => {
                        return Err(Problem::invalid(vec![FieldError::parameter(
                            "kind",
                            "a profile's kind is reset or load",
                        )]));
                    }
                }
            }
        })
    }

    /// Its path in the CPC directory.
    fn relative(&self) -> String {
        match self {
            Self::Configuration => "cpc.toml".into(),
            Self::DeviceMap => "emio.toml".into(),
            Self::Profile(kind, name) => format!("profiles/{}/{name}.toml", kind.name()),
            Self::IocpSource(slot) => format!("iocds/{slot}.iocp"),
        }
    }

    /// Whether it is TOML, which travels as JSON or as TOML; the IOCP
    /// source is text.
    pub(crate) fn is_toml(&self) -> bool {
        !matches!(self, Self::IocpSource(_))
    }
}

/// A write's preconditions, as the request gives them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Preconditions {
    /// `If-Match`.
    pub(crate) if_match: Option<String>,
    /// `If-None-Match`.
    pub(crate) if_none_match: Option<String>,
}

impl Preconditions {
    /// 422 for an `If-None-Match` other than `*`, 428 without either.
    fn required(&self) -> Result<(), Problem> {
        if self
            .if_none_match
            .as_deref()
            .is_some_and(|t| t.trim() != "*")
        {
            return Err(Problem::invalid(vec![FieldError::parameter(
                "If-None-Match",
                "only `*`, for a write that creates",
            )]));
        }
        if self.if_match.is_none() && self.if_none_match.is_none() {
            return Err(problem(
                ProblemType::PreconditionRequired,
                428,
                "a write without If-Match or If-None-Match: *",
            ));
        }
        Ok(())
    }

    /// Whether `If-Match` names `current`, the ETag of what is there:
    /// `*` any, none where nothing is there.
    fn matches(&self, current: Option<&str>) -> bool {
        let Some(tags) = &self.if_match else {
            return true;
        };
        current.is_some_and(|c| tags.split(',').map(str::trim).any(|t| t == "*" || t == c))
    }

    /// 412 `changed` where `If-Match` does not name `current`, or
    /// `If-None-Match: *` finds something there (`exists`).
    pub(crate) fn met(
        &self,
        current: Option<&str>,
        exists: bool,
        what: &str,
    ) -> Result<(), Problem> {
        if !self.matches(current) {
            return Err(problem(
                ProblemType::Changed,
                412,
                format!("{what} was changed by another client meanwhile"),
            ));
        }
        if self.if_none_match.is_some() && exists {
            return Err(problem(ProblemType::Changed, 412, format!("{what} exists")));
        }
        Ok(())
    }
}

/// A file's version: the FNV-1a hash (64 bits) of its bytes, 16 hex
/// digits in quotes, a strong validator.
pub(crate) fn etag(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("\"{hash:016x}\"")
}

/// Writes `text` to `path` whole: to `.ferrite-write-<name>` beside it,
/// renamed over it, so that a reader never sees part of it. Windows
/// refuses the rename while another process has the file open (errors 5
/// and 32): it is tried again for a moment, then fails.
pub(crate) fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("no file name"))?;
    let temporary = path.with_file_name(format!("{TEMPORARY}{name}"));
    fs::write(&temporary, text)?;
    let mut tries = 1;
    loop {
        match fs::rename(&temporary, path) {
            Err(e) if held_open(&e) && tries < RENAME_TRIES => {
                tries += 1;
                std::thread::sleep(RENAME_PAUSE);
            }
            Err(e) => {
                let _ = fs::remove_file(&temporary);
                return Err(e);
            }
            Ok(()) => return Ok(()),
        }
    }
}

/// Whether a rename failed because another process holds the target
/// open: Windows' access denied (5) or sharing violation (32). Elsewhere a
/// rename does not fail so.
fn held_open(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32))
}

/// Whether a TOML text has a comment: a `#` outside a string.
fn has_comments(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' => return true,
            q @ (b'"' | b'\'') => {
                let basic = q == b'"';
                if b[i..].starts_with(&[q, q, q]) {
                    i += 3;
                    while i < b.len() && !b[i..].starts_with(&[q, q, q]) {
                        i += if basic && b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 3;
                } else {
                    i += 1;
                    while i < b.len() && b[i] != q && b[i] != b'\n' {
                        i += if basic && b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// The keys of a dotted key, `a."0C0".b`, without their quotes.
fn dotted(key: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for c in key.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '.') => keys.push(std::mem::take(&mut current).trim().to_string()),
            (_, c) => current.push(c),
        }
    }
    keys.push(current.trim().to_string());
    keys
}

/// The keys of a table's header, `[a.b]` or `[[a.b]]`.
fn header(line: &str) -> Option<Vec<String>> {
    let inner = match line.strip_prefix("[[") {
        Some(rest) => rest.split_once("]]")?.0,
        None => line.strip_prefix('[')?.split_once(']')?.0,
    };
    Some(dotted(inner))
}

/// The key of a line `key = value`, before its `=`.
fn key_of(line: &str) -> Option<&str> {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '=') => return Some(&line[..i]),
            (None, '#') => return None,
            _ => {}
        }
    }
    None
}

/// The pointer of what is at the byte `at` of `text`: the keys of the
/// last table's header above it, and, with `key`, those of its own line;
/// the root where neither is.
fn pointer_at(text: &str, at: usize, key: bool) -> Pointer {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = text[start..end].trim();
    let keys = match header(line) {
        Some(keys) => keys,
        None => {
            let mut keys = text[..start]
                .lines()
                .rev()
                .find_map(|l| header(l.trim()))
                .unwrap_or_default();
            if key && let Some(k) = key_of(line) {
                keys.extend(dotted(k));
            }
            keys
        }
    };
    keys.iter().fold(Pointer::root(), |p, k| p.child(k))
}

/// The line and column (from 1) of the byte `at` of `text`.
fn line_and_column(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}

/// A TOML text as `T`, the reader's type: 422 where it is not, at the key
/// the error names, with its line for a text the client sent (not one
/// written from its JSON).
fn parse<T: serde::de::DeserializeOwned>(text: &str, sent_as_toml: bool) -> Result<T, Problem> {
    toml::from_str(text).map_err(|e| {
        let at = e.span().map_or(0, |s| s.start);
        // A missing key is the table's, not that of a line in it.
        let key = !e.message().starts_with("missing field");
        let detail = if sent_as_toml {
            let (line, column) = line_and_column(text, at);
            format!("line {line}, column {column}: {}", e.message().trim())
        } else {
            e.message().trim().to_string()
        };
        Problem::invalid(vec![FieldError::member(&pointer_at(text, at, key), detail)])
    })
}

/// A file as the readers read it.
enum Parsed {
    Configuration(Box<Cpc>),
    DeviceMap(Emio),
    Reset,
    Load(LoadProfile),
    Source,
}

/// How a path that a configuration file names is checked.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    /// A file of the CPC's library.
    File,
    /// The template of shadow files, of which each of 1 to 8 is a file of
    /// the CPC's library.
    Shadows,
    /// A directory of the CPC's library, or `dumps/` or one in it: never
    /// a new host path (D227 (3) (c)), so that an absolute dumps
    /// directory, as `ferrite cpc new` writes it under the storage root
    /// `dumps` (D247 Q6), passes only unchanged.
    Dumps,
    /// The base of a disk of the image named: a file in the storage root
    /// `bases`, or among the bases of the image's own.
    Base(String),
    /// The template of the shadow files of a disk of the image named: each
    /// in the image's directory, or in its own under the storage root
    /// `volumes`.
    ImageShadows(String),
}

/// Whether the backend `b` is a disk of a file whose image is read only;
/// none for another backend.
fn disk(b: &Backend) -> Option<bool> {
    match b {
        Backend::Ckd { readonly, .. } | Backend::Fba { readonly, .. } => Some(*readonly),
        _ => None,
    }
}

/// The entries of the device map by their device's number, however its
/// digits are written: the number as written, the backend and the image.
fn entries(emio: &Emio) -> BTreeMap<u16, (&str, &Backend, Option<&str>)> {
    emio.device
        .iter()
        .filter_map(|(key, backend)| {
            let number = u16::from_str_radix(key, 16).ok()?;
            let image = emio.image.get(key).map(String::as_str);
            Some((number, (key.as_str(), backend, image)))
        })
        .collect()
}

impl Parsed {
    /// The paths it names, with where and how each is checked.
    fn paths(&self) -> Vec<(Pointer, String, Rule)> {
        let mut out = Vec::new();
        let root = Pointer::root();
        match self {
            Self::DeviceMap(emio) => {
                for (number, backend) in &emio.device {
                    let at = root.child("device").child(number);
                    let image = emio.image.get(number).filter(|_| disk(backend).is_some());
                    let (path, shadow) = match backend {
                        Backend::Ckd { path, shadow, .. } | Backend::Fba { path, shadow, .. } => {
                            (Some(path), shadow.as_ref())
                        }
                        Backend::Tape { path, .. }
                        | Backend::CardReader { path, .. }
                        | Backend::PrintFile { path }
                        | Backend::PunchFile { path, .. } => (Some(path), None),
                        _ => (None, None),
                    };
                    if let Some(p) = path {
                        let rule = image.map_or(Rule::File, |i| Rule::Base(i.clone()));
                        out.push((at.child("path"), p.clone(), rule));
                    }
                    if let Some(s) = shadow {
                        let rule = image.map_or(Rule::Shadows, |i| Rule::ImageShadows(i.clone()));
                        out.push((at.child("shadow"), s.clone(), rule));
                    }
                }
            }
            Self::Load(profile) => {
                for (key, path) in [("ldipl", &profile.ldipl), ("script", &profile.script)] {
                    if let Some(p) = path {
                        out.push((root.child(key), p.clone(), Rule::File));
                    }
                }
            }
            Self::Configuration(cpc) => {
                if let Some(p) = &cpc.tn3270.connect_screen
                    && p != "none"
                {
                    let at = root.child("tn3270").child("connect_screen");
                    out.push((at, p.clone(), Rule::File));
                }
                let diagnostics = &cpc.diagnostics;
                for (key, path) in [
                    ("dump_on_disabled_wait", &diagnostics.dump_on_disabled_wait),
                    ("dumps", &diagnostics.dumps),
                ] {
                    if let Some(p) = path {
                        let at = root.child("diagnostics").child(key);
                        out.push((at, p.clone(), Rule::Dumps));
                    }
                }
            }
            Self::Reset | Self::Source => {}
        }
        out
    }
}

/// A problem of a path's check, at the member `at` of the file.
fn at_member(p: Problem, at: &Pointer, path: &str) -> Problem {
    match p.errors {
        Some(errors) => Problem::invalid(
            errors
                .into_iter()
                .map(|e| FieldError::member(at, e.detail))
                .collect(),
        ),
        None => Problem {
            detail: Some(format!(
                "{} ({path:?}): {}",
                at.as_str(),
                p.detail.as_deref().unwrap_or_default()
            )),
            ..p
        },
    }
}

/// The body of a write of a configuration file.
pub(crate) enum Sent {
    /// TOML, stored as sent.
    Toml(String),
    /// The table as JSON (`TomlDocument`), written as TOML.
    Json(TomlDocument),
    /// The IOCP source.
    Text(String),
}

impl Sent {
    /// The body of a write of `file` by its `Content-Type`: JSON, the
    /// default, or TOML; text for the IOCP source. 422 for another type,
    /// no body, or a body that is not UTF-8 or not JSON.
    pub(crate) fn of(file: &File, content_type: Option<&str>, raw: &[u8]) -> Result<Self, Problem> {
        let refused =
            |detail: String| Problem::invalid(vec![FieldError::member(&Pointer::root(), detail)]);
        if raw.is_empty() {
            return Err(refused("this operation needs a body".into()));
        }
        let media = content_type
            .and_then(|t| t.split(';').next())
            .map(|t| t.trim().to_ascii_lowercase());
        let text =
            || String::from_utf8(raw.to_vec()).map_err(|e| refused(format!("not UTF-8: {e}")));
        match (file.is_toml(), media.as_deref()) {
            (false, None | Some(api::TEXT)) => Ok(Self::Text(text()?)),
            (true, Some(api::TOML)) => Ok(Self::Toml(text()?)),
            (true, None | Some(api::JSON)) => serde_json::from_slice(raw)
                .map(Self::Json)
                .map_err(|e| refused(e.to_string())),
            (toml, Some(other)) => Err(refused(format!(
                "a body of {other}: {}",
                if toml {
                    "the file is application/json or application/toml"
                } else {
                    "the IOCP source is text/plain"
                }
            ))),
        }
    }

    /// The text to store, and whether it came as JSON.
    fn text(self) -> Result<(String, bool), Problem> {
        match self {
            Self::Toml(t) | Self::Text(t) => Ok((t, false)),
            Self::Json(doc) => toml::to_string(&doc).map(|t| (t, true)).map_err(|e| {
                Problem::invalid(vec![FieldError::member(&Pointer::root(), e.to_string())])
            }),
        }
    }
}

/// Whether the file at `path`, which is there, has its name as written
/// there: the file systems of Windows and macOS find `ipl.toml` as
/// `IPL.toml` too. A directory that cannot be listed says nothing against
/// it.
fn spelled(path: &Path) -> bool {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    fs::read_dir(dir).map_or(true, |mut entries| {
        entries.any(|e| e.map_or(true, |e| e.file_name() == name))
    })
}

/// A file's text; `None` where it is not there. The device map and the
/// reset profile `default` are there always, empty without a file, as the
/// power-on reset reads them. A profile and an IOCP source are found by
/// their names as written, on every host's file system ([`spelled`]).
fn read_text(dir: &Path, file: &File) -> Result<Option<String>, Problem> {
    let relative = file.relative();
    let path = dir.join(&relative);
    let named = matches!(file, File::Profile(..) | File::IocpSource(_));
    match fs::read(&path) {
        Ok(bytes) if !named || spelled(&path) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| failed(format!("{relative} is not UTF-8"))),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(format!("{relative}: {e}"))),
        _ => Ok(match file {
            File::DeviceMap => Some(String::new()),
            File::Profile(Kind::Reset, name) if name == DEFAULT_PROFILE => Some(String::new()),
            _ => None,
        }),
    }
}

/// A file's text as its table (`TomlDocument`): 500 for a file on the
/// disk that is not TOML, which its TOML form still reads.
pub(crate) fn table(file: &File, text: &str) -> Result<TomlDocument, Problem> {
    toml::from_str(text).map_err(|e| {
        failed(format!(
            "{} is not TOML ({}): read it as application/toml",
            file.relative(),
            e.message().trim()
        ))
    })
}

/// The names of the files of `dir` that end in `.toml`, without it, that
/// are a profile's name: not `x.toml.1`, nor a dot-file.
fn profile_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".toml").map(str::to_string))
        .filter(|n| profile_name(n))
        .collect()
}

/// The name in `dir`, a profile's or a slot's (`stem` of the file's name
/// before `.toml`, or before its first dot), that differs from `name`
/// only in case, so that `a0` and `A0` do not both exist on a host that
/// tells them apart.
pub(crate) fn name_twin(dir: &Path, name: &str, profile: bool) -> Option<String> {
    let entries = fs::read_dir(dir).ok()?;
    entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| {
            if profile {
                n.strip_suffix(".toml").map(str::to_string)
            } else {
                n.split('.').next().map(str::to_string)
            }
        })
        .find(|n| n != name && n.eq_ignore_ascii_case(name))
}

impl Se {
    /// A configuration file (getConfiguration, getDeviceMap, getProfile,
    /// getIocpSource): its text and its ETag; 404 where it is not there.
    pub(crate) fn file(&self, file: &File) -> Result<(String, String), Problem> {
        let text = read_text(&self.dir, file)?.ok_or_else(|| {
            problem(
                ProblemType::NotFound,
                404,
                format!("no file {}", file.relative()),
            )
        })?;
        let tag = etag(text.as_bytes());
        Ok((text, tag))
    }

    /// Writes a configuration file (putConfiguration, putDeviceMap,
    /// putProfile, putIocpSource): its status, 201 where it is new, what
    /// the write did, and the file's new ETag.
    pub(crate) fn put_file(
        &self,
        file: &File,
        content_type: Option<&str>,
        raw: &[u8],
        pre: &Preconditions,
    ) -> Result<(u16, StoreResult, String), Problem> {
        pre.required()?;
        let (text, json) = Sent::of(file, content_type, raw)?.text()?;
        let parsed = self.check(file, &text, !json)?;
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = read_text(&self.dir, file)?;
        let relative = file.relative();
        pre.met(
            current.as_deref().map(|t| etag(t.as_bytes())).as_deref(),
            current.is_some(),
            &relative,
        )?;
        if current.is_none() {
            self.no_twin(file)?;
        }
        self.check_paths(file, &parsed, current.as_deref())?;
        let stored = self.store(file, &text, current.as_deref(), json)?;
        let status = if current.is_some() { 200 } else { 201 };
        Ok((status, stored, etag(text.as_bytes())))
    }

    /// Deletes a profile (deleteProfile) with `If-Match`: 404 where it is
    /// not there, 409 `in-use` for `default` and a profile in use.
    pub(crate) fn delete_profile(&self, file: &File, pre: &Preconditions) -> Result<(), Problem> {
        let File::Profile(kind, name) = file else {
            unreachable!("deleteProfile names a profile")
        };
        if pre.if_match.is_none() {
            return Err(problem(
                ProblemType::PreconditionRequired,
                428,
                "a delete without If-Match",
            ));
        }
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (text, _) = self.file(file)?;
        let relative = file.relative();
        pre.met(Some(&etag(text.as_bytes())), true, &relative)?;
        if name == DEFAULT_PROFILE {
            return Err(problem(
                ProblemType::InUse,
                409,
                format!("the {} profile default is never deleted", kind.name()),
            ));
        }
        if let Some(why) = self.profile_in_use(*kind, name) {
            return Err(problem(
                ProblemType::InUse,
                409,
                format!("the {} profile {name} is in use: {why}", kind.name()),
            ));
        }
        match fs::remove_file(self.dir.join(&relative)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failed(format!("{relative}: {e}"))),
        }
    }

    /// The profiles of a kind (listProfiles), by name; `default` among the
    /// reset profiles always.
    pub(crate) fn profiles(&self, params: &PathParams) -> Vec<ProfileSummary> {
        let Some(kind) = Kind::of(params) else {
            return Vec::new();
        };
        let mut names: BTreeSet<String> =
            profile_names(&self.dir.join("profiles").join(kind.name()))
                .into_iter()
                .collect();
        if kind == Kind::Reset {
            names.insert(DEFAULT_PROFILE.to_string());
        }
        let resets = self.reset_profiles();
        names
            .into_iter()
            .map(|name| {
                let file = File::Profile(kind, name.clone());
                let text = read_text(&self.dir, &file)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let description = match kind {
                    Kind::Reset => toml::from_str::<ResetProfile>(&text)
                        .ok()
                        .and_then(|p| p.description),
                    Kind::Load => toml::from_str::<LoadProfile>(&text)
                        .ok()
                        .and_then(|p| p.description),
                };
                let in_use = match kind {
                    Kind::Reset => self.reset_in_use(&name).is_some(),
                    Kind::Load => load_in_use(&resets, &name).is_some(),
                };
                ProfileSummary {
                    name,
                    kind: kind.api(),
                    description,
                    in_use,
                }
            })
            .collect()
    }

    /// The device map's entry of `device` (getDeviceMapEntry) and the
    /// map's ETag: 404 where it has none.
    pub(crate) fn device_map_entry(
        &self,
        device: &api::DeviceNumber,
    ) -> Result<(TomlDocument, String), Problem> {
        let (text, tag) = self.file(&File::DeviceMap)?;
        let map = table(&File::DeviceMap, &text)?;
        let number = number(device);
        let entry = entry_key(&map, number)
            .and_then(|k| map.get("device")?.as_table()?.get(&k)?.as_table().cloned())
            .ok_or_else(|| no_entry(number))?;
        Ok((entry, tag))
    }

    /// Writes the entry of `device` (putDeviceMapEntry): with `If-Match`
    /// on the map's ETag, or `If-None-Match: *` where the map has no entry
    /// for it. The map is rewritten as a JSON write rewrites it.
    pub(crate) fn put_device_map_entry(
        &self,
        device: &api::DeviceNumber,
        raw: &[u8],
        pre: &Preconditions,
    ) -> Result<(u16, StoreResult, String), Problem> {
        pre.required()?;
        let refused =
            |detail: String| Problem::invalid(vec![FieldError::member(&Pointer::root(), detail)]);
        if raw.is_empty() {
            return Err(refused("this operation needs a body".into()));
        }
        let entry: TomlDocument =
            serde_json::from_slice(raw).map_err(|e| refused(e.to_string()))?;
        let number = number(device);
        self.change_map(pre, number, |entries, key| {
            let created = key.is_none();
            let key = key.unwrap_or_else(|| format!("{number:03X}"));
            entries.insert(key, toml::Value::Table(entry));
            Ok(created)
        })
        .map_err(|p| image_of_the_body(p, number))
    }

    /// Deletes the entry of `device` (deleteDeviceMapEntry), with
    /// `If-Match` on the map's ETag: 404 where the map has none.
    pub(crate) fn delete_device_map_entry(
        &self,
        device: &api::DeviceNumber,
        pre: &Preconditions,
    ) -> Result<(), Problem> {
        if pre.if_match.is_none() {
            return Err(problem(
                ProblemType::PreconditionRequired,
                428,
                "a delete without If-Match",
            ));
        }
        let number = number(device);
        self.change_map(pre, number, |entries, key| {
            let key = key.ok_or_else(|| no_entry(number))?;
            entries.remove(&key);
            Ok(false)
        })
        .map(|_| ())
    }

    /// Changes the device map's entries by `change`, given them and the
    /// key of `number`'s entry if it has one, under the lock of the
    /// writes: the map's ETag compared, then the map checked and written
    /// as JSON writes are. `change` says whether it created the entry.
    fn change_map(
        &self,
        pre: &Preconditions,
        number: u16,
        change: impl FnOnce(&mut TomlDocument, Option<String>) -> Result<bool, Problem>,
    ) -> Result<(u16, StoreResult, String), Problem> {
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (text, tag) = self.file(&File::DeviceMap)?;
        let mut map = table(&File::DeviceMap, &text)?;
        let key = entry_key(&map, number);
        pre.met(
            Some(&tag),
            key.is_some(),
            &format!("emio.toml's entry {number:03X}"),
        )?;
        let entries = map
            .entry("device")
            .or_insert_with(|| toml::Value::Table(TomlDocument::new()))
            .as_table_mut()
            .ok_or_else(|| failed("emio.toml: `device` is not a table"))?;
        let created = change(entries, key)?;
        let new = toml::to_string(&map).map_err(|e| {
            Problem::invalid(vec![FieldError::member(&Pointer::root(), e.to_string())])
        })?;
        let parsed = self.check(&File::DeviceMap, &new, false)?;
        self.check_paths(&File::DeviceMap, &parsed, Some(&text))?;
        let stored = self.store(&File::DeviceMap, &new, Some(&text), true)?;
        let status = if created { 201 } else { 200 };
        Ok((status, stored, etag(new.as_bytes())))
    }

    /// Checks `text` as the power-on reset or the load reads `file`: 422
    /// `invalid` with the key, and the line of a text `sent_as_toml`.
    fn check(&self, file: &File, text: &str, sent_as_toml: bool) -> Result<Parsed, Problem> {
        let member =
            |at: Pointer, detail: String| Problem::invalid(vec![FieldError::member(&at, detail)]);
        Ok(match file {
            File::Configuration => {
                let cpc: Cpc = parse(text, sent_as_toml)?;
                if cpc.name != self.name {
                    return Err(member(
                        Pointer::root().child("name"),
                        format!(
                            "the CPC's name is {}, its SE's: the API does not rename a CPC",
                            self.name
                        ),
                    ));
                }
                if let Some(server) = &cpc.device_server {
                    server.drives().map_err(|e| {
                        member(Pointer::root().child("device-server").child("devices"), e)
                    })?;
                }
                Parsed::Configuration(Box::new(cpc))
            }
            File::DeviceMap => {
                let emio: Emio = parse(text, sent_as_toml)?;
                emio.devices()
                    .map_err(|e| member(Pointer::root().child("device"), e))?;
                Parsed::DeviceMap(emio)
            }
            File::Profile(Kind::Reset, _) => {
                let profile: ResetProfile = parse(text, sent_as_toml)?;
                if !slot_name(&profile.iocds) {
                    return Err(member(
                        Pointer::root().child("iocds"),
                        "an IOCDS slot's name is 1 to 8 letters and digits".into(),
                    ));
                }
                if let Some(Load::Profile(name)) = &profile.load
                    && !profile_name(name)
                {
                    return Err(member(
                        Pointer::root().child("load"),
                        "not a load profile's name".into(),
                    ));
                }
                profile
                    .awaited()
                    .map_err(|e| member(Pointer::root().child("load_waits_for"), e))?;
                Parsed::Reset
            }
            File::Profile(Kind::Load, _) => Parsed::Load(parse(text, sent_as_toml)?),
            File::IocpSource(_) => Parsed::Source,
        })
    }

    /// 422 for a new profile or slot whose name differs from one there
    /// only in case.
    fn no_twin(&self, file: &File) -> Result<(), Problem> {
        let (dir, name, parameter, profile) = match file {
            File::Profile(kind, name) => (
                self.dir.join("profiles").join(kind.name()),
                name,
                "name",
                true,
            ),
            File::IocpSource(slot) => (self.dir.join("iocds"), slot, "slot", false),
            File::Configuration | File::DeviceMap => return Ok(()),
        };
        match name_twin(&dir, name, profile) {
            Some(twin) => Err(Problem::invalid(vec![FieldError::parameter(
                parameter,
                format!(
                    "{twin} is there, a name that differs only in case, which Windows and macOS \
                     take for the same"
                ),
            )])),
            None => Ok(()),
        }
    }

    /// Checks the entries of the device map `new` that name an image,
    /// where they differ from those of `old`: 422 for an `image` that is
    /// neither an entry of `images/` nor the entry's stored one, and for a
    /// disk that could write its base. The CPC's own image has no entries:
    /// those of the CPC have no `image`.
    fn check_images(&self, new: &Emio, old: Option<&Emio>) -> Result<(), Problem> {
        let old = old.map(entries).unwrap_or_default();
        let mut errors = Vec::new();
        // Looked at once, and only for an entry that names one anew.
        let mut put_on: Option<Vec<String>> = None;
        for (number, (key, backend, image)) in entries(new) {
            let Some(image) = image else { continue };
            let before = old.get(&number);
            let at = Pointer::root().child("device").child(key);
            if before.and_then(|(_, _, image)| *image) != Some(image) {
                let names = put_on.get_or_insert_with(|| {
                    let images = self.look_at_images().into_iter();
                    images.filter(|i| !i.own).map(|i| i.name).collect()
                });
                if !names.iter().any(|n| n.eq_ignore_ascii_case(image)) {
                    let has = match names.as_slice() {
                        [] => "it has none".to_string(),
                        names => format!("it has {}", names.join(", ")),
                    };
                    errors.push(FieldError::member(
                        &at.child("image"),
                        format!("{image} is no image put on the CPC: {has}"),
                    ));
                }
            }
            let changed = before.is_none_or(|(_, b, i)| *b != backend || *i != Some(image));
            if changed && disk(backend) == Some(false) {
                errors.push(FieldError::member(
                    &at.child("readonly"),
                    "true for a disk of an image: its base, which other CPCs may read too, is \
                     written otherwise until the first shadow file is there",
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(Problem::invalid(errors))
        }
    }

    /// Checks the paths that `parsed` names anew, or otherwise than the
    /// file's `old` text did, and the device map's images.
    fn check_paths(&self, file: &File, parsed: &Parsed, old: Option<&str>) -> Result<(), Problem> {
        let old = old.and_then(|t| self.check(file, t, false).ok());
        if let Parsed::DeviceMap(new) = parsed {
            let old = old.as_ref().and_then(|p| match p {
                Parsed::DeviceMap(emio) => Some(emio),
                _ => None,
            });
            self.check_images(new, old)?;
        }
        // By the rule too: a base that an image's entry names is none that
        // another entry may name.
        let known: BTreeSet<(String, Rule)> = old
            .map(|p| p.paths().into_iter().map(|(_, p, r)| (p, r)).collect())
            .unwrap_or_default();
        for (at, path, rule) in parsed.paths() {
            if known.contains(&(path.clone(), rule.clone())) {
                continue;
            }
            match rule {
                Rule::Base(image) => self.check_base(&at, &path, &image)?,
                Rule::ImageShadows(image) => self.check_shadows(&at, &path, &image)?,
                Rule::File => self.check_path(&at, &path, Library::Cpc)?,
                Rule::Dumps => {
                    let first = path.split('/').next().unwrap_or_default();
                    // The dumps' own directory, a control entry, may hold
                    // them; otherwise a directory of the library.
                    let library = if first.eq_ignore_ascii_case("dumps") {
                        Library::Shared
                    } else {
                        Library::Cpc
                    };
                    self.check_path(&at, &path, library)?;
                }
                Rule::Shadows => {
                    for n in 1..=8 {
                        let shadow = ferrite_media::name::shadow_name(Path::new(&path), n);
                        let shadow = shadow.to_string_lossy().replace('\\', "/");
                        self.check_path(&at, &shadow, Library::Cpc)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks the base `path` of an image's disk, as emio.toml names it,
    /// relative to the CPC directory or absolute: a file of the storage
    /// root `bases`, or one of the bases of the image `image`'s own, else
    /// 403.
    fn check_base(&self, at: &Pointer, path: &str, image: &str) -> Result<(), Problem> {
        let own = ferrite_system::compose::image_bases(image);
        let mut roots = Vec::new();
        if fs::symlink_metadata(self.dir.join(&own)).is_ok() {
            roots.push(self.dir.join(&own));
        }
        if let Some((storage, home)) = self.storage_roots()? {
            roots.push(storage.bases(&home));
        }
        let place = format!("the storage root `bases` or {own}/");
        self.check_under(at, path, &roots, &place)
    }

    /// Checks the shadow files' name `path` of a disk of the image `image`:
    /// each of 1 to 8 in the image's directory, where it has one, or in
    /// the image's own under the storage root `volumes`, else 403.
    fn check_shadows(&self, at: &Pointer, path: &str, image: &str) -> Result<(), Problem> {
        let mut roots = Vec::new();
        let directory = self.dir.join(ferrite_se::config::IMAGES).join(image);
        if fs::symlink_metadata(&directory).is_ok() {
            roots.push(directory);
        }
        if let Some((storage, _)) = self.storage_roots()? {
            roots.extend(storage.volumes_of(&self.name, image));
        }
        let place =
            format!("images/{image}/ or the image's directory in the storage root `volumes`");
        for n in 1..=8 {
            let shadow = ferrite_media::name::shadow_name(Path::new(path), n);
            self.check_under(at, &shadow.to_string_lossy(), &roots, &place)?;
        }
        Ok(())
    }

    /// The storage roots of ferrite.toml, with its home; none where the
    /// SE has no home.
    pub(crate) fn storage_roots(&self) -> Result<Option<(Roots, PathBuf)>, Problem> {
        let Some(home) = crate::library::home(&self.dir) else {
            return Ok(None);
        };
        match Roots::read(self.settings.as_deref(), &home) {
            Ok(roots) => {
                self.paths.know(&roots, Some(&home));
                Ok(Some((roots, home)))
            }
            Err(e) => Err(failed(e)),
        }
    }

    /// Checks `file`, which the map names at `at`, as one in one of
    /// `roots`, called `place`: 403 for one in none of them, by its name or
    /// as the host follows its links to it; else as [`Self::check_in`].
    fn check_under(
        &self,
        at: &Pointer,
        file: &str,
        roots: &[PathBuf],
        place: &str,
    ) -> Result<(), Problem> {
        let named = self.dir.join(file);
        let outside = || {
            at_member(
                problem(
                    ProblemType::OutsideMediaLibrary,
                    OUTSIDE,
                    format!("not in {place}, where the disks of an image have it"),
                ),
                at,
                file,
            )
        };
        let (root, rest) = roots
            .iter()
            .find_map(|root| Some((root, crate::library::within(root, &named)?)))
            .ok_or_else(outside)?;
        // The name's `..` go by the directories, the host's by what a link
        // among them leads to: the two agree, or it is another file.
        let on_the_host = |p: &Path| {
            p.ancestors()
                .find_map(|a| {
                    Some((
                        fs::canonicalize(a).ok()?,
                        p.strip_prefix(a).ok()?.to_owned(),
                    ))
                })
                .map(|(there, rest)| there.join(rest))
        };
        if on_the_host(&named) != on_the_host(&root.join(&rest)) {
            return Err(outside());
        }
        self.check_in(at, file, root, Library::Shared, &rest)
    }

    /// Checks a path of the CPC directory that a file names at `at`, as
    /// [`Self::check_in`].
    fn check_path(&self, at: &Pointer, path: &str, library: Library) -> Result<(), Problem> {
        self.check_in(at, path, &self.dir, library, path)
    }

    /// Checks the path `path` of the directory `root`, which a file names
    /// at `at` as `shown`: by the library's rules where the file is there,
    /// else by those of a new name; 422 where it differs from a file there
    /// only in case; FE0820W for a new one that is too long for Windows'
    /// programs.
    fn check_in(
        &self,
        at: &Pointer,
        shown: &str,
        root: &Path,
        library: Library,
        path: &str,
    ) -> Result<(), Problem> {
        let found = match resolve(root, library, path, false) {
            Ok(found) if found.metadata.is_some() => Ok(found),
            Ok(_) => resolve(root, library, path, true),
            Err(p) if p.problem_type() == Some(ProblemType::NotFound) => {
                resolve(root, library, path, true)
            }
            Err(p) => Err(p),
        }
        .map_err(|p| at_member(p, at, shown))?;
        if let Some(twin) = case_twin(&found.path) {
            let mut named = found.components.clone();
            named.pop();
            named.push(twin);
            return Err(Problem::invalid(vec![FieldError::member(
                at,
                format!(
                    "{shown}: the library has {}, a name that differs only in case, which Windows \
                     and macOS take for the same file",
                    named.join("/")
                ),
            )]));
        }
        if found.metadata.is_none()
            && let Some(m) = crate::library::long_path(shown, &found.path)
        {
            self.say(m);
        }
        Ok(())
    }

    /// Stores `text` as `file`, whose `old` text it replaces: a JSON write
    /// keeps the file there as `<name>.1` and says whether its comments
    /// went.
    fn store(
        &self,
        file: &File,
        text: &str,
        old: Option<&str>,
        json: bool,
    ) -> Result<StoreResult, Problem> {
        let relative = file.relative();
        let path = self.dir.join(&relative);
        let written =
            |what: &str, e: io::Error| crate::not_written(what, Some(text.len()), &self.dir, &e);
        let mut stored = StoreResult::default();
        if json
            && let Some(old) = old
            && path.is_file()
        {
            let kept = format!("{relative}.1");
            write_whole(&self.dir.join(&kept), old).map_err(|e| written(&kept, e))?;
            stored.comments_dropped = has_comments(old).then_some(true);
            stored.kept_as = Some(kept);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| written(&relative, e))?;
        }
        write_whole(&path, text).map_err(|e| written(&relative, e))?;
        Ok(stored)
    }

    /// The reset profiles there are, `default` among them, read; those
    /// that do not read are passed over.
    pub(crate) fn reset_profiles(&self) -> Vec<(String, ResetProfile)> {
        let mut names: BTreeSet<String> = profile_names(&self.dir.join("profiles/reset"))
            .into_iter()
            .collect();
        names.insert(DEFAULT_PROFILE.to_string());
        names
            .into_iter()
            .filter_map(|name| {
                let file = File::Profile(Kind::Reset, name.clone());
                let text = read_text(&self.dir, &file).ok().flatten()?;
                Some((name, toml::from_str(&text).ok()?))
            })
            .collect()
    }

    /// Why a profile is in use, if it is.
    fn profile_in_use(&self, kind: Kind, name: &str) -> Option<String> {
        match kind {
            Kind::Reset => self.reset_in_use(name),
            Kind::Load => load_in_use(&self.reset_profiles(), name),
        }
    }

    /// Why a reset profile is in use, if it is: the CPC's activation
    /// profile (D241 Q1), or the last power-on reset's while its CPC
    /// process serves.
    fn reset_in_use(&self, name: &str) -> Option<String> {
        let s = self.state();
        if s.settings.activation_profile() == name {
            return Some("it is the CPC's activation profile".into());
        }
        s.last_reset
            .as_ref()
            .filter(|r| r.reset_profile.as_deref() == Some(name))
            .map(|_| "the CPC runs with it since its last power-on reset".into())
    }
}

/// Why a load profile is in use, if it is: a reset profile loads with it
/// at its activation (D62).
fn load_in_use(resets: &[(String, ResetProfile)], name: &str) -> Option<String> {
    resets
        .iter()
        .find(|(_, p)| p.activation_load(None, false).as_deref() == Some(name))
        .map(|(reset, _)| format!("the reset profile {reset} loads with it"))
}

/// The number of a device number of the path, checked as the path.
fn number(device: &api::DeviceNumber) -> u16 {
    u16::from_str_radix(&device.0, 16).expect("checked as the path")
}

/// A problem of the map with the entry of `number` that a request sends
/// alone: the entry's `image` at `/image` of the body.
fn image_of_the_body(mut p: Problem, number: u16) -> Problem {
    for e in p.errors.iter_mut().flatten() {
        let image = e
            .pointer
            .as_deref()
            .and_then(|at| at.strip_prefix("/device/")?.strip_suffix("/image"))
            .is_some_and(|key| u16::from_str_radix(key, 16) == Ok(number));
        if image {
            e.pointer = Some("/image".into());
        }
    }
    p
}

/// The key of the map's entry of `number`, however its digits are
/// written (`0C0`, `c0`).
fn entry_key(map: &TomlDocument, number: u16) -> Option<String> {
    map.get("device")?
        .as_table()?
        .keys()
        .find(|k| u16::from_str_radix(k, 16) == Ok(number))
        .cloned()
}

fn no_entry(number: u16) -> Problem {
    problem(
        ProblemType::NotFound,
        404,
        format!("emio.toml has no entry for the device {number:03X}"),
    )
}

#[cfg(test)]
mod tests;
