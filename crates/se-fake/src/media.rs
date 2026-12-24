//! The media libraries as the fake SE keeps them (D246 step 4): the
//! files listed, downloaded, uploaded and deleted with their ETags, and
//! the DASD jobs on them (`newDasd`, `checkDasd`, `copyDasd`), each
//! answered and refused as the real SE does where a client's test needs
//! it. The files are [`World::media`], in memory; an upload's body is
//! read after the checks that need none and the `100 Continue`
//! ([`before_body`], then [`stored`]).
//!
//! What the fake SE does not have: a file's directories (a path is a
//! name), a link, a sidecar or tracks file, a tool's lines in a job's
//! messages, a host's own rules for a name that is there.

use ferrite_http::head::RequestHead;
use ferrite_se_api::{
    CheckMeaning, DasdCheck, DasdCheckResult, DasdCopy, DasdInit, FieldError, InUse, LOCK_HELD,
    ListMediaQuery, MediaFile, MediaFileQuery, MediaKind, MediaLibrary, MediaRef, OCTET_STREAM,
    Operation, PathParams, Pointer, Problem, ProblemType, Query, V1, encode_query,
};

use crate::{
    Effect, Reply, TIME, World, job, json, no_content, not_found, param, problem, required,
};

/// The most an upload takes, as the real SE: 64 GiB.
pub const UPLOAD_LIMIT: u64 = 64 << 30;

/// An upload longer than this keeps [`RESERVE`] free, as the real SE's.
const LARGE: u64 = 64 << 20;

/// What stays free for the CPCs' shadow files, 1 GiB.
const RESERVE: u64 = 1 << 30;

/// The control entries of a CPC directory, which its library does not
/// serve, in any case (D231 Q1): the SE API's token and the `.gitignore`
/// that keeps it out of a repository too (D248 Q2), the kept copies of
/// cpc.toml and emio.toml, and the images (D247), which are the image's
/// library. As `ferrite_media::name::CONTROL`, which a test holds it to.
const CONTROL: [&str; 13] = [
    "cpc.toml",
    "cpc.toml.1",
    "emio.toml",
    "emio.toml.1",
    "iocds",
    "profiles",
    "logs",
    "run",
    "dumps",
    "snapshots",
    "se.token",
    ".gitignore",
    "images",
];

/// The image's record, which its library does not have, as
/// ferrite-media's.
const RECORD: &str = "image.toml";

/// A file of a media library, as the fake SE keeps it: a test puts its
/// own in [`World::media`].
#[derive(Clone, Debug)]
pub struct FakeMedium {
    /// Its library.
    pub library: MediaLibrary,
    /// The CPC whose library, or whose image's, it is; none for the
    /// shared one.
    pub cpc: Option<String>,
    /// Its path in the library.
    pub path: String,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// Its kind.
    pub kind: MediaKind,
    /// A shadow file's base image, a path of the same library (D133); of
    /// one in the image's library, a path of the shared one, unless
    /// `base_library` says otherwise.
    pub base: Option<String>,
    /// The library of its base, where it is another than that.
    pub base_library: Option<MediaLibrary>,
    /// The devices that have it attached (D59, D60).
    pub in_use_by: Vec<InUse>,
    /// Another process holds its lock (D231 Q2).
    pub locked: bool,
    /// Whoever holds it only reads it: attached read-only, or a base
    /// image under shadow files. It is downloaded and copied, never
    /// written over, deleted or repaired.
    pub read_only: bool,
    /// A base that Ferrite placed for a system, which its record names: it
    /// is never replaced, repaired or deleted (D247 step 5d).
    pub placed: bool,
    /// The exit code a check of it gives: 0 (clean) by default, 4 or 8;
    /// a repair makes it 0.
    pub check_code: u8,
    /// Its version: each write gives a new one, and a new ETag, as the
    /// real SE's rename gives a new inode.
    pub version: u64,
}

impl FakeMedium {
    /// A file of the CPC `cpc`'s library.
    pub fn of_cpc(cpc: &str, path: &str, bytes: &[u8]) -> Self {
        Self::new(MediaLibrary::Cpc, Some(cpc.into()), path, bytes)
    }

    /// A file of the library of the CPC `cpc`'s image: there while the CPC
    /// has an image with a system.
    pub fn of_image(cpc: &str, path: &str, bytes: &[u8]) -> Self {
        Self::new(MediaLibrary::Image, Some(cpc.into()), path, bytes)
    }

    /// A file of the shared library.
    pub fn shared(path: &str, bytes: &[u8]) -> Self {
        Self::new(MediaLibrary::Shared, None, path, bytes)
    }

    fn new(library: MediaLibrary, cpc: Option<String>, path: &str, bytes: &[u8]) -> Self {
        Self {
            library,
            cpc,
            path: path.into(),
            bytes: bytes.to_vec(),
            kind: kind_of(path),
            base: None,
            base_library: None,
            in_use_by: Vec::new(),
            locked: false,
            read_only: false,
            placed: false,
            check_code: 0,
            version: 0,
        }
    }

    /// Its ETag: a hash (FNV-1a) of its bytes and its version, quoted.
    pub fn etag(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in self.bytes.iter().chain(&self.version.to_le_bytes()) {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("\"m{hash:016x}\"")
    }

    /// Where it is.
    fn place(&self) -> Place {
        Place {
            library: self.library.clone(),
            cpc: self.cpc.clone(),
            path: self.path.clone(),
        }
    }

    /// Whether a CPC or another process writes it.
    fn written(&self) -> bool {
        (self.locked || !self.in_use_by.is_empty()) && !self.read_only
    }

    /// Whether anyone holds it.
    fn held(&self) -> bool {
        self.locked || !self.in_use_by.is_empty()
    }

    /// The library that its base is in.
    fn base_in(&self) -> MediaLibrary {
        self.base_library
            .clone()
            .unwrap_or_else(|| match self.library {
                MediaLibrary::Image => MediaLibrary::Shared,
                _ => self.library.clone(),
            })
    }

    fn view(&self) -> MediaFile {
        MediaFile {
            library: self.library.clone(),
            path: self.path.clone(),
            kind: self.kind.clone(),
            base: self.base.clone(),
            base_library: self.base.is_some().then(|| self.base_in()),
            size: self.bytes.len() as u64,
            modified: Some(TIME.into()),
            etag: self.etag(),
            in_use_by: (!self.in_use_by.is_empty()).then(|| self.in_use_by.clone()),
            locked: Some(self.locked),
        }
    }
}

/// A file's kind by its name's ending, as the fake SE takes it.
fn kind_of(path: &str) -> MediaKind {
    let ending = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ending.as_str() {
        "ckd" | "cckd" | "cckd64" | "fba" | "cfba" => MediaKind::Dasd,
        "aws" | "het" | "tap" => MediaKind::Tape,
        "crd" | "deck" | "jcl" => MediaKind::Cards,
        "prt" | "lst" => MediaKind::Print,
        _ => MediaKind::Other,
    }
}

/// Where a file is, or is to be: its library, the CPC for the CPC's own
/// and its image's, its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    library: MediaLibrary,
    cpc: Option<String>,
    path: String,
}

impl Place {
    fn of(cpc: &str, library: MediaLibrary, path: &str) -> Self {
        let cpc = (library != MediaLibrary::Shared).then(|| cpc.to_owned());
        Self {
            library,
            cpc,
            path: path.into(),
        }
    }

    fn library_name(&self) -> &'static str {
        match self.library {
            MediaLibrary::Shared => "shared",
            MediaLibrary::Image => "image",
            _ => "cpc",
        }
    }

    /// The file's URL, a DASD job's target, as the real SE gives it.
    fn url(&self, cpc: &str) -> String {
        format!(
            "{V1}/cpcs/{cpc}/media/files?{}",
            encode_query(&[
                ("library", self.library_name().into()),
                ("path", self.path.clone())
            ])
        )
    }
}

/// What a DASD job does at its end.
#[derive(Clone, Debug)]
pub(crate) enum DasdWork {
    /// A new volume, these bytes.
    Init(Place, Vec<u8>),
    /// A check, a repair with `true`.
    Check(Place, bool),
    /// A copy, from and to.
    Copy(Place, Place),
}

impl DasdWork {
    /// The files it holds while it runs.
    fn holds(&self) -> Vec<&Place> {
        match self {
            Self::Init(p, _) | Self::Check(p, _) => vec![p],
            Self::Copy(from, to) => vec![from, to],
        }
    }

    /// The files it writes, under the tool's exclusive lock: the new
    /// volume, a repaired one, a copy's new image. A check or a copy only
    /// reads the others, under a shared lock.
    fn writes(&self) -> Vec<&Place> {
        match self {
            Self::Init(p, _) | Self::Check(p, true) | Self::Copy(_, p) => vec![p],
            Self::Check(_, false) => Vec::new(),
        }
    }

    /// Its operation's id.
    fn operation(&self) -> &'static str {
        match self {
            Self::Init(..) => "newDasd",
            Self::Check(..) => "checkDasd",
            Self::Copy(..) => "copyDasd",
        }
    }

    /// Its target, the file it makes or checks.
    pub(crate) fn target(&self) -> &Place {
        match self {
            Self::Init(p, _) | Self::Check(p, _) | Self::Copy(_, p) => p,
        }
    }

    /// Its target's URL.
    pub(crate) fn url(&self, cpc: &str) -> String {
        self.target().url(cpc)
    }
}

/// How the request names a path: by the query, or by a body's member.
#[derive(Clone, Copy)]
enum At<'a> {
    Query,
    Member(&'a str),
}

impl At<'_> {
    fn error(self, detail: String) -> Reply {
        let error = match self {
            Self::Query => FieldError::parameter("path", detail),
            Self::Member(member) => {
                FieldError::member(&Pointer::root().child(member).child("path"), detail)
            }
        };
        problem(Problem::invalid(vec![error]))
    }
}

fn outside(detail: String) -> Reply {
    problem(Problem {
        detail: Some(detail),
        ..Problem::new(ProblemType::OutsideMediaLibrary, 403)
    })
}

fn refusal(kind: ProblemType, status: u16, detail: String) -> Reply {
    problem(Problem {
        detail: Some(detail),
        ..Problem::new(kind, status)
    })
}

/// A path by the rules of `MediaRef` that the fake SE keeps: 403
/// `outside-media-library` for a leading `/`, a component that begins
/// with a dot, a control entry of the CPC directory, the image's record;
/// 422 for an empty
/// path or component, a control character, and for a `new` name what
/// Windows does not take or is not printable ASCII.
fn named(library: &MediaLibrary, path: &str, new: bool, at: At<'_>) -> Result<(), Reply> {
    if path.starts_with('/') {
        return Err(outside(format!("{path}: a path relative to the library")));
    }
    if path.is_empty() || path.split('/').any(str::is_empty) {
        return Err(at.error("an empty path or component".into()));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(at.error("a control character".into()));
    }
    if let Some(c) = path.split('/').find(|c| c.starts_with('.')) {
        return Err(outside(format!("{path}: {c:?} begins with a dot")));
    }
    let first = path.split('/').next().unwrap_or_default();
    if *library == MediaLibrary::Cpc && CONTROL.iter().any(|c| c.eq_ignore_ascii_case(first)) {
        return Err(outside(format!(
            "{path}: {first:?} is a control entry of the CPC directory"
        )));
    }
    if *library == MediaLibrary::Image && path.eq_ignore_ascii_case(RECORD) {
        return Err(outside(format!("{path}: the image's record, not a medium")));
    }
    if new {
        if let Some(c) = path
            .chars()
            .find(|c| !(' '..='~').contains(c) || "\\:<>\"?*|".contains(*c))
        {
            return Err(at.error(format!("{c:?} is not in a new name, as Windows takes it")));
        }
        if path.split('/').any(|c| c.ends_with(['.', ' '])) {
            return Err(at.error("a component ends in a dot or a space".into()));
        }
    }
    Ok(())
}

impl World {
    /// The file at `place`.
    fn medium(&self, place: &Place) -> Option<&FakeMedium> {
        self.media.iter().find(|m| m.place() == *place)
    }

    fn medium_mut(&mut self, place: &Place) -> Option<&mut FakeMedium> {
        self.media.iter_mut().find(|m| m.place() == *place)
    }

    /// A file of `place`'s library whose name differs from its path only
    /// in case (D228 N5).
    fn twin(&self, place: &Place) -> Option<&FakeMedium> {
        self.media.iter().find(|m| {
            m.library == place.library
                && m.cpc == place.cpc
                && m.path != place.path
                && m.path.eq_ignore_ascii_case(&place.path)
        })
    }

    /// The DASD job that holds `place`, if any: its id and its operation.
    fn holder(&self, place: &Place) -> Option<(String, &'static str)> {
        self.pending.iter().find_map(|p| match &p.effect {
            Effect::Dasd { work, .. } if work.holds().contains(&place) => {
                Some((p.id.clone(), work.operation()))
            }
            _ => None,
        })
    }

    /// Whether a DASD job writes `place`, its lock held exclusively.
    fn job_writes(&self, place: &Place) -> bool {
        self.pending.iter().any(|p| match &p.effect {
            Effect::Dasd { work, .. } => work.writes().contains(&place),
            _ => false,
        })
    }

    /// 409 `object-busy` if a DASD job holds one of `places`.
    fn not_held(&self, places: &[&Place]) -> Result<(), Reply> {
        for place in places {
            if let Some((job, operation)) = self.holder(place) {
                return Err(busy(job, operation, &place.path));
            }
        }
        Ok(())
    }

    /// A DASD job's end: the volume made, or copied, or a check's result
    /// (a repair's done), before the job's state.
    pub(crate) fn dasd_done(&mut self, work: &DasdWork) -> Option<DasdCheckResult> {
        self.next_medium += 1;
        let version = self.next_medium;
        match work {
            DasdWork::Init(place, bytes) => {
                let mut m =
                    FakeMedium::new(place.library.clone(), place.cpc.clone(), &place.path, bytes);
                m.kind = MediaKind::Dasd;
                m.version = version;
                self.media.push(m);
                None
            }
            DasdWork::Copy(from, to) => {
                let bytes = self.medium(from).map(|m| m.bytes.clone())?;
                let mut m = FakeMedium::new(to.library.clone(), to.cpc.clone(), &to.path, &bytes);
                m.kind = MediaKind::Dasd;
                m.version = version;
                self.media.push(m);
                None
            }
            DasdWork::Check(place, repair) => {
                let m = self.medium_mut(place)?;
                let code = if m.written() { 12 } else { m.check_code };
                let repaired = *repair && matches!(code, 4 | 8);
                if repaired {
                    m.check_code = 0;
                }
                Some(DasdCheckResult {
                    exit_code: code,
                    meaning: Some(match code {
                        0 => CheckMeaning::Clean,
                        4 => CheckMeaning::Warnings,
                        8 => CheckMeaning::Errors,
                        _ => CheckMeaning::Locked,
                    }),
                    repaired: Some(repaired),
                })
            }
        }
    }
}

/// 409 `object-busy`, the job named, in the real SE's words.
fn busy(job: String, operation: &str, path: &str) -> Reply {
    problem(Problem {
        detail: Some(format!(
            "{path}: the job {job} ({operation}) holds it: wait for its end ({V1}/jobs/{job})"
        )),
        job: Some(job),
        ..Problem::new(ProblemType::ObjectBusy, 409)
    })
}

/// The real SE's refusal of a file a device of the CPC holds.
const ATTACHED: &str = "a device of the CPC has it attached";

/// 409 `in-use`, the devices named: `attached` says what a device does
/// with the file; a file only locked is held by another process, a CPC's
/// ([`LOCK_HELD`], as the real SE says it).
fn in_use(m: &FakeMedium, attached: &str) -> Reply {
    let detail = if m.in_use_by.is_empty() {
        format!("{}: {LOCK_HELD}", m.path)
    } else {
        format!("{}: {attached}", m.path)
    };
    problem(Problem {
        detail: Some(detail),
        in_use_by: (!m.in_use_by.is_empty()).then(|| m.in_use_by.clone().into()),
        ..Problem::new(ProblemType::InUse, 409)
    })
}

/// 409 `exists` for `place`, whose name differs from `there`'s only in
/// case, or is it.
fn exists(place: &Place, there: &FakeMedium) -> Reply {
    let detail = if there.path == place.path {
        format!("{} exists", place.path)
    } else {
        format!(
            "{}: the library has {}, a name that differs only in case, which Windows and \
             macOS take for the same file",
            place.path, there.path
        )
    };
    refusal(ProblemType::Exists, 409, detail)
}

/// Whether `If-Match` admits `tag`: `*`, or one of its tags.
fn admits(if_match: &str, tag: &str) -> bool {
    if_match.trim() == "*" || if_match.split(',').any(|t| t.trim() == tag)
}

fn changed(detail: String) -> Reply {
    refusal(ProblemType::Changed, 412, detail)
}

/// The operations of this module but `uploadMedium`, answered; `None`
/// for another.
pub(crate) fn handle(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Option<Reply> {
    if !matches!(
        op.id,
        "listMedia" | "downloadMedium" | "deleteMedium" | "newDasd" | "checkDasd" | "copyDasd"
    ) {
        return None;
    }
    let cpc = param(params, "cpc").to_owned();
    if world.cpc(&cpc).is_none() {
        return Some(not_found(format!("no CPC {cpc}")));
    }
    Some(
        match op.id {
            "listMedia" => list(world, &cpc, query),
            "downloadMedium" => download(world, &cpc, query),
            "deleteMedium" => delete(world, &cpc, query, head),
            _ => dasd(world, op, &cpc, head, raw, fails),
        }
        .unwrap_or_else(|reply| reply),
    )
}

/// The library of the CPC's image (D247 Q6): 404 where that is the CPC's
/// own, which no system was put on, as the real SE answers.
fn library_there(world: &World, cpc: &str, library: &MediaLibrary) -> Result<(), Reply> {
    if *library != MediaLibrary::Image || has_image(world, cpc) {
        return Ok(());
    }
    Err(not_found(format!(
        "no image library: the image of the CPC {cpc} is its own, with no system put on it"
    )))
}

fn has_image(world: &World, cpc: &str) -> bool {
    world
        .cpcs
        .iter()
        .filter(|c| c.name == cpc)
        .flat_map(|c| c.images.iter().flatten())
        .any(|i| i.system.is_some())
}

fn list(world: &World, cpc: &str, query: &str) -> Result<Reply, Reply> {
    let q = ListMediaQuery::parse(query).map_err(|e| problem(Problem::invalid(e)))?;
    if let Some(library) = &q.library {
        library_there(world, cpc, library)?;
    }
    let image = has_image(world, cpc);
    let mut files: Vec<&FakeMedium> = world
        .media
        .iter()
        .filter(|m| match m.library {
            MediaLibrary::Shared => true,
            MediaLibrary::Image => image && m.cpc.as_deref() == Some(cpc),
            _ => m.cpc.as_deref() == Some(cpc),
        })
        .filter(|m| q.library.as_ref().is_none_or(|l| *l == m.library))
        .collect();
    files.sort_by(|a, b| (a.library_rank(), &a.path).cmp(&(b.library_rank(), &b.path)));
    let files: Vec<MediaFile> = files.iter().map(|m| m.view()).collect();
    Ok(json(200, &files))
}

impl FakeMedium {
    /// The CPC's library first, then the shared one, then the image's.
    fn library_rank(&self) -> u8 {
        match self.library {
            MediaLibrary::Cpc => 0,
            MediaLibrary::Shared => 1,
            _ => 2,
        }
    }

    /// Whether it is a shadow file of the image at `place`.
    fn shadows(&self, place: &Place) -> bool {
        self.base.as_deref() == Some(place.path.as_str())
            && self.base_in() == place.library
            && (place.library == MediaLibrary::Shared || self.cpc == place.cpc)
    }
}

/// A query's library: 422 at `library` for one a client may not name,
/// as the real SE's `Request::of` (D246 step 4). The
/// query's parse, the real SE's as the fake's, refuses a name it does not
/// know first.
fn query_library(library: Option<MediaLibrary>) -> Result<MediaLibrary, Reply> {
    match library {
        None => Ok(MediaLibrary::Cpc),
        Some(known @ (MediaLibrary::Cpc | MediaLibrary::Shared | MediaLibrary::Image)) => Ok(known),
        Some(_) => Err(problem(Problem::invalid(vec![FieldError::parameter(
            "library",
            "cpc, shared or image; host is refused",
        )]))),
    }
}

/// The file a query names, its name checked: where it is.
fn queried(world: &World, cpc: &str, query: &str) -> Result<Place, Reply> {
    let q = MediaFileQuery::parse(query).map_err(|e| problem(Problem::invalid(e)))?;
    let library = query_library(q.library)?;
    named(&library, &q.path, false, At::Query)?;
    library_there(world, cpc, &library)?;
    Ok(Place::of(cpc, library, &q.path))
}

/// `downloadMedium`: refused only by the file's lock, as the real SE:
/// 409 `in-use` where a CPC writes it, or a DASD job
/// does (a repair); a file a check or a copy only reads is sent.
fn download(world: &World, cpc: &str, query: &str) -> Result<Reply, Reply> {
    let place = queried(world, cpc, query)?;
    let Some(m) = world.medium(&place) else {
        return Err(not_found(format!("no file {}", place.path)));
    };
    if m.written() {
        return Err(in_use(m, ATTACHED));
    }
    if world.job_writes(&place) {
        return Err(refusal(
            ProblemType::InUse,
            409,
            format!("{}: {LOCK_HELD}", place.path),
        ));
    }
    Ok(Reply {
        status: 200,
        content_type: OCTET_STREAM,
        body: m.bytes.clone(),
        fields: vec![("ETag", m.etag())],
    })
}

/// 409 `wrong-state` for a base that Ferrite placed for a system.
fn not_placed(m: &FakeMedium) -> Result<(), Reply> {
    if !m.placed {
        return Ok(());
    }
    Err(refusal(
        ProblemType::WrongState,
        409,
        format!(
            "{}: a base that Ferrite placed for a system: it is not replaced, repaired or \
             deleted through the SE",
            m.path
        ),
    ))
}

/// 409 for a file that shadow files rest on, before it is replaced or
/// deleted, as the real SE: a system's base, or `has-shadows`.
fn no_base(world: &World, m: &FakeMedium) -> Result<(), Reply> {
    not_placed(m)?;
    let place = m.place();
    let shadows: Vec<&str> = world
        .media
        .iter()
        .filter(|s| s.shadows(&place))
        .map(|s| s.path.as_str())
        .collect();
    if shadows.is_empty() {
        return Ok(());
    }
    Err(refusal(
        ProblemType::HasShadows,
        409,
        format!(
            "{}: a base image with the shadow files {}",
            place.path,
            shadows.join(", ")
        ),
    ))
}

fn delete(world: &mut World, cpc: &str, query: &str, head: &RequestHead) -> Result<Reply, Reply> {
    let place = queried(world, cpc, query)?;
    let Some(m) = world.medium(&place) else {
        return Err(not_found(format!("no file {}", place.path)));
    };
    world.not_held(&[&place])?;
    let Some(if_match) = head.headers.get("if-match") else {
        return Err(refusal(
            ProblemType::PreconditionRequired,
            428,
            format!("{}: a delete takes If-Match, the ETag read", place.path),
        ));
    };
    no_base(world, m)?;
    if m.held() {
        return Err(in_use(m, ATTACHED));
    }
    let tag = m.etag();
    if !admits(if_match, &tag) {
        return Err(changed(format!(
            "{}: changed since it was read (its ETag is {tag})",
            place.path
        )));
    }
    world.media.retain(|m| m.place() != place);
    Ok(no_content())
}

/// An upload the checks let through: where it goes, and whether it
/// makes a new file.
pub(crate) struct Upload {
    place: Place,
    created: bool,
}

/// `uploadMedium`, the checks that need no body, in the real SE's
/// order: the name (403, 422), a DASD job's hold (409 `object-busy`), a
/// name that differs from one there only in case (409 `exists`), the
/// preconditions (422, 428, 412), the length (413 beyond
/// [`World::upload_limit`]), a base (409), the lock (409 `in-use`), the
/// ETag (412), the room (507 `no-space` beyond [`World::free`]).
pub(crate) fn before_body(
    world: &World,
    params: &PathParams,
    query: &str,
    head: &RequestHead,
    length: Option<u64>,
) -> Result<Upload, Reply> {
    let cpc = param(params, "cpc");
    if world.cpcs.iter().all(|c| c.name != cpc) {
        return Err(not_found(format!("no CPC {cpc}")));
    }
    let q = MediaFileQuery::parse(query).map_err(|e| problem(Problem::invalid(e)))?;
    let library = query_library(q.library)?;
    let place = Place::of(cpc, library, &q.path);
    let there = world.medium(&place);
    named(&place.library, &place.path, there.is_none(), At::Query)?;
    library_there(world, cpc, &place.library)?;
    world.not_held(&[&place])?;
    if let Some(twin) = world.twin(&place) {
        return Err(exists(&place, twin));
    }
    let if_match = head.headers.get("if-match");
    let if_none = head.headers.get("if-none-match");
    match (there, if_match, if_none) {
        (_, _, Some(other)) if other.trim() != "*" => {
            return Err(problem(Problem::invalid(vec![FieldError::parameter(
                "If-None-Match",
                "only `*`, for a write that creates",
            )])));
        }
        (_, None, None) => {
            return Err(refusal(
                ProblemType::PreconditionRequired,
                428,
                format!(
                    "{}: an upload takes If-None-Match: * for a new file, or If-Match with \
                     the ETag read for one it replaces",
                    place.path
                ),
            ));
        }
        (Some(_), _, Some(_)) => return Err(changed(format!("{} exists", place.path))),
        (None, Some(_), _) => return Err(changed(format!("no file {}", place.path))),
        _ => {}
    }
    if let Some(n) = length.filter(|n| *n > world.upload_limit) {
        return Err(too_large(n, world.upload_limit));
    }
    if let Some(m) = there {
        no_base(world, m)?;
        if m.held() {
            return Err(in_use(m, ATTACHED));
        }
        let tag = m.etag();
        if !if_match.is_some_and(|t| admits(t, &tag)) {
            return Err(changed(format!(
                "{}: changed since it was read (its ETag is {tag})",
                place.path
            )));
        }
    }
    let large = length.is_some_and(|n| n > LARGE);
    let needed = length.unwrap_or(0) + if large { RESERVE } else { 0 };
    if let (Some(n), Some(free)) = (length, world.free)
        && free < needed
    {
        return Err(refusal(
            ProblemType::NoSpace,
            507,
            format!(
                "{}: the upload needs {} MiB, and {}{} MiB are free there",
                place.path,
                n.div_ceil(1 << 20),
                if large {
                    "1024 MiB more stay free for the CPCs' shadow files, but "
                } else {
                    ""
                },
                free >> 20
            ),
        ));
    }
    Ok(Upload {
        created: there.is_none(),
        place,
    })
}

/// 413 for an upload of `n` bytes, or of a body past the bound.
pub(crate) fn too_large(n: u64, limit: u64) -> Reply {
    problem(Problem {
        status: Some(413),
        detail: Some(format!("{n} bytes: an upload takes {limit} bytes at most")),
        ..Problem::default()
    })
}

/// `uploadMedium`'s body stored: 201 for a new file, 200 for one
/// replaced, its new ETag in the answer.
pub(crate) fn stored(world: &mut World, upload: Upload, body: Vec<u8>) -> Reply {
    world.next_medium += 1;
    let version = world.next_medium;
    let place = upload.place;
    let tag = match world.medium_mut(&place) {
        Some(m) => {
            m.bytes = body;
            m.version = version;
            m.etag()
        }
        None => {
            let mut m =
                FakeMedium::new(place.library.clone(), place.cpc.clone(), &place.path, &body);
            m.version = version;
            let tag = m.etag();
            world.media.push(m);
            tag
        }
    };
    let mut reply = no_content();
    reply.status = if upload.created { 201 } else { 200 };
    reply.fields.push(("ETag", tag));
    reply
}

/// A `MediaRef` of a DASD job, its library as the real SE takes it (D246
/// step 4), 422 for one it does not know; its name checked, `new` by the
/// rules of a name the SE creates.
fn reference(
    world: &World,
    cpc: &str,
    r: &MediaRef,
    member: &str,
    new: bool,
) -> Result<Place, Reply> {
    let library = match &r.library {
        None => MediaLibrary::Cpc,
        Some(library) if library.is_known() => library.clone(),
        Some(other) => return Err(unfit(member, format!("library {:?}", other.name()))),
    };
    named(&library, &r.path, new, At::Member(member))?;
    library_there(world, cpc, &library)?;
    Ok(Place::of(cpc, library, &r.path))
}

/// A file a DASD job reads: 404 where none is there.
fn existing<'a>(world: &'a World, place: &Place) -> Result<&'a FakeMedium, Reply> {
    world
        .medium(place)
        .ok_or_else(|| not_found(format!("no file {}", place.path)))
}

/// A file a DASD job makes: 409 `exists` where it, or a name that differs
/// from it only in case, is there.
fn absent(world: &World, place: &Place) -> Result<(), Reply> {
    match world.medium(place).or_else(|| world.twin(place)) {
        Some(there) => Err(exists(place, there)),
        None => Ok(()),
    }
}

/// 422 `invalid` for the body's member `member`.
fn unfit(member: &str, detail: impl Into<String>) -> Reply {
    problem(Problem::invalid(vec![FieldError::member(
        &Pointer::root().child(member),
        detail,
    )]))
}

/// A new volume's members, in the real SE's order: its size by its device
/// type's kind (cylinders for a CKD one, blocks for an FBA one), its VTOC
/// (a CKD volume's), its format.
fn new_volume(r: &DasdInit) -> Result<(), Reply> {
    let ckd = !r.kind.is_fba();
    match (ckd, r.cylinders, r.blocks) {
        (true, _, Some(_)) => return Err(unfit("blocks", "for an FBA volume")),
        (false, Some(_), _) => return Err(unfit("cylinders", "for a CKD volume")),
        (true, Some(c), None) if !(1..=u32::from(u16::MAX)).contains(&c) => {
            return Err(unfit("cylinders", "1 to 65535"));
        }
        (false, None, Some(b)) if !(1..=u64::from(u32::MAX)).contains(&b) => {
            return Err(unfit("blocks", format!("1 to {}", u32::MAX)));
        }
        _ => {}
    }
    match r.vtoc {
        Some(_) if !ckd => return Err(unfit("vtoc", "for a CKD volume")),
        Some(v) if !(1..=u32::from(u16::MAX)).contains(&v) => {
            return Err(unfit("vtoc", "1 to 65535 tracks"));
        }
        _ => {}
    }
    match r.format.as_ref().map(|f| f.name()) {
        Some("ckd" | "cckd" | "cckd64") if !ckd => {
            Err(unfit("format", "fba or cfba for an FBA volume"))
        }
        Some("fba" | "cfba") if ckd => Err(unfit("format", "ckd, cckd or cckd64 for a CKD volume")),
        _ => Ok(()),
    }
}

/// `newDasd`, `checkDasd` and `copyDasd`: the request checked in the real
/// SE's order (D246 step 4), so that a request with more than one fault
/// meets the same refusal from both; a job that holds its files while it
/// runs (409 `object-busy` for another that wants one of them).
fn dasd(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Result<Reply, Reply> {
    let work = match op.id {
        "newDasd" => {
            let r: DasdInit = required(raw)?;
            new_volume(&r)?;
            let place = reference(world, cpc, &r.file, "file", true)?;
            absent(world, &place)?;
            world.not_held(&[&place])?;
            let volser = r.volser.as_deref().unwrap_or("FERRIT");
            let bytes = format!("{} {volser}\n", r.kind.0).into_bytes();
            DasdWork::Init(place, bytes)
        }
        "checkDasd" => {
            let r: DasdCheck = required(raw)?;
            let repair = r.repair.unwrap_or(false);
            if repair && r.shadow.is_some() {
                return Err(unfit("shadow", "a repair takes one image, not a chain"));
            }
            let place = reference(world, cpc, &r.file, "file", false)?;
            let m = existing(world, &place)?;
            if let Some(s) = &r.shadow {
                reference(world, cpc, s, "shadow", false)?;
            }
            world.not_held(&[&place])?;
            if repair {
                not_placed(m)?;
            }
            if repair && m.held() {
                return Err(in_use(m, "a device of the CPC has it attached: no repair"));
            }
            DasdWork::Check(place, repair)
        }
        _ => {
            let r: DasdCopy = required(raw)?;
            let from = reference(world, cpc, &r.from, "from", false)?;
            let m = existing(world, &from)?;
            if let Some(s) = &r.shadow {
                reference(world, cpc, s, "shadow", false)?;
            }
            let to = reference(world, cpc, &r.to, "to", true)?;
            absent(world, &to)?;
            world.not_held(&[&from, &to])?;
            if m.written() {
                return Err(in_use(m, "a device of the CPC writes it: no copy"));
            }
            DasdWork::Copy(from, to)
        }
    };
    let effect = Effect::Dasd {
        cpc: cpc.into(),
        work,
    };
    Ok(job(world, op, cpc, head, effect, fails))
}

#[cfg(test)]
mod tests {
    use super::{CONTROL, RECORD};

    /// The fake refuses in the CPC's library what the SE refuses there:
    /// ferrite-media's control entries, all of them.
    #[test]
    fn control_entries_are_the_ses() {
        assert_eq!(CONTROL, ferrite_media::name::CONTROL);
        assert_eq!(RECORD, ferrite_media::name::RECORD);
    }
}
