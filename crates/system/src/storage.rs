//! The storage places (D247 Q6, step 3): where the parts of the CPCs
//! that grow large are written, by roots set in `ferrite.toml`, in
//! `ferrite`'s configuration directory ([`settings`]):
//!
//! ```toml
//! [storage]
//! bases = "/srv/ferrite/bases"
//! volumes = "/data/ferrite/volumes"
//! output = "/data/ferrite/output"
//! ```
//!
//! Each root is an absolute path, and each one not set is today's place
//! ([`Roots`]). A root that is set puts that part of a new CPC or a new
//! image under it, and the CPC's files name it by its absolute path: the
//! bases at `<bases>/<system>-<version>/`, an image's shadow files at
//! `<volumes>/<cpc>/<image>/`, the CPC's print and punch files at
//! `<output>/<cpc>/`. Such a CPC directory is then no longer everything
//! about its CPC in one folder to copy or share (D247); the defaults keep
//! it so. The roots are read when a CPC or an image is made: a root
//! changed later moves nothing that is there.

use std::path::{Path, PathBuf};

use ferrite_se_api::places;
use serde::Deserialize;

/// The file of Ferrite's own settings in its configuration directory.
pub const SETTINGS: &str = "ferrite.toml";

/// Ferrite's own settings, [`SETTINGS`] in `ferrite`'s configuration
/// directory ([`places::config`], D251 M3); none where that has no name.
pub fn settings() -> Option<PathBuf> {
    places::config(places::env, places::FERRITE).map(|dir| dir.join(SETTINGS))
}

/// `ferrite.toml`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    storage: Roots,
}

/// The roots of `ferrite.toml`'s `[storage]`, each an absolute path; none
/// where it is not set, which keeps today's place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roots {
    /// The bases that `ferrite cpc new --from` and `ferrite image new`
    /// place, at `<bases>/<system>-<version>/`; `$FERRITE_HOME/media` by
    /// default, the shared media library.
    pub bases: Option<PathBuf>,
    /// The shadow files of an image's volumes, at
    /// `<volumes>/<cpc>/<image>/`; `images/<image>/dasd/` in the CPC
    /// directory by default.
    pub volumes: Option<PathBuf>,
    /// The print and punch files of a CPC's devices, at `<output>/<cpc>/`
    /// with their paths of the template; in the CPC directory by default.
    pub output: Option<PathBuf>,
    /// The tapes of an image, at `<tapes>/<cpc>/<image>/`: read, but no
    /// system or template has tape files yet.
    pub tapes: Option<PathBuf>,
    /// The SE's dumps of a CPC, at `<dumps>/<cpc>/`; `dumps/` in the CPC
    /// directory by default.
    pub dumps: Option<PathBuf>,
    /// The releases that Ferrite downloads (D247 Q8, step 4);
    /// `$FERRITE_HOME/downloads` by default.
    pub downloads: Option<PathBuf>,
}

impl Roots {
    /// The roots of the settings `file` ([`settings`]) for the home
    /// `home`: none set where it is not there. Refused: a file that does
    /// not read, a key it does not know, a root that is not an absolute
    /// path.
    pub fn read(file: Option<&Path>, home: &Path) -> Result<Roots, String> {
        let Some(p) = file else {
            return Ok(Roots::default());
        };
        let text = match std::fs::read_to_string(p) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Roots::default()),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        let roots = ferrite_se::config::from_toml::<Settings>(&text)
            .map_err(|e| format!("{}: {e}", p.display()))?
            .storage;
        for (key, root) in [
            ("bases", &roots.bases),
            ("volumes", &roots.volumes),
            ("output", &roots.output),
            ("tapes", &roots.tapes),
            ("dumps", &roots.dumps),
            ("downloads", &roots.downloads),
        ] {
            if let Some(root) = root
                && !root.is_absolute()
            {
                return Err(format!(
                    "{}: [storage] {key} = \"{}\": not an absolute path; a storage root is one, \
                     and one not set keeps its part in its place under {}",
                    p.display(),
                    root.display(),
                    home.display()
                ));
            }
        }
        Ok(roots)
    }

    /// The directory of the bases of the home `home`: the root `bases`,
    /// or the shared media library, `$FERRITE_HOME/media`.
    pub fn bases(&self, home: &Path) -> PathBuf {
        self.bases.clone().unwrap_or_else(|| home.join("media"))
    }

    /// The directory of the shadow files of the image `image` of the CPC
    /// `cpc` under the root `volumes`; none where it is not set.
    pub fn volumes_of(&self, cpc: &str, image: &str) -> Option<PathBuf> {
        self.volumes.as_ref().map(|r| r.join(cpc).join(image))
    }

    /// The directory of the print and punch files of the CPC `cpc` under
    /// the root `output`; none where it is not set.
    pub fn output_of(&self, cpc: &str) -> Option<PathBuf> {
        self.output.as_ref().map(|r| r.join(cpc))
    }

    /// The directory of the SE's dumps of the CPC `cpc` under the root
    /// `dumps`; none where it is not set.
    pub fn dumps_of(&self, cpc: &str) -> Option<PathBuf> {
        self.dumps.as_ref().map(|r| r.join(cpc))
    }

    /// The directory of the downloads of the home `home`: the root
    /// `downloads`, or `$FERRITE_HOME/downloads`.
    pub fn downloads(&self, home: &Path) -> PathBuf {
        self.downloads
            .clone()
            .unwrap_or_else(|| home.join("downloads"))
    }
}

/// Refuses the directory `dir` of a root's part of a new CPC or image
/// where it is there and not empty: the files of another CPC or image of
/// the same name.
pub fn unused(dir: &Path, what: &str) -> Result<(), String> {
    match std::fs::read_dir(dir).map(|mut entries| entries.next().is_some()) {
        Ok(true) => Err(format!(
            "{}: there already, and not empty: the {what} of another CPC or image of this name; \
             nothing is written. Move it away, or give the CPC or the image another name",
            dir.display()
        )),
        Ok(false) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// Makes the directories `dirs` outside a CPC directory, under the
/// storage roots, before the CPC's files are written. Returns those made,
/// outermost first, for [`unmake`] to take back where the CPC's files are
/// not written.
pub fn make(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut made = Vec::new();
    for dir in dirs {
        let mut missing = Vec::new();
        let mut d = dir.as_path();
        while std::fs::symlink_metadata(d).is_err() {
            missing.push(d.to_path_buf());
            match d.parent() {
                Some(up) => d = up,
                None => break,
            }
        }
        if let Err(e) = std::fs::create_dir_all(dir) {
            unmake(&made);
            return Err(format!("{}: {e}", dir.display()));
        }
        made.extend(missing.into_iter().rev());
    }
    Ok(made)
}

/// Takes back the directories [`make`] made, innermost first, each only
/// where it is empty.
pub fn unmake(made: &[PathBuf]) {
    for d in made.iter().rev() {
        let _ = std::fs::remove_dir(d);
    }
}
