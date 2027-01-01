//! A new CPC directory from a template, with a system's volumes on it as
//! its image (D234, D247): `ferrite cpc new`; and the bases of a system,
//! which `ferrite image new` shares ([`crate::image`]).
//!
//! With a system, the system is checked against the template's hardware
//! first ([`crate::check`]): an error refuses it before anything is
//! read or written. Then each release file is checked by its size and
//! SHA-256, all of them before anything is written, and placed as a
//! read-only base in the shared media library,
//! `$FERRITE_HOME/media/<system>-<version>/` (or under the storage root
//! `bases`, [`crate::storage`]); the CPC directory's drives
//! read the bases and write shadow files of their own (D133). Two CPCs of
//! a release share its bases; a base whose SHA-256 is no longer the one
//! placed is refused. The CPC directory is written whole by
//! `ferrite_se::create` (D234 N1), or not at all, the system's volumes
//! the image's (`image` in their entries of `emio.toml`, their shadow
//! files in `images/<IMAGE>/dasd/` or under the storage root `volumes`,
//! Q4, Q6); the print and punch files of the template's devices go under
//! the storage root `output` where it is set.

use std::fs::File;
use std::path::{Path, PathBuf};

use ferrite_command::message::{Message, number};
use ferrite_media::sha256 as sha;
use serde::{Deserialize, Serialize};

use crate::check;
use crate::compose;
use crate::space;
use crate::storage::{self, Roots};
use crate::system::{Form, ReleaseFile, System};
use crate::template::Template;

/// What `ferrite cpc new` makes.
#[derive(Clone, Debug)]
pub struct NewRequest {
    /// The CPC's name.
    pub name: String,
    /// The directory the release's archive unpacked to; none when every
    /// base is placed already, or without a system.
    /// Where it is none and a base is not placed, `release` looks for
    /// the release.
    pub release: Option<PathBuf>,
    /// The CPC directory; `$FERRITE_HOME/cpcs/<name>` unless given.
    pub dir: Option<PathBuf>,
    /// `$FERRITE_HOME`.
    pub home: PathBuf,
    /// Ferrite's own settings, [`storage::settings`].
    pub settings: Option<PathBuf>,
    /// The version of Ferrite, which the IOCDS's header names.
    pub version: String,
    /// The image's name; the system's `image` where none is given (Q5).
    pub image: Option<String>,
    /// How the template's ports are taken (N2).
    pub ports: crate::ports::Choice,
    /// Whether the CPC directory has all that the CPC needs, so that a
    /// copy of it alone is a whole CPC: the system's bases in its image's
    /// `bases/`, and no storage root taken for its files
    /// (`--standalone`). Of no effect without a system.
    pub standalone: bool,
}

/// The record of the bases placed in a base directory,
/// `.ferrite-base.toml`: per base the release file's SHA-256 and form,
/// and the base's own SHA-256, which differs from the release file's
/// where a plain file was copied to a compressed base.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    /// The bases, by their paths in the base directory.
    #[serde(default, rename = "base")]
    pub bases: Vec<PlacedBase>,
}

/// A base of [`Placed`].
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedBase {
    /// Its path in the base directory, the release file's.
    pub path: String,
    /// The release file's SHA-256.
    pub release_sha256: String,
    /// The release file's format.
    pub form: Form,
    /// The base's SHA-256.
    pub sha256: String,
}

/// The file of [`Placed`] in a base directory: a dot-file, which the
/// media library does not list (D231 Q1).
pub const PLACED: &str = ".ferrite-base.toml";

impl Placed {
    /// The record of the base directory `dir`; an empty one where it has
    /// none.
    pub fn read(dir: &Path) -> Result<Placed, String> {
        let p = dir.join(PLACED);
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                ferrite_se::config::from_toml(&text).map_err(|e| format!("{}: {e}", p.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Placed::default()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Writes the record by a new file and a rename, so that it is the
    /// old record or the new one.
    fn write(&self, dir: &Path) -> Result<(), String> {
        let text = format!(
            "# The bases `ferrite cpc new` placed here: per base the release \
             file's\n# SHA-256 and format, and the base's own SHA-256.\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        let p = dir.join(PLACED);
        let new = dir.join(format!("{PLACED}.new"));
        std::fs::write(&new, text).map_err(|e| format!("{}: {e}", new.display()))?;
        std::fs::rename(&new, &p).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// The base `path`.
    pub fn get(&self, path: &str) -> Option<&PlacedBase> {
        self.bases.iter().find(|b| b.path == path)
    }

    fn set(&mut self, base: PlacedBase) {
        self.bases.retain(|b| b.path != base.path);
        self.bases.push(base);
    }
}

/// The large files whose hashing tells its progress (FE0828I), and the
/// step between two lines.
const PROGRESS_STEP: u64 = 256 << 20;

/// The SHA-256 and size of the file `path`, with FE0828I after each
/// 256 MiB of a file larger than that.
pub fn hash(path: &Path, size: u64, out: &mut dyn FnMut(Message)) -> Result<(String, u64), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    hash_read(&file, path, size, out)
}

/// [`hash`] of what `reader` reads, the file `name` of `size` bytes: a
/// handle already opened, and locked, by the caller (D246).
pub fn hash_read(
    reader: impl std::io::Read,
    name: &Path,
    size: u64,
    out: &mut dyn FnMut(Message),
) -> Result<(String, u64), String> {
    let mut next = PROGRESS_STEP;
    let (d, n) = sha::read(reader, &mut |done| {
        if size > PROGRESS_STEP && done >= next {
            next += PROGRESS_STEP;
            out(Message::info(
                number::RECIPE_PROGRESS,
                format!(
                    "{}: {} of {} MiB hashed",
                    name.display(),
                    done >> 20,
                    size.div_ceil(1 << 20)
                ),
            ));
        }
    })
    .map_err(|e| format!("{}: {e}", name.display()))?;
    Ok((sha::hex(&d), n))
}

/// Asked for a system's release where a base of it is not placed and no
/// directory of it is known: given the system, the directory of the
/// downloads and that of the bases, it may fetch the release into the
/// first ([`crate::fetch::fetch`]), after [`room_to_fetch`], and returns its
/// directory, or none, which refuses the system with the page to get it
/// from.
pub type Fetch<'a> = &'a mut dyn FnMut(&System, &Path, &Path) -> Result<Option<PathBuf>, String>;

/// The directory of the release of `system`, a base of which is not
/// placed yet: `given`; else the release fetched before into `downloads`,
/// or what `fetch` gives, asked with the directory of the bases `bases`.
fn release(
    system: &System,
    given: Option<&Path>,
    downloads: &Path,
    bases: &Path,
    fetch: Fetch,
) -> Result<Option<PathBuf>, String> {
    if let Some(given) = given {
        return Ok(Some(given.to_path_buf()));
    }
    match crate::fetch::fetched(system, downloads) {
        Some(dir) => Ok(Some(dir)),
        None => fetch(system, downloads, bases),
    }
}

/// `ferrite cpc new`: the CPC `req.name` from the template `template`,
/// with the system `system` on it; `fetch` is asked for the release where
/// it is needed and not there. Returns the CPC directory written.
pub fn new_cpc(
    template: &Template,
    system: Option<&System>,
    req: &NewRequest,
    fetch: Fetch,
    out: &mut dyn FnMut(Message),
) -> Result<PathBuf, String> {
    let dir = new_dir(req)?;
    let roots = Roots::read(req.settings.as_deref(), &req.home)?;
    let Some(system) = system else {
        let written = write_cpc(template, None, req, &dir, &roots)?;
        written.ports.iter().cloned().for_each(&mut *out);
        out(Message::info(
            number::RECIPE_WRITTEN,
            format!(
                "CPC {} in {}, from the template {} ({}), without a system; IOCDS {} built{}",
                req.name,
                dir.display(),
                template.manifest.name,
                template.manifest.title,
                written.built.join(", "),
                written.outside(None)
            ),
        ));
        return Ok(dir);
    };
    let m = &system.manifest;
    let image = crate::name::image(req.image.as_deref().unwrap_or(&m.image))?;

    // The system against the hardware (D247 Q3), before anything is
    // read or written.
    let hw = check::Hardware::read(&template.files_for(&req.name))
        .map_err(|e| format!("template {}: {e}", template.manifest.name))?;
    let errors = checked(
        system,
        &hw,
        template_model(Some(template), system).as_deref(),
        out,
    );
    if errors > 0 {
        return Err(not_fitting(
            system,
            &format!("the template {}", template.manifest.name),
            errors,
        ));
    }

    // With `--standalone` the CPC directory has all the CPC needs: the
    // bases placed beside it first, and no storage root for its files.
    let own = if req.standalone {
        let beside = dir.parent().unwrap_or(Path::new(""));
        let to = dir.join(compose::image_bases(&image));
        Some(Own::new(beside, &req.name, to)?)
    } else {
        None
    };
    let shared = roots.clone();
    let roots = if req.standalone {
        Roots::default()
    } else {
        roots
    };

    // The places under the storage roots, refused where another CPC or
    // image of the name has files there, before anything is placed.
    let volumes = roots.volumes_of(&req.name, &image);
    if let Some(v) = &volumes {
        storage::unused(v, "shadow files")?;
    }

    let bases = place_bases(
        system,
        req.release.as_deref(),
        &req.home,
        &shared,
        own.as_ref(),
        fetch,
        out,
    )?;
    let base_ref = if own.is_some() {
        compose::image_bases(&image)
    } else {
        base_ref(&dir, &req.home, &bases.dir)?
    };
    let files = compose::image_files(system, &image, &base_ref, volumes.as_deref(), &req.version);
    let written = write_cpc(template, Some((system, &files)), req, &dir, &roots)?;
    if let Some(own) = &own
        && let Err(e) = own.rename(&bases.dir)
    {
        // The CPC directory made just now.
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    written.ports.iter().cloned().for_each(&mut *out);
    out(Message::info(
        number::RECIPE_WRITTEN,
        format!(
            "CPC {} in {}, from the template {} with the system {} ({} {}) as its image {image}: \
             {} bases in {}, {} placed now and {} there already; IOCDS {} built{}",
            req.name,
            dir.display(),
            template.manifest.name,
            m.system,
            m.title,
            m.version,
            m.files.len(),
            bases.dir.display(),
            bases.placed,
            bases.found,
            written.built.join(", "),
            written.outside(files.volumes.as_deref())
        ),
    ));
    Ok(dir)
}

/// A CPC that is made neither from a template nor with a system: its files,
/// by their paths in the CPC directory, the directories to make there, and
/// its volumes, each new and empty, by their paths there
/// (`ferrite cpc new` with the hardware as options, D278).
#[derive(Clone, Debug, Default)]
pub struct Parts {
    /// The files and their texts.
    pub files: Vec<(String, String)>,
    /// The directories.
    pub directories: Vec<String>,
    /// The volumes; their directories are among [`Self::directories`].
    pub volumes: Vec<ferrite_dasd::InitRequest>,
}

/// `ferrite cpc new` with the hardware as options: the CPC `req.name` of
/// `parts`, whole or not at all: when a volume cannot be made, as on a full
/// disk, the CPC directory goes again. Returns the CPC directory, and the
/// places under the storage roots, for the caller's message.
pub fn new_of_parts(
    parts: Parts,
    req: &NewRequest,
    out: &mut dyn FnMut(Message),
) -> Result<(PathBuf, String), String> {
    let dir = new_dir(req)?;
    let roots = Roots::read(req.settings.as_deref(), &req.home)?;
    let what = || "the files of the new CPC".to_string();
    let written = write_files(
        parts.files,
        parts.directories,
        None,
        &what,
        req,
        &dir,
        &roots,
    )?;
    for v in parts.volumes {
        let v = ferrite_dasd::InitRequest {
            path: dir.join(&v.path),
            ..v
        };
        if let Err(e) = ferrite_dasd::init(&v, &mut |_| {}) {
            // The CPC directory made just now.
            let _ = std::fs::remove_dir_all(&dir);
            storage::unmake(&written.made);
            return Err(format!("{e}; no CPC is written"));
        }
    }
    written.ports.iter().cloned().for_each(&mut *out);
    Ok((dir, written.outside(None)))
}

/// The directory of the new CPC of `req`, which must not be there.
fn new_dir(req: &NewRequest) -> Result<PathBuf, String> {
    crate::name::cpc(&req.name)?;
    let dir = req
        .dir
        .clone()
        .unwrap_or_else(|| req.home.join("cpcs").join(&req.name));
    if std::fs::symlink_metadata(&dir).is_ok() {
        return Err(there_already(&dir));
    }
    Ok(dir)
}

/// The check of the system `system` against the hardware `hw` (D247
/// Q3), each line said and then the result; `model` the processor model
/// of the system's own template, for the warning of another. Returns the
/// number of errors.
pub fn checked(
    system: &System,
    hw: &check::Hardware,
    model: Option<&str>,
    out: &mut dyn FnMut(Message),
) -> usize {
    let lines = check::check(&system.manifest, hw, model);
    for l in &lines {
        out(l.message());
    }
    out(check::summary(&system.manifest, hw, &lines));
    lines
        .iter()
        .filter(|l| l.severity == check::Severity::Error)
        .count()
}

/// The refusal of a system that does not fit `on`, of `errors` errors.
pub fn not_fitting(system: &System, on: &str, errors: usize) -> String {
    format!(
        "the system {} does not fit {on}: {errors} error{} (FE0831E); nothing is written",
        system.manifest.system,
        if errors == 1 { "" } else { "s" }
    )
}

/// The bases of a system, placed ([`place_bases`]).
#[derive(Clone, Debug)]
pub struct Bases {
    /// Their directory: in the shared media library,
    /// `$FERRITE_HOME/media/<system>-<version>/`, or under the storage root
    /// `bases`; or that of [`Own`].
    pub dir: PathBuf,
    /// How many were placed now.
    pub placed: usize,
    /// How many were there already, and right.
    pub found: usize,
}

/// The bases of an image's own (`--standalone`) while they are placed:
/// their directory is built beside its place, on the same file system, and
/// renamed there once the CPC directory or the image's is written. What
/// is left of it goes when this does; what a killed process left goes when
/// the next places bases for the same name, which the lock of a file
/// beside the directory tells from one at work.
#[derive(Debug)]
pub struct Own {
    /// Where they are placed: `.<name>.bases`.
    dir: PathBuf,
    /// The file beside it, `.<name>.bases.lock`, held locked until this
    /// goes.
    lock: Option<(PathBuf, File)>,
    /// The directories made for it, to take back.
    made: Vec<PathBuf>,
    /// Where they are to be, which the messages name.
    to: PathBuf,
}

impl Own {
    /// For the bases to be in `to`, placed in `beside` as a hidden
    /// directory of the name `name`.
    pub fn new(beside: &Path, name: &str, to: PathBuf) -> Result<Own, String> {
        let made = storage::make(&[beside.to_path_buf()])?;
        let lock = beside.join(format!(".{name}.bases.lock"));
        let file = match crate::fetch::locked(
            &lock,
            &format!("bases of a new {name} are being placed here already"),
        ) {
            Ok(file) => file,
            Err(e) => {
                storage::unmake(&made);
                return Err(e.to_string());
            }
        };
        // From here on what fails is taken back.
        let own = Own {
            dir: beside.join(format!(".{name}.bases")),
            lock: Some((lock, file)),
            made,
            to,
        };
        remove_tree(&own.dir)
            .and_then(|()| std::fs::create_dir(&own.dir))
            .map_err(|e| format!("{}: {e}", own.dir.display()))?;
        Ok(own)
    }

    /// Renames them to `to`, whose parent is there.
    pub fn rename(&self, to: &Path) -> Result<(), String> {
        std::fs::rename(&self.dir, to).map_err(|e| format!("{}: {e}", to.display()))
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        let _ = remove_tree(&self.dir);
        if let Some((path, file)) = self.lock.take() {
            crate::fetch::unlocked(&path, file);
        }
        storage::unmake(&self.made);
    }
}

/// Removes the directory `dir` with what is in it, bases too, which are
/// read-only: Windows removes no such file on every file system. One that
/// is not there is removed, and of a link the link alone.
pub fn remove_tree(dir: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    fn writable(dir: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                writable(&entry.path())?;
            } else if kind.is_file() {
                let mut p = entry.metadata()?.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                p.set_readonly(false);
                std::fs::set_permissions(entry.path(), p)?;
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = writable(dir);
    }
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Where a base not placed yet comes from.
enum Origin {
    /// The release's file.
    Release(PathBuf),
    /// The same base in the shared media library, with its record.
    Shared(PathBuf, PlacedBase),
}

/// The bases of the system `system` in the directory of the bases
/// of the home `home` and its storage roots `roots`
/// ([`Roots::bases`]): each release file checked by its size and SHA-256,
/// or the base already placed by the SHA-256 it was placed with, all of
/// them before anything is written (D234 Q6); then the release files not
/// placed yet placed from `given`, the directory the release's archive
/// unpacked to, or where that is none from the release in the downloads,
/// which `fetch` may put there.
///
/// With `own` they are the image's own and go there; the ones that the
/// shared media library has are taken from it where no release is given.
pub fn place_bases(
    system: &System,
    given: Option<&Path>,
    home: &Path,
    roots: &Roots,
    own: Option<&Own>,
    fetch: Fetch,
    out: &mut dyn FnMut(Message),
) -> Result<Bases, String> {
    let m = &system.manifest;
    let shared = roots.bases(home).join(system.base_name());
    let bases = own.map_or_else(|| shared.clone(), |o| o.dir.clone());
    // The directory as the messages name it.
    let named = own.map_or_else(|| shared.clone(), |o| o.to.clone());
    let mut placed = Placed::read(&bases)?;

    // Every file checked before anything is written (D234 Q6): a base
    // that is there by the SHA-256 it was placed with, a release file by
    // the system's. The bases first, before a release is fetched.
    let mut missing = Vec::new();
    for f in &m.files {
        let base = bases.join(&f.path);
        if std::fs::symlink_metadata(&base).is_ok() {
            let want = match placed.get(&f.path) {
                Some(p) if p.release_sha256 == f.sha256 => p.sha256.clone(),
                Some(p) => {
                    return Err(format!(
                        "{}: placed from a release file of SHA-256 {}, not the system's {}: \
                         another release under the same name; remove {} to place this one",
                        base.display(),
                        p.release_sha256,
                        f.sha256,
                        bases.display()
                    ));
                }
                None if f.form.compressed() => f.sha256.clone(),
                None => {
                    return Err(format!(
                        "{}: there, but not placed by `ferrite cpc new` ({PLACED} does not \
                         name it): remove it to place it from the release",
                        base.display()
                    ));
                }
            };
            let (got, _) = hash(&base, f.size, out)?;
            if got != want {
                return Err(format!(
                    "{}: SHA-256 {got}, not {want} as placed: the base has changed since it was \
                     placed. A base is never written: its CPCs write shadow files. Remove it to \
                     place it again from the release",
                    base.display()
                ));
            }
            out(Message::info(
                number::RECIPE_CHECKED,
                format!("{}: SHA-256 {got} as placed", base.display()),
            ));
            // Its stamp, which its activations compare (D246 Q6).
            crate::stamp::stamp_placed(&base, &got, out);
        } else {
            missing.push(f);
        }
    }
    // What the room is looked at for: the image's own bases, none of which
    // is there yet, on the CPC directory's file system, else the shared
    // ones.
    let root = own.map_or_else(|| roots.bases(home), |o| o.to.clone());
    if own.is_some() {
        room(system, &root)?;
    }
    let mut steps: Vec<(&ReleaseFile, Origin)> = Vec::new();
    if own.is_some() && given.is_none() {
        let there = Placed::read(&shared)?;
        let mut rest = Vec::new();
        for f in missing {
            let base = shared.join(&f.path);
            // One without a record is the release's file as it is, as
            // above.
            let record = there.get(&f.path).cloned().or_else(|| {
                f.form.compressed().then(|| PlacedBase {
                    path: f.path.clone(),
                    release_sha256: f.sha256.clone(),
                    form: f.form,
                    sha256: f.sha256.clone(),
                })
            });
            let record = record.filter(|p| p.release_sha256 == f.sha256 && base.is_file());
            let Some(p) = record else {
                rest.push(f);
                continue;
            };
            let (got, _) = hash(&base, f.size, out)?;
            if got == p.sha256 {
                out(Message::info(
                    number::RECIPE_CHECKED,
                    format!("{}: SHA-256 {got} as placed", base.display()),
                ));
                steps.push((f, Origin::Shared(base, p)));
            } else {
                // The image takes the release's instead; the CPCs whose
                // shadow files rest on this one learn it here first.
                out(Message::warning(
                    number::BASE_CHANGED,
                    format!(
                        "{}: SHA-256 {got}, not {} as placed: the base has changed since it was \
                         placed, so it is not copied; the drives of the CPCs that read it are \
                         not attached. Remove it to place it again from the release",
                        base.display(),
                        p.sha256
                    ),
                ));
                rest.push(f);
            }
        }
        missing = rest;
    }
    let release = if missing.is_empty() {
        None
    } else {
        // Before a release is fetched, and again with it there, which stays
        // for the next time.
        room(system, &root)?;
        let release = release(system, given, &roots.downloads(home), &root, fetch)?;
        room(system, &root)?;
        release
    };
    for f in missing {
        let base = named.join(&f.path);
        let Some(release) = &release else {
            return Err(format!(
                "{}: not placed yet: give the directory {}'s archive {} unpacks to ({}, {}){}",
                base.display(),
                m.title,
                m.archive,
                m.unpacks_to,
                m.page,
                if crate::fetch::fetchable(system) {
                    format!(
                        ", or have Ferrite fetch it: --fetch, or `ferrite systems fetch {}`",
                        m.system
                    )
                } else {
                    String::new()
                }
            ));
        };
        let from = release.join(&f.path);
        let size = match std::fs::metadata(&from) {
            Ok(meta) if meta.is_file() => meta.len(),
            _ => {
                return Err(format!(
                    "{}: not there; the system needs this file of {} {} ({}, {} bytes, \
                     SHA-256 {}): is {} the directory {} unpacks to?",
                    from.display(),
                    m.title,
                    m.version,
                    f.path,
                    f.size,
                    f.sha256,
                    release.display(),
                    m.archive
                ));
            }
        };
        if size != f.size {
            return Err(format!(
                "{}: {size} bytes, not {} as in {} {}: another release, or a file changed since \
                 it was unpacked",
                from.display(),
                f.size,
                m.title,
                m.version
            ));
        }
        let (got, _) = hash(&from, f.size, out)?;
        if got != f.sha256 {
            return Err(format!(
                "{}: SHA-256 {got}, not {} as in {} {} ({} of {}): another release under the \
                 same name, or a file changed since it was unpacked; nothing is written",
                from.display(),
                f.sha256,
                m.title,
                m.version,
                m.archive,
                m.page
            ));
        }
        out(Message::info(
            number::RECIPE_CHECKED,
            format!(
                "{}: SHA-256 {got} as in {} {}",
                from.display(),
                m.title,
                m.version
            ),
        ));
        steps.push((f, Origin::Release(from)));
    }

    for (f, from) in &steps {
        let base = bases.join(&f.path);
        let sha256 = place(f, from, &base, &named.join(&f.path), out)?;
        placed.set(PlacedBase {
            path: f.path.clone(),
            release_sha256: f.sha256.clone(),
            form: f.form,
            sha256,
        });
        placed.write(&bases)?;
        // Its stamp, once the record names it and it is read-only, whose
        // change of mode changes its ctime (D246).
        crate::stamp::stamp_placed(&base, &placed.get(&f.path).expect("set above").sha256, out);
    }
    Ok(Bases {
        dir: named,
        placed: steps.len(),
        found: m.files.len() - steps.len(),
    })
}

/// Refuses the placing of the bases of `system` in the directory of the
/// bases `root`, there or yet to be made, where its file system has too
/// little room for those not there ([`space::enough`]).
pub fn room(system: &System, root: &Path) -> Result<(), String> {
    space::enough(
        root,
        missing(system, root),
        &format!("placing the bases of {}", system.manifest.system),
    )
}

/// Refuses the fetch of the release of `system` into `downloads` for its
/// bases in `root`, where one of them has too little room: for the archive
/// with what is unpacked of it ([`crate::fetch::room`]), for the bases
/// ([`room`]), and where the two are on one file system for what is
/// unpacked with the bases, which are copied from it once the archive is
/// gone.
pub fn room_to_fetch(system: &System, downloads: &Path, root: &Path) -> Result<(), String> {
    crate::fetch::room(system, downloads)?;
    room(system, root)?;
    if !space::shared(downloads, root) {
        return Ok(());
    }
    let bases = missing(system, root);
    let needs = crate::fetch::unpacked(system).saturating_add(bases);
    space::enough(
        downloads,
        needs.saturating_sub(crate::fetch::left_over(system, downloads)),
        &format!(
            "the release of {} with its bases, {} MiB of them,",
            system.manifest.system,
            space::mib(bases)
        ),
    )
}

/// The bytes of the bases of `system` that are not in the directory of the
/// bases `root`. A plain image counts as nothing: how large its compressed
/// copy gets is known only once it is made.
fn missing(system: &System, root: &Path) -> u64 {
    let bases = root.join(system.base_name());
    let missing =
        system.manifest.files.iter().filter(|f| {
            f.form.compressed() && std::fs::symlink_metadata(bases.join(&f.path)).is_err()
        });
    missing.fold(0, |n, f| n.saturating_add(f.size))
}

/// Whether every base of the system `system` is in `root` as
/// [`place_bases`] placed it, by its record and without a hash, so that
/// the system is put on without its release.
pub fn all_placed(system: &System, root: &Path) -> bool {
    let bases = root.join(system.base_name());
    let Ok(placed) = Placed::read(&bases) else {
        return false;
    };
    system.manifest.files.iter().all(|f| {
        bases.join(&f.path).is_file()
            && match placed.get(&f.path) {
                Some(p) => p.release_sha256 == f.sha256,
                None => f.form.compressed(),
            }
    })
}

/// The bases' directory `bases` as the CPC directory `dir` names it: by a
/// path relative to it where both are in their default places,
/// `$FERRITE_HOME/cpcs/<name>` and `$FERRITE_HOME/media/<system>-<version>`
/// of the home `home` (`../../media/<system>-<version>`), by its absolute
/// path elsewhere, as under the storage root `bases`.
pub fn base_ref(dir: &Path, home: &Path, bases: &Path) -> Result<String, String> {
    let absolute = |p: &Path| std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()));
    let parent = dir.parent().unwrap_or(Path::new(""));
    let library = bases.parent().unwrap_or(Path::new(""));
    if absolute(parent)? == absolute(&home.join("cpcs"))?
        && absolute(library)? == absolute(&home.join("media"))?
        && let Some(name) = bases.file_name()
    {
        return Ok(format!("../../media/{}", name.to_string_lossy()));
    }
    Ok(absolute(bases)?.to_string_lossy().into_owned())
}

/// The processor model of the system's own template, where it is the
/// template given or a built-in one: for the check's warning of another
/// model.
pub fn template_model(template: Option<&Template>, system: &System) -> Option<String> {
    let model_of = |t: &Template| {
        t.file("cpc.toml").and_then(|c| {
            toml::from_str::<ferrite_se::config::Cpc>(&c.replace(crate::template::NAME, "X"))
                .ok()
                .map(|c| c.model)
        })
    };
    if let Some(template) = template
        && template.manifest.name == system.manifest.template
    {
        return model_of(template);
    }
    crate::catalogue::built_in_templates()
        .ok()?
        .iter()
        .find(|t| t.manifest.name == system.manifest.template)
        .and_then(model_of)
}

/// What [`write_cpc`] wrote.
struct Written {
    /// The IOCDS slots built.
    built: Vec<String>,
    /// The directory of the print and punch files under the storage root
    /// `output`, where they were moved there.
    output: Option<PathBuf>,
    /// The directory of the dumps under the storage root `dumps` that
    /// `cpc.toml` names, made at the first dump.
    dumps: Option<PathBuf>,
    /// What is said of its ports (FE0838W, FE0839I; N2).
    ports: Vec<Message>,
    /// The directories made under the storage roots, to take back.
    made: Vec<PathBuf>,
}

impl Written {
    /// What a new CPC's message adds of the places under the storage
    /// roots: its print and punch files', its image's shadow files'
    /// `volumes`, and its dumps'.
    fn outside(&self, volumes: Option<&Path>) -> String {
        let mut s = String::new();
        if let Some(v) = volumes {
            s.push_str(&format!("; the image's shadow files in {}", v.display()));
        }
        if let Some(o) = &self.output {
            s.push_str(&format!("; print and punch files in {}", o.display()));
        }
        if let Some(d) = &self.dumps {
            s.push_str(&format!("; dumps in {}, made at the first", d.display()));
        }
        s
    }
}

/// Writes the CPC directory `dir` by the one writer of a new CPC
/// directory (D234 N1): checked and built beside it, then renamed into
/// place, so that a refusal leaves no CPC behind. An IOCP warning refuses
/// as an error does. The directories under the storage roots `roots`
/// (the template's print and punch files' under `output`, the image's
/// shadow files' under `volumes`) are made first and taken back on a
/// refusal.
fn write_cpc(
    template: &Template,
    image: Option<(&System, &compose::ImageFiles)>,
    req: &NewRequest,
    dir: &Path,
    roots: &Roots,
) -> Result<Written, String> {
    let files = compose::cpc_files(template, image, &req.name)?;
    let directories = compose::directories(template, image.map(|(_, i)| i));
    let volumes = image.and_then(|(_, i)| i.volumes.clone());
    let what = || {
        format!(
            "the files of the template {}{}",
            template.manifest.name,
            image.map_or(String::new(), |(s, _)| format!(
                " and the system {}",
                s.manifest.system
            ))
        )
    };
    write_files(files, directories, volumes, &what, req, dir, roots)
}

/// [`write_cpc`] of the files `files` and the directories `directories`,
/// which a refusal calls `what`, with the shadow files' directory `volumes`
/// under its storage root.
fn write_files(
    mut files: Vec<(String, String)>,
    mut directories: Vec<String>,
    volumes: Option<PathBuf>,
    what: &dyn Fn() -> String,
    req: &NewRequest,
    dir: &Path,
    roots: &Roots,
) -> Result<Written, String> {
    let ports = crate::ports::apply(&mut files, req.ports, &req.name, &req.home, dir)?;
    let mut outside = Vec::new();
    let mut output = None;
    if let Some(o) = roots.output_of(&req.name) {
        let moved = compose::output_to(&mut files, &o)?;
        if !moved.is_empty() {
            storage::unused(&o, "print and punch files")?;
            directories.retain(|d| !moved.contains(d));
            outside.extend(moved.iter().map(|d| o.join(d)));
            output = Some(o);
        }
    }
    outside.extend(volumes);
    // The dumps' directory is named only: the SE makes it at the first
    // dump.
    let mut dumps = None;
    if let Some(d) = roots.dumps_of(&req.name) {
        storage::unused(&d, "dumps")?;
        if compose::dumps_to(&mut files, &d)? {
            dumps = Some(d);
        }
    }
    let made = storage::make(&outside)?;
    let created = ferrite_se::create::create(
        dir,
        &files,
        &directories,
        ferrite_se::create::Warnings::Refuse,
        &req.version,
        ferrite_se::iocds::now(),
    )
    .inspect_err(|_| storage::unmake(&made))
    .map_err(|e| match e {
        ferrite_se::create::Refused::Exists => there_already(dir),
        e => format!("{}: {} are not accepted: {e}", dir.display(), what()),
    })?;
    Ok(Written {
        built: created.built.into_iter().map(|(s, _)| s).collect(),
        output,
        dumps,
        ports,
        made,
    })
}

/// The refusal of a CPC directory that is there: before anything is
/// checked, and again from the writer if one came meanwhile.
fn there_already(dir: &Path) -> String {
    format!(
        "{}: there already; `ferrite cpc new` writes a new CPC directory, never into one that is \
         there",
        dir.display()
    )
}

/// Places the release file `f` from `from` as the base `base`: a copy, or
/// for the release's plain image a compressed copy by `ferrite dasd copy`,
/// written under a name of its own and renamed when its SHA-256 is taken,
/// then made read-only. The messages name it `named`. Returns the base's
/// SHA-256.
fn place(
    f: &ReleaseFile,
    from: &Origin,
    base: &Path,
    named: &Path,
    out: &mut dyn FnMut(Message),
) -> Result<String, String> {
    // The SHA-256 that a copy as it is has.
    let (from, same) = match from {
        Origin::Release(from) => (from, f.form.compressed().then_some(&f.sha256)),
        Origin::Shared(from, record) => (from, Some(&record.sha256)),
    };
    let dir = base.parent().expect("a base in a directory");
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = dir.join(format!(
        ".{}.part",
        base.file_name()
            .expect("a base's file name")
            .to_string_lossy()
    ));
    let _ = std::fs::remove_file(&part);
    let copied = if same.is_some() {
        copy_file(from, &part)
    } else {
        let req = ferrite_dasd::CopyRequest {
            from: from.clone(),
            to: part.clone(),
            shadow: None,
            format: Some(if f.form.fba() {
                ferrite_dasd::ImageFormat::Cfba
            } else {
                ferrite_dasd::ImageFormat::Cckd
            }),
            compress: None,
        };
        ferrite_dasd::copy(&req, &mut |_| {})
    };
    let result = copied.and_then(|()| {
        let (sha256, _) = hash(&part, f.size, out)?;
        if let Some(same) = same.filter(|same| **same != sha256) {
            return Err(format!(
                "{}: SHA-256 {sha256} after the copy, not {same}: the copy failed",
                part.display()
            ));
        }
        std::fs::rename(&part, base).map_err(|e| format!("{}: {e}", base.display()))?;
        let mut perm = std::fs::metadata(base)
            .map_err(|e| format!("{}: {e}", base.display()))?
            .permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(base, perm).map_err(|e| format!("{}: {e}", base.display()))?;
        Ok(sha256)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    let sha256 = result?;
    out(Message::info(
        number::RECIPE_PLACED,
        if same.is_some() {
            format!("{}: placed, SHA-256 {sha256}", named.display())
        } else {
            format!(
                "{}: placed from the plain image {} as a compressed one, SHA-256 {sha256}",
                named.display(),
                from.display()
            )
        },
    ));
    Ok(sha256)
}

/// Copies the file `from` to the new file `to` and writes it to the
/// host's disk.
fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    let mut r = std::fs::File::open(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let mut w = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|e| format!("{}: {e}", to.display()))?;
    std::io::copy(&mut r, &mut w).map_err(|e| format!("{}: {e}", to.display()))?;
    w.sync_all().map_err(|e| format!("{}: {e}", to.display()))
}
