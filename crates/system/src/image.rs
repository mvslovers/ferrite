//! The image of a CPC (D247 Q4, Q6): a system put on a CPC that has the
//! hardware for it, and taken off again. `ferrite image check`, `image
//! new` and `image remove`, which the Support Element's checkSystem,
//! addImage and removeImage share (H1, step 5).
//!
//! A CPC directory of D247 has `images/`, with a directory per image:
//! `images/<IMAGE>/` holds `image.toml` ([`ImageManifest`], the record of
//! the system put on it), the system's README, and `dasd/`, the shadow
//! files of its volumes. The volumes' entries of `emio.toml` name the
//! image (`image = "<IMAGE>"`); an entry without it is the CPC's. The
//! system's load profiles and scripts are at the CPC's level, where the
//! Support Element reads them, and `image.toml` lists them; they move
//! into the image's directory with the storage places (step 3).
//!
//! On S/370 a CPC has one image (H5): `image new` refuses a CPC that has
//! its image, and a CPC directory without `images/` (D234's, the
//! import's) is one image of the CPC's own name, which these commands
//! leave alone (Q9). Both refuse a CPC that is operating ([`operating`]).
//!
//! `image new` checks the system against the CPC's hardware first
//! ([`crate::check`]), then the system's files at the CPC's level, then
//! the release files or the bases ([`crate::place::place_bases`]), all
//! before the CPC directory is changed; it writes the image's directory
//! beside its place and renames it there, then the system's files, then
//! `emio.toml` by a new file and a rename, and takes back what it wrote
//! if a step fails. The first part, [`prepare_image`], only reads the CPC
//! directory; the second, [`Prepared::write`], is short. `emio.toml` as it
//! was is kept as `emio.toml.1`, by `image remove` too. `image remove`
//! takes the image's entries out of `emio.toml`, keeping the rest of the
//! file as written, then removes the image's shadow files and its
//! directory, `image.toml` last, so that a removal that was cut off is
//! finished by the next; never a base of the shared media library. What
//! it removes that neither Ferrite nor the system put there it names and
//! asks about first ([`Removal`]).

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrite_command::message::{Message, number};
use ferrite_media::lock::{self, Lock, LockError};
use ferrite_se::config::{
    Backend, CpcDirectory, Emio, IMAGES, ImageEntries, ImageEntry, Images, plain,
};
use ferrite_se::iocds;
use serde::{Deserialize, Serialize};

use crate::check;
use crate::compose::{self, ImageFiles};
use crate::place::{self, Placed};
use crate::stamp;
use crate::storage::{self, Roots};
use crate::system::System;

/// The record of an image in its directory, `images/<IMAGE>/image.toml`.
pub const MANIFEST: &str = "image.toml";

/// The system's README in the image's directory.
const README: &str = "README.md";

/// The directory of an image's shadow files in its own, without a storage
/// root `volumes`.
const DASD: &str = "dasd";

/// The directory of its own bases there (`--standalone`).
const BASES: &str = "bases";

/// `image.toml`: the system put on the CPC as the image, and what of it
/// is at the CPC's level.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageManifest {
    /// The image's name.
    pub image: String,
    /// The system's name, as `system.toml` has it.
    pub system: String,
    /// The system's name as its publisher writes it.
    pub title: String,
    /// The release's version.
    pub version: String,
    /// The release archive's SHA-256, as `system.toml` names it.
    pub archive_sha256: String,
    /// The hardware template the system was accepted on.
    pub template: String,
    /// The version of Ferrite that put the system on.
    pub ferrite: String,
    /// The system's files at the CPC's level, by their paths in the CPC
    /// directory: its load profiles and scripts, which `ferrite image
    /// remove` leaves.
    #[serde(default)]
    pub files: Vec<String>,
    /// The directory of the shadow files of its volumes under the storage
    /// root `volumes` ([`crate::storage`]), where it was set when the
    /// image was made; none for `dasd/` in the image's directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volumes: Option<PathBuf>,
}

impl ImageManifest {
    /// The record of the system `system` as the image `image`, put on by
    /// Ferrite `version`, its files at the CPC's level `files`.
    pub fn of(system: &System, image: &str, version: &str, files: Vec<String>) -> Self {
        let m = &system.manifest;
        Self {
            image: image.to_string(),
            system: m.system.clone(),
            title: m.title.clone(),
            version: m.version.clone(),
            archive_sha256: m.archive_sha256.clone(),
            template: m.template.clone(),
            ferrite: version.to_string(),
            files,
            volumes: None,
        }
    }

    /// The text of `image.toml`, with a comment that says what it is.
    pub fn to_text(&self) -> String {
        format!(
            "# The image {} of this CPC: the system {} that `ferrite image\n\
             # new` or `ferrite cpc new --from` put on it. `ferrite image remove {}`\n\
             # removes the image's entries of emio.toml and this directory, with the\n\
             # shadow files of its volumes in dasd/ (or in `volumes`) and the bases of\n\
             # its own in bases/ (`--standalone`); never a base of the shared media\n\
             # library, and not the system's files at the CPC's level (`files`).\n{}",
            self.image,
            self.system,
            self.image,
            toml::to_string(self).expect("a record of strings")
        )
    }

    /// The record of the image whose directory is `dir`; none where it has
    /// no `image.toml`.
    pub fn read(dir: &Path) -> Result<Option<Self>, String> {
        let p = dir.join(MANIFEST);
        match std::fs::read_to_string(&p) {
            Ok(text) => ferrite_se::config::from_toml(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }
}

/// Whether the CPC of `dir` is operating (Q4): refused when its CPC process
/// answers on the port of its `run/cpc.port`, or when a file its drives write
/// is locked by another process (D60): a shadow file, or the image of a drive
/// without shadow files that is not read-only. A base that is read-only is
/// not tried: other CPCs read it too. A lock is tried for a second, as for a
/// medium's use ([`lock::WAIT`]): a CPC process that ends holds its files for
/// some milliseconds after the power-off.
pub fn operating(dir: &CpcDirectory) -> Result<(), String> {
    let name = &dir.cpc.name;
    if let Ok(files) = ferrite_control::files::Files::of(&dir.path)
        && let Ok(text) = std::fs::read_to_string(&files.port)
        && let Ok(port) = text.trim().parse::<u16>()
        && TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_secs(1),
        )
        .is_ok()
    {
        return Err(format!(
            "CPC {name}: its CPC process answers on port {port} ({}): the CPC is operating; \
             power it off first, or remove that file if no CPC process of {} runs",
            files.port.display(),
            dir.path.display()
        ));
    }
    for (number, backend) in dir.emio.devices()? {
        let (path, shadow, readonly) = match &backend {
            Backend::Ckd {
                path,
                shadow,
                readonly,
                ..
            }
            | Backend::Fba {
                path,
                shadow,
                readonly,
                ..
            } => (path, shadow, *readonly),
            _ => continue,
        };
        let written: Vec<PathBuf> = match shadow {
            Some(template) => {
                let template = dir.resolve(template);
                (1..=8)
                    .map(|n| ferrite_media::name::shadow_name(&template, n))
                    .take_while(|p| p.exists())
                    .collect()
            }
            None if !readonly => vec![dir.resolve(path)],
            None => Vec::new(),
        };
        for p in written {
            let Ok(file) = File::open(&p) else { continue };
            if let Err(LockError::InUse) = lock::lock(&file, Lock::Exclusive) {
                return Err(format!(
                    "CPC {name}: {} of device {number:03X} is in use by another process: the CPC \
                     is operating; power it off first",
                    p.display()
                ));
            }
        }
    }
    Ok(())
}

/// `ferrite image check`: the system `system` checked against the
/// hardware of the CPC directory `dir` (Q3), each line said and then the
/// result. Returns the number of errors.
pub fn check(dir: &Path, system: &System, out: &mut dyn FnMut(Message)) -> Result<usize, String> {
    Ok(checked(system, &check::Hardware::of_dir(dir)?, out))
}

fn checked(system: &System, hw: &check::Hardware, out: &mut dyn FnMut(Message)) -> usize {
    let model = place::template_model(None, system);
    place::checked(system, hw, model.as_deref(), out)
}

/// What `ferrite image new` puts on a CPC.
#[derive(Clone, Debug)]
pub struct AddRequest {
    /// The image's name; the system's `image` where none is given (Q5).
    pub image: Option<String>,
    /// The directory the release's archive unpacked to; none when every
    /// base is placed already.
    pub release: Option<PathBuf>,
    /// `$FERRITE_HOME`, of the shared media library.
    pub home: PathBuf,
    /// Ferrite's own settings, [`storage::settings`].
    pub settings: Option<PathBuf>,
    /// The reset profile whose IOCDS slot the system is checked against;
    /// `default` where none is given, the Support Element's activation
    /// profile there.
    pub profile: Option<String>,
    /// The version of Ferrite, which `image.toml` names.
    pub version: String,
    /// Whether the image has its bases and its shadow files in its own
    /// directory, `images/<IMAGE>/`, whatever storage root is set, so that
    /// the CPC directory has all its volumes (`--standalone`).
    pub standalone: bool,
}

/// An image checked and its bases placed ([`prepare_image`]), to write
/// into its CPC directory.
#[derive(Debug)]
pub struct Prepared {
    dir: PathBuf,
    /// The CPC's name.
    cpc: String,
    system: ImageManifest,
    volumes: usize,
    bases: place::Bases,
    files: ImageFiles,
    /// The bases placed for the image alone, to be renamed into it; taken
    /// back where the image is not written.
    own: Option<place::Own>,
    /// Those of the system's files at the CPC's level that are not there.
    new: BTreeSet<String>,
}

/// `ferrite image new`: the system `system` put on the CPC of the
/// directory `dir` as its image; `fetch` is asked for the release where it
/// is needed and not there. Returns the image's name.
pub fn add_image(
    dir: &Path,
    system: &System,
    req: &AddRequest,
    fetch: place::Fetch,
    out: &mut dyn FnMut(Message),
) -> Result<String, String> {
    prepare_image(dir, system, req, fetch, out)?.write(out)
}

/// The system `system`'s files at the CPC's level that the CPC directory
/// `dir` does not have: each is new there, or there with the system's
/// text, as after `image remove` (which leaves them), whatever its line
/// ends are ([`iocds::plain`]). One with another text is an error.
pub fn new_files(dir: &Path, system: &System) -> Result<BTreeSet<String>, String> {
    let mut new = BTreeSet::new();
    for (p, t) in system.files.iter().filter(|(p, _)| p != "README.md") {
        let at = dir.join(p);
        match std::fs::read(&at) {
            Ok(old) if iocds::plain(&old) == iocds::plain(t.as_bytes()) => {}
            Ok(_) => {
                return Err(format!(
                    "{}: there already, and not the system {}'s file of that name; nothing is \
                     written. Move it away to put the system on",
                    at.display(),
                    system.manifest.system
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                new.insert(p.clone());
            }
            Err(e) => return Err(format!("{}: {e}", at.display())),
        }
    }
    Ok(new)
}

/// The first part of [`add_image`]: everything checked and the bases
/// placed, which hashes them and can take minutes. The CPC directory is
/// read and not changed; [`Prepared::write`] changes it.
pub fn prepare_image(
    dir: &Path,
    system: &System,
    req: &AddRequest,
    fetch: place::Fetch,
    out: &mut dyn FnMut(Message),
) -> Result<Prepared, String> {
    let cpc = CpcDirectory::open(dir)?;
    let name = cpc.cpc.name.clone();
    let m = &system.manifest;
    let image = crate::name::image(req.image.as_deref().unwrap_or(&m.image))?;
    match cpc.images()? {
        Images::Own(_) => {
            return Err(format!(
                "CPC {name} ({}): no images/ directory, a CPC made by hand or by the \
                 import: its one image has the CPC's name and its devices are the \
                 CPC's. A system goes onto a CPC of a template: `ferrite cpc new \
                 <name> --template <template>`",
                dir.display()
            ));
        }
        Images::Listed(names) if !names.is_empty() => {
            return Err(format!(
                "CPC {name} has the image {} already: a CPC of S/370 has one image; \
                 `ferrite image remove {}` first",
                names.join(", "),
                names[0]
            ));
        }
        Images::Listed(_) => {}
    }
    operating(&cpc)?;

    // The system against the CPC's hardware (Q3), before anything is
    // read or written.
    let hw = match &req.profile {
        Some(profile) => check::Hardware::of_profile(dir, profile)?,
        None => check::Hardware::of_dir(dir)?,
    };
    let errors = checked(system, &hw, out);
    if errors > 0 {
        return Err(place::not_fitting(
            system,
            &format!("the CPC {name}"),
            errors,
        ));
    }

    let new = new_files(dir, system)?;

    // The storage roots (Q6): the bases' and the shadow files' places, the
    // latter refused where another image of the name has files there.
    let roots = Roots::read(req.settings.as_deref(), &req.home)?;
    let volumes = roots.volumes_of(&name, &image).filter(|_| !req.standalone);
    if let Some(v) = &volumes {
        storage::unused(v, "shadow files")?;
    }
    let own = if req.standalone {
        let to = dir.join(compose::image_bases(&image));
        Some(place::Own::new(&dir.join(IMAGES), &image, to)?)
    } else {
        None
    };
    let bases = place::place_bases(
        system,
        req.release.as_deref(),
        &req.home,
        &roots,
        own.as_ref(),
        fetch,
        out,
    )?;
    let base_ref = if own.is_some() {
        compose::image_bases(&image)
    } else {
        place::base_ref(dir, &req.home, &bases.dir)?
    };
    let files = compose::image_files(system, &image, &base_ref, volumes.as_deref(), &req.version);

    Ok(Prepared {
        dir: dir.to_path_buf(),
        cpc: name,
        system: ImageManifest::of(system, &image, &req.version, Vec::new()),
        volumes: m.volumes.len(),
        bases,
        files,
        own,
        new,
    })
}

impl Prepared {
    /// The second part of [`add_image`]: writes the image into the CPC
    /// directory, with `emio.toml` as it is now, which is kept as
    /// `emio.toml.1`. Returns the image's name.
    pub fn write(self, out: &mut dyn FnMut(Message)) -> Result<String, String> {
        let Prepared {
            dir,
            cpc,
            system,
            volumes,
            bases,
            files,
            own,
            new,
        } = self;
        // The new emio.toml, read as the power-on reset reads it, before
        // the CPC directory is changed.
        let emio_path = dir.join(EMIO);
        let old = match std::fs::read_to_string(&emio_path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", emio_path.display())),
        };
        let emio = compose::with_entries(&old, &files.entries);
        ferrite_se::config::from_toml::<Emio>(&emio)
            .map_err(|e| format!("{}: with the image's entries: {e}", emio_path.display()))?
            .devices()?;

        write_image(&dir, &files, own.as_ref(), &new, &emio)?;
        let level: Vec<&str> = files.cpc.iter().map(|(p, _)| p.as_str()).collect();
        out(Message::info(
            number::IMAGE_ADDED,
            format!(
                "image {} on CPC {cpc} in {}: the system {} ({} {}), {volumes} volumes, their \
                 shadow files in {}/; {} bases in {}, {} placed now and {} there already{}",
                system.image,
                dir.display(),
                system.system,
                system.title,
                system.version,
                files.dasd,
                bases.placed + bases.found,
                bases.dir.display(),
                bases.placed,
                bases.found,
                if level.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; the system's files at the CPC's level: {}",
                        level.join(", ")
                    )
                }
            ),
        ));
        Ok(system.image)
    }
}

/// The host side of the CPC's devices, in the CPC directory.
const EMIO: &str = "emio.toml";

/// Keeps the CPC directory `dir`'s `emio.toml` as `emio.toml.1`, whose
/// place it takes, and writes `text` as `emio.toml`: both written beside
/// their places first, so that a full disk leaves the two as they were.
fn replace_emio(dir: &Path, text: &str) -> Result<(), String> {
    let path = dir.join(EMIO);
    let old = match std::fs::read_to_string(&path) {
        Ok(old) => Some((dir.join(format!("{EMIO}.1")), old)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let files: Vec<(&Path, &str)> = old
        .iter()
        .map(|(kept, old)| (kept.as_path(), old.as_str()))
        .chain([(path.as_path(), text)])
        .collect();
    let written = files
        .iter()
        .try_for_each(|(p, t)| {
            let _ = std::fs::remove_file(beside(p));
            write_new(&beside(p), t)
        })
        .and_then(|()| {
            files.iter().try_for_each(|(p, _)| {
                std::fs::rename(beside(p), p).map_err(|e| format!("{}: {e}", p.display()))
            })
        });
    if written.is_err() {
        for (p, _) in &files {
            let _ = std::fs::remove_file(beside(p));
        }
    }
    written
}

/// Writes the image `files` into the CPC directory `dir`: the directory
/// of its shadow files under the storage root `volumes`, where it is set;
/// the image's directory, built beside its place and renamed there; the
/// system's files at the CPC's level among `new`, each written beside its
/// place and given its name whole; then `emio.toml` as `emio`, by a new
/// file and a rename. A step that fails takes back what it and the steps
/// before it wrote.
fn write_image(
    dir: &Path,
    files: &ImageFiles,
    own: Option<&place::Own>,
    new: &BTreeSet<String>,
    emio: &str,
) -> Result<(), String> {
    let image_dir = Path::new(IMAGES).join(&files.image);
    let target = dir.join(&image_dir);
    let temp = dir
        .join(IMAGES)
        .join(format!(".{}.new-{}", files.image, std::process::id()));
    let mut made_dirs: Vec<PathBuf> = Vec::new();
    let mut made_files: Vec<PathBuf> = Vec::new();
    let mut made_outside: Vec<PathBuf> = Vec::new();
    let mut renamed = false;
    let result = (|| -> Result<(), String> {
        if let Some(v) = &files.volumes {
            made_outside = storage::make(std::slice::from_ref(v))?;
        }
        let _ = place::remove_tree(&temp);
        let mkdir =
            |p: &Path| std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()));
        mkdir(&temp)?;
        for (p, t) in &files.own {
            let rel = Path::new(p)
                .strip_prefix(&image_dir)
                .expect("an image's file in its directory");
            let at = temp.join(rel);
            if let Some(parent) = at.parent() {
                mkdir(parent)?;
            }
            write_new(&at, t)?;
        }
        for d in &files.dirs {
            let rel = Path::new(d)
                .strip_prefix(&image_dir)
                .expect("an image's directory in its directory");
            mkdir(&temp.join(rel))?;
        }
        if let Some(own) = own {
            own.rename(&temp.join(BASES))?;
        }
        std::fs::rename(&temp, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        renamed = true;
        for (p, t) in files.cpc.iter().filter(|(p, _)| new.contains(p)) {
            let at = dir.join(p);
            if let Some(parent) = at.parent() {
                // The directories made, outermost first, to take back.
                let mut missing = Vec::new();
                let mut d = parent;
                while !d.exists() {
                    missing.push(d.to_path_buf());
                    match d.parent() {
                        Some(up) => d = up,
                        None => break,
                    }
                }
                // Before they are made, which can fail in the middle.
                made_dirs.extend(missing.into_iter().rev());
                mkdir(parent)?;
            }
            place_new(&at, t)?;
            made_files.push(at);
        }
        replace_emio(dir, emio)
    })();
    if result.is_err() {
        for f in made_files.iter().rev() {
            let _ = std::fs::remove_file(f);
        }
        for d in made_dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
        if renamed {
            let _ = place::remove_tree(&target);
        }
        let _ = place::remove_tree(&temp);
        storage::unmake(&made_outside);
    }
    result
}

/// The name beside `path` that a file is written under before it takes
/// `path`'s.
fn beside(path: &Path) -> PathBuf {
    let name = path.file_name().expect("a file's name").to_string_lossy();
    path.with_file_name(format!(".{name}.new-{}", std::process::id()))
}

/// Writes `text` to the new file `path`, through to the disk. One that
/// fails leaves the file, for the caller to take back.
fn write_new(path: &Path, text: &str) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(test)]
    cut::here(&path.to_string_lossy())?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes `text` as the file `path`, which is not there: beside it first,
/// so that under its name it is whole or not there; and never over one
/// that has come meanwhile.
fn place_new(path: &Path, text: &str) -> Result<(), String> {
    let new = beside(path);
    let _ = std::fs::remove_file(&new);
    let placed = write_new(&new, text).and_then(|()| {
        // A link makes the name only where it is not there.
        match std::fs::hard_link(&new, path) {
            Ok(()) => Ok(()),
            // A file system without links, as FAT.
            Err(e)
                if e.kind() != std::io::ErrorKind::AlreadyExists
                    && std::fs::symlink_metadata(path).is_err() =>
            {
                std::fs::rename(&new, path).map_err(|e| format!("{}: {e}", path.display()))
            }
            Err(_) => Err(format!("{}: made meanwhile", path.display())),
        }
    });
    let _ = std::fs::remove_file(&new);
    placed
}

/// A place at which a test has a step fail, as a full disk or the end of
/// the process does.
#[cfg(test)]
pub(crate) mod cut {
    use std::cell::RefCell;

    thread_local! {
        static AT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// The step whose name has `at` in it fails, once.
    pub(crate) fn at(at: &str) {
        AT.set(Some(at.into()));
    }

    pub(super) fn here(step: &str) -> Result<(), String> {
        if AT.with_borrow(|at| at.as_ref().is_some_and(|at| step.contains(at.as_str()))) {
            AT.set(None);
            return Err(format!("{step}: cut off"));
        }
        Ok(())
    }
}

/// `ferrite image remove`: the image `image` taken off the CPC of the
/// directory `dir`. Where it would remove shadow files, the changes made
/// to the image's volumes, or files that neither Ferrite nor the system
/// put there, `confirm` is asked once with all of them first, and nothing
/// is removed unless it says yes. A removal cut off anywhere is finished
/// by the next: the image's entries go first, then its shadow files, its
/// `image.toml` as the last file.
pub fn remove_image(
    dir: &Path,
    image: &str,
    confirm: &mut dyn FnMut(&Removal) -> bool,
    out: &mut dyn FnMut(Message),
) -> Result<(), String> {
    let cpc = CpcDirectory::open(dir)?;
    let name = cpc.cpc.name.clone();
    let image = crate::name::image(image)?;
    available(&cpc, &image)?;
    match cpc.images()? {
        Images::Own(own) => {
            return Err(format!(
                "CPC {name} ({}): no images/ directory, a CPC made by hand or by the \
                 import: its one image, {own}, is the CPC's, and so are its devices; \
                 nothing is removed",
                dir.display()
            ));
        }
        Images::Listed(names) if !names.contains(&image) => {
            return Err(format!(
                "CPC {name} has no image {image}; {}",
                if names.is_empty() {
                    "it has none".to_string()
                } else {
                    format!("its image: {}", names.join(", "))
                }
            ));
        }
        Images::Listed(_) => {}
    }
    operating(&cpc)?;
    let image_dir = cpc.image_dir(&image);
    let manifest = ImageManifest::read(&image_dir)?;
    let Held {
        own,
        volumes,
        removal,
    } = held(&cpc, &image, manifest.as_ref())?;
    if !removal.is_empty() && !confirm(&removal) {
        return Err(format!(
            "image {image}: {}; nothing is removed. Confirm, or give --yes, to remove them with \
             the image",
            removal.text()
        ));
    }

    // Its entries of emio.toml, the rest of the file kept as written.
    let numbers: BTreeSet<String> = cpc.emio.devices_of(&image).into_iter().collect();
    let mut rewritten = false;
    if !numbers.is_empty() {
        let emio_path = dir.join(EMIO);
        let text = std::fs::read_to_string(&emio_path)
            .map_err(|e| format!("{}: {e}", emio_path.display()))?;
        let mut want = cpc.emio.clone();
        for n in &numbers {
            want.device.remove(n);
            want.image.remove(n);
        }
        let edited = without_entries(&text, &numbers);
        let text = if toml::from_str::<Emio>(&edited).ok().as_ref() == Some(&want) {
            edited
        } else {
            // A file whose entries are not tables of their own, as an
            // inline table: written again from what it says.
            rewritten = true;
            format!(
                "# emio.toml, written again by `ferrite image remove {image}`: the \
                 comments\n# of the file it was are not kept.\n{}",
                toml::to_string(&want).map_err(|e| e.to_string())?
            )
        };
        replace_emio(dir, &text)?;
    }
    let again = |e: String| {
        format!(
            "{e}; the image's entries of emio.toml are removed, and not all of its files: remove \
             the image again"
        )
    };
    #[cfg(test)]
    cut::here("the entries removed").map_err(again)?;
    // The shadow files under the storage root before the image's
    // directory, whose image.toml names theirs.
    if let Some(v) = &volumes {
        // The directory image new made under the storage root, and the
        // CPC's above it where no other image has one.
        match std::fs::remove_dir_all(v) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(again(format!("{}: {e}", v.display())));
            }
            _ => {}
        }
        if let Some(cpc_dir) = v.parent() {
            let _ = std::fs::remove_dir(cpc_dir);
        }
        #[cfg(test)]
        cut::here("the shadow files removed").map_err(again)?;
    }
    let removed = remove_image_dir(&image_dir, own).map_err(again)?;
    let shadows = counted(removal.shadows.len(), "shadow file");
    let others = |with: &str| match removal.others.len() {
        0 => String::new(),
        n => format!(" {with} {}", counted(n, "other file")),
    };
    let shadows_at = match &volumes {
        Some(v) => format!(
            "{IMAGES}/{image}/{}, and {shadows} in {}",
            others("with"),
            v.display()
        ),
        None => format!("{IMAGES}/{image}/ with {shadows}{}", others("and")),
    };
    let left = manifest.map(|m| m.files).unwrap_or_default();
    out(Message::info(
        number::IMAGE_REMOVED,
        format!(
            "image {image} removed from CPC {name} in {}: {} entr{} of emio.toml{}{}, and \
             {shadows_at}{}; {}{}{}",
            dir.display(),
            numbers.len(),
            if numbers.len() == 1 { "y" } else { "ies" },
            if numbers.is_empty() {
                String::new()
            } else {
                format!(
                    " (devices {})",
                    numbers.iter().cloned().collect::<Vec<_>>().join(", ")
                )
            },
            if rewritten {
                ", the file written again without its comments"
            } else {
                ""
            },
            match &removed {
                Removed::Dir | Removed::Link { kept: false, .. } => String::new(),
                Removed::Link { target, kept: true } => format!(
                    ", a link: the image's files in {} are removed, the directory kept with \
                     what else is in it",
                    target.display()
                ),
                Removed::LinkOnly { target } => format!(
                    ", a link to {}, which holds no image.toml of the image {image}: only the \
                     link is removed, and nothing it leads to is touched",
                    target.display()
                ),
            },
            match removal.bases.len() {
                0 => "the bases in the shared media library are kept".to_string(),
                n => format!(
                    "{} of its own, {} MiB, removed with it",
                    counted(n, "base"),
                    removal.bases_size.div_ceil(1 << 20)
                ),
            },
            removal
                .links
                .iter()
                .map(|(link, target)| format!(
                    "; {} was a link, and what it leads to, {}, is kept",
                    link.display(),
                    target.display()
                ))
                .collect::<String>(),
            if left.is_empty() {
                String::new()
            } else {
                format!(
                    "; the system's files at the CPC's level are left: {}",
                    left.join(", ")
                )
            }
        ),
    ));
    Ok(())
}

/// What [`remove_image`] removes that neither Ferrite nor the image's
/// system put there, and so asks about first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    /// The image's directory, `images/<IMAGE>/` of the CPC directory.
    pub dir: PathBuf,
    /// The directory of its shadow files: `dasd/` there, or the image's
    /// directory under the storage root `volumes`.
    pub shadow_dir: PathBuf,
    /// The files there, which hold the changes made to its volumes.
    pub shadows: Vec<PathBuf>,
    /// The other files in the image's directory that go with it: all but
    /// its `image.toml`, the system's README and the bases. Where that
    /// directory is a link, those in its `dasd/` and `bases/` alone, as all
    /// else is kept.
    pub others: Vec<PathBuf>,
    /// The bases of its own, those placed in its `bases/` (`--standalone`).
    pub bases: Vec<PathBuf>,
    /// Their size in bytes.
    pub bases_size: u64,
    /// Where the directory of the shadow files or that of the bases is a
    /// link, as to a larger disk, it and what it leads to: the link goes
    /// alone, and the files there are among none of these.
    pub links: Vec<(PathBuf, PathBuf)>,
}

impl Removal {
    /// Whether there is nothing to ask about.
    pub fn is_empty(&self) -> bool {
        self.only_bases() && self.bases.is_empty()
    }

    /// Whether nothing goes but bases, if any, which the system's release
    /// has: putting the system on again makes the image as it was.
    pub fn only_bases(&self) -> bool {
        self.shadows.is_empty() && self.others.is_empty()
    }

    /// The files in a sentence: their number, their place and what they
    /// are.
    pub fn text(&self) -> String {
        let mut said = Vec::new();
        if !self.shadows.is_empty() {
            said.push(format!(
                "{} in {} hold the changes made to its volumes",
                counted(self.shadows.len(), "shadow file"),
                self.shadow_dir.display()
            ));
        }
        if !self.bases.is_empty() {
            said.push(format!(
                "{} of its own in {}, {} MiB, would go with it",
                counted(self.bases.len(), "base"),
                self.dir.join(BASES).display(),
                self.bases_size.div_ceil(1 << 20)
            ));
        }
        if !self.others.is_empty() {
            said.push(format!(
                "{} in {} would go with it",
                counted(self.others.len(), "other file"),
                self.dir.display()
            ));
        }
        said.join(", and ")
    }

    /// The shadow files by their paths in their directory.
    pub fn shadow_names(&self) -> Vec<&Path> {
        names_in(&self.shadow_dir, &self.shadows)
    }

    /// The other files by their paths in the image's directory.
    pub fn other_names(&self) -> Vec<&Path> {
        names_in(&self.dir, &self.others)
    }
}

fn names_in<'a>(dir: &Path, files: &'a [PathBuf]) -> Vec<&'a Path> {
    files
        .iter()
        .map(|p| p.strip_prefix(dir).unwrap_or(p))
        .collect()
}

/// `n` of `what`, with its plural.
fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What an image's `image.toml` and its directory say of its files.
struct Held {
    /// Whether `image.toml` is the image's own.
    own: bool,
    /// Its directory under the storage root `volumes`, where it has one.
    volumes: Option<PathBuf>,
    /// Its files to ask about; none for a link that holds no `image.toml`
    /// of the image.
    removal: Removal,
}

fn held(cpc: &CpcDirectory, image: &str, manifest: Option<&ImageManifest>) -> Result<Held, String> {
    let image_dir = cpc.image_dir(image);
    // A link in images/ leads to the image's files only where it holds the
    // image's own image.toml; else only the link goes, and nothing it
    // leads to is asked about or touched.
    let linked = std::fs::symlink_metadata(&image_dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let own = manifest.is_some_and(|m| m.image == image);
    // The directory under the storage root `volumes` that image new made,
    // as the image's own image.toml names it: taken only where it is
    // `<volumes>/<cpc>/<image>`, so that an image.toml edited by hand
    // does not have another directory removed.
    let volumes = manifest
        .filter(|_| own)
        .and_then(|m| m.volumes.clone())
        .filter(|v| volumes_dir_of(v, &cpc.cpc.name, image));
    let dasd = image_dir.join(DASD);
    let mut removal = Removal {
        shadow_dir: volumes.clone().unwrap_or_else(|| dasd.clone()),
        dir: image_dir,
        ..Removal::default()
    };
    if !linked || own {
        let bases = removal.dir.join(BASES);
        for at in [&removal.shadow_dir, &bases] {
            if std::fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink()) {
                let target = std::fs::canonicalize(at)
                    .or_else(|_| std::fs::read_link(at))
                    .map_err(|e| format!("{}: {e}", at.display()))?;
                removal.links.push((at.clone(), plain(&target)));
            }
        }
        let links: Vec<PathBuf> = removal.links.iter().map(|(at, _)| at.clone()).collect();
        // The files under `dir`, which may be one of the links.
        let under = |dir: &Path| {
            if links.iter().any(|l| l == dir) {
                Ok(Vec::new())
            } else {
                files_under(dir)
            }
        };
        removal.shadows = under(&removal.shadow_dir)?;
        removal.others = if linked {
            let mut files = under(&bases)?;
            files.append(&mut under(&dasd)?);
            files
        } else {
            under(&removal.dir)?
        };
        let mut ours = [MANIFEST, README].map(|f| removal.dir.join(f)).to_vec();
        ours.extend([place::PLACED, stamp::STAMPS].map(|f| bases.join(f)));
        // Without a record that can be read they are files like others.
        let placed = if links.contains(&bases) {
            Placed::default()
        } else {
            Placed::read(&bases).unwrap_or_default()
        };
        for base in placed.bases {
            let base = bases.join(base.path);
            if let Ok(m) = std::fs::symlink_metadata(&base) {
                removal.bases_size += m.len();
                removal.bases.push(base);
            }
        }
        let (within, placed) = (&removal.shadow_dir, &removal.bases);
        removal.others.retain(|p| {
            !(p.starts_with(within)
                || links.contains(p)
                || own && (ours.contains(p) || placed.contains(p)))
        });
    }
    Ok(Held {
        own,
        volumes,
        removal,
    })
}

/// What [`remove_image`] asks about before it takes the CPC's image
/// `image` off.
pub fn removal(cpc: &CpcDirectory, image: &str) -> Result<Removal, String> {
    let manifest = ImageManifest::read(&cpc.image_dir(image))?;
    Ok(held(cpc, image, manifest.as_ref())?.removal)
}

/// Refuses the image `image` whose directory cannot be read now, as a link
/// to storage that is not there, and says how to go on (D247 step 5): its
/// shadow files, the changes made to its volumes, cannot be asked about.
/// `ferrite image remove` and the Support Element's removeImage give the
/// same text.
pub fn available(cpc: &CpcDirectory, image: &str) -> Result<(), String> {
    let entries = match cpc.image_entries() {
        Ok(ImageEntries::Listed(entries)) => entries,
        Ok(ImageEntries::Own(_)) => return Ok(()),
        Err(e) => {
            return Err(format!(
                "the images of CPC {} are unavailable: {e}; nothing is removed. Bring their \
                 storage back",
                cpc.cpc.name
            ));
        }
    };
    let why = entries.iter().find_map(|entry| match entry {
        ImageEntry::Unavailable { name, why } if name == image => Some(why),
        _ => None,
    });
    let Some(why) = why else {
        return Ok(());
    };
    let at = cpc.image_dir(image);
    let linked = std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
    Err(format!(
        "image {image} of CPC {} is unavailable: {}: {why}; nothing is removed. Bring its storage \
         back, or remove the {} {IMAGES}/{image} and the image's entries in emio.toml (those \
         with image = \"{image}\") by hand",
        cpc.cpc.name,
        at.display(),
        if linked { "link" } else { "directory" },
    ))
}

/// What [`remove_image_dir`] removed.
enum Removed {
    /// The image's directory, whole.
    Dir,
    /// A link and the image's files where it leads, `target`, which is
    /// kept where something else is left in it.
    Link { target: PathBuf, kept: bool },
    /// A link alone, as `target` holds no `image.toml` of the image.
    LinkOnly { target: PathBuf },
}

/// Removes the image's directory `dir`. A directory that is a link to
/// other storage loses, where it leads to the image's own files (`own`:
/// its `image.toml` names the image), what Ferrite put there,
/// `image.toml`, the README, `dasd/` with the shadow files and `bases/`
/// with the bases of its own, then the directory it leads to where
/// nothing else is left in it, and the link: whatever else is there is
/// the user's. A link that does not lead to the image's own files loses
/// the link alone. `image.toml` goes as the last file, and the link
/// before the directory it leads to, so that a removal cut off anywhere
/// can be given again.
fn remove_image_dir(dir: &Path, own: bool) -> Result<Removed, String> {
    let at = |e: std::io::Error, p: &Path| format!("{}: {e}", p.display());
    let linked = std::fs::symlink_metadata(dir)
        .map_err(|e| at(e, dir))?
        .file_type()
        .is_symlink();
    if !linked {
        for entry in std::fs::read_dir(dir).map_err(|e| at(e, dir))? {
            let entry = entry.map_err(|e| at(e, dir))?;
            if entry.file_name() == MANIFEST {
                continue;
            }
            let p = entry.path();
            let kind = entry.file_type().map_err(|e| at(e, &p))?;
            if kind.is_dir() {
                place::remove_tree(&p)
            } else {
                // A link to a directory is a directory on Windows.
                std::fs::remove_file(&p).or_else(|e| std::fs::remove_dir(&p).map_err(|_| e))
            }
            .map_err(|e| at(e, &p))?;
        }
        #[cfg(test)]
        cut::here("the image's files removed")?;
        return std::fs::remove_dir_all(dir)
            .map(|()| Removed::Dir)
            .map_err(|e| at(e, dir));
    }
    // A link to a directory is a file on Unix, a directory on Windows.
    let unlink = || {
        std::fs::remove_file(dir)
            .or_else(|_| std::fs::remove_dir(dir))
            .map_err(|e| at(e, dir))
    };
    if !own {
        // A junction's target comes back verbatim on Windows.
        let target = plain(&std::fs::read_link(dir).map_err(|e| at(e, dir))?);
        unlink()?;
        return Ok(Removed::LinkOnly { target });
    }
    let target = plain(&std::fs::canonicalize(dir).map_err(|e| at(e, dir))?);
    let gone = |r: std::io::Result<()>, p: &Path| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(at(e, p)),
        _ => Ok(()),
    };
    let dasd = target.join(DASD);
    gone(std::fs::remove_dir_all(&dasd), &dasd)?;
    let bases = target.join(BASES);
    gone(place::remove_tree(&bases), &bases)?;
    #[cfg(test)]
    cut::here("the image's files removed")?;
    for file in [README, MANIFEST] {
        let p = target.join(file);
        gone(std::fs::remove_file(&p), &p)?;
    }
    #[cfg(test)]
    cut::here("the record removed")?;
    let kept = std::fs::read_dir(&target)
        .map_err(|e| at(e, &target))?
        .next()
        .is_some();
    unlink()?;
    if !kept {
        std::fs::remove_dir(&target).map_err(|e| at(e, &target))?;
    }
    Ok(Removed::Link { target, kept })
}

/// Whether `v`, the directory of an image's shadow files that its
/// `image.toml` names, is one that `image new` makes under the storage
/// root `volumes`: an absolute `<volumes>/<cpc>/<image>`.
fn volumes_dir_of(v: &Path, cpc: &str, image: &str) -> bool {
    v.is_absolute()
        && v.file_name().is_some_and(|n| n == image)
        && v.parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == cpc)
}

/// Whether `name` is of a file that a host's file manager writes on its
/// own wherever it shows or copies a directory: macOS its `.DS_Store`, and
/// on a FAT or exFAT stick a `._x` beside each `x`; Windows `Thumbs.db`
/// and `desktop.ini`.
fn of_the_host(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("._")
        || [".DS_Store", "Thumbs.db", "desktop.ini"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
}

/// The files under the directory `dir`, in their order; none where it
/// is not there. Those that the host's file manager writes on its own are
/// nobody's work, and left out ([`of_the_host`]).
fn files_under(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", d.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", d.display()))?;
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
            if kind.is_dir() {
                todo.push(entry.path());
            } else if !of_the_host(&entry.file_name()) {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The device number of a table header of `emio.toml`, `[device."150"]`
/// or a table under it; none for another header.
fn device_key(line: &str) -> Option<String> {
    let t = line.trim_start();
    if !t.starts_with('[') || t.starts_with("[[") {
        return None;
    }
    let inside = &t[1..t.find(']')?];
    let mut parts = inside.split('.');
    let unquote = |s: &str| s.trim().trim_matches('"').trim_matches('\'').to_string();
    if unquote(parts.next()?) != "device" {
        return None;
    }
    Some(unquote(parts.next()?))
}

/// The text of `emio.toml` `text` without the entries of the devices
/// `numbers`: each from its header to the next, with the comment lines
/// right above it, but the comment lines right above the next header,
/// which are the next entry's; a blank line that the cut leaves doubled
/// once.
pub fn without_entries(text: &str, numbers: &BTreeSet<String>) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |l: &str| l.trim_start().starts_with('[');
    let comment = |l: &str| l.trim_start().starts_with('#');
    let blank = |l: &str| l.trim().is_empty();
    let mut keep = vec![true; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if !device_key(lines[i]).is_some_and(|k| numbers.contains(&k)) {
            i += 1;
            continue;
        }
        let mut from = i;
        while from > 0 && keep[from - 1] && comment(lines[from - 1]) {
            from -= 1;
        }
        let mut end = i + 1;
        while end < lines.len() && !header(lines[end]) {
            end += 1;
        }
        let mut to = end;
        if end < lines.len() {
            while to > i + 1 && (comment(lines[to - 1]) || blank(lines[to - 1])) {
                to -= 1;
            }
        }
        for k in keep.iter_mut().take(to).skip(from) {
            *k = false;
        }
        i = end;
    }
    let mut out = String::new();
    let mut cut = false;
    let mut last_blank = true;
    for (line, kept) in lines.iter().zip(&keep) {
        if !kept {
            cut = true;
            continue;
        }
        if cut && last_blank && blank(line) {
            continue;
        }
        cut = false;
        last_blank = blank(line);
        out.push_str(line);
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if !out.is_empty() {
        out.push('\n');
    }
    out
}
