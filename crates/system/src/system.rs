//! A system (D247 Q2): a release's volumes by name, size and SHA-256,
//! what the system needs of the CPC's hardware, and its own files.
//!
//! `system.toml` is D234's `recipe.toml` without its `directories`, and
//! with:
//!
//! - `template`: the hardware template the system was accepted on, which
//!   `ferrite cpc new --from` takes unless `--template` names another
//!   (informational for the check, which checks the CPC's hardware, L1);
//! - `image`: the image's name offered by default (Q5);
//! - `volume`: each volume's device, its device type and its release
//!   file (`device = "150", type = "3350", file = "DASD/mvsres.3350"`);
//! - `device`: the other devices of the system's generation, by device
//!   number (and `count`), type and, where the system depends on it, the
//!   control unit's model (`cu = "41D"`);
//! - `[requires]`: the architecture, the CPUs (`min`, `max`), the storage
//!   (`min`, MiB), the facilities the system needs, the models it
//!   depends on;
//! - `[wants]`: the facilities the release's configuration has beyond
//!   that.
//!
//! A type is the IOCP's UNIT, with its MODEL after `-` where the system
//! depends on the model (`3278-2`).
//!
//! The system's own files are its README, its load profiles
//! (`profiles/load/<name>.toml`) and its scripts, which the CPC reads;
//! never a file of the hardware (`cpc.toml`, `emio.toml`, `iocds/`,
//! `profiles/reset/`), so that a system cannot set a facility, the CPU
//! ID or `[diag8] shell` (Q7).

use std::collections::BTreeSet;
use std::fmt;

use ferrite_media::sha256 as sha;
use serde::{Deserialize, Serialize};

use crate::catalogue::Source;
use crate::files::{relative, shown};

/// A system's manifest in the repository and in `$FERRITE_HOME`.
pub const MANIFEST: &str = "system.toml";

/// A system's manifest in a release directory that carries its own
/// (Q7 4): `ferrite-system.toml`, and the system's own files in
/// [`RELEASE_FILES`] beside it.
pub const RELEASE_MANIFEST: &str = "ferrite-system.toml";

/// The directory of a release's system's own files, beside
/// [`RELEASE_MANIFEST`].
pub const RELEASE_FILES: &str = "ferrite-system";

/// The paths of a CPC directory that are the hardware's, never a
/// system's: a file there, or a directory's files.
const HARDWARE: [&str; 6] = [
    "cpc.toml",
    "emio.toml",
    "template.toml",
    "system.toml",
    "iocds/",
    "profiles/reset/",
];

/// A device number of `system.toml`, `"150"`: 1 to 3 hexadecimal digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct DeviceNumber(pub u16);

impl TryFrom<String> for DeviceNumber {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let ok = (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit());
        if !ok {
            return Err(format!("device {s:?} is not 1 to 3 hexadecimal digits"));
        }
        Ok(DeviceNumber(
            u16::from_str_radix(&s, 16).expect("hexadecimal"),
        ))
    }
}

impl fmt::Display for DeviceNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03X}", self.0)
    }
}

/// `system.toml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemManifest {
    /// The system's name, which `--from` takes.
    pub system: String,
    /// The system's name as its publisher writes it.
    pub title: String,
    /// The release's version.
    pub version: String,
    /// Who publishes the release.
    pub publisher: String,
    /// The publisher's page of the release.
    pub page: String,
    /// The archive the page offers, by its file name.
    pub archive: String,
    /// The archive's SHA-256 when the system was made, for the user's own
    /// check of the download.
    pub archive_sha256: String,
    /// The archive's own address, `https://`, where Ferrite can fetch it
    /// at the user's word (Q8, [`crate::fetch`]); none where only the page
    /// has it. With it, [`Self::archive_size`].
    #[serde(default)]
    pub url: Option<String>,
    /// The archive's size in bytes, with [`Self::url`] alone.
    #[serde(default)]
    pub archive_size: Option<u64>,
    /// The directory of the archive's own that its files are in; none
    /// where they are at its top (N4).
    #[serde(default)]
    pub archive_dir: Option<String>,
    /// The directory the archive unpacks to.
    pub unpacks_to: String,
    /// The hardware template the system was accepted on.
    pub template: String,
    /// The image's name offered by default, as [`crate::name::image`]
    /// gives it.
    pub image: String,
    /// The volumes.
    #[serde(default, rename = "volume")]
    pub volumes: Vec<Volume>,
    /// The other devices of the system's generation.
    #[serde(default, rename = "device")]
    pub devices: Vec<DeviceNeed>,
    /// What the system needs of the hardware.
    pub requires: Requires,
    /// What the release's configuration has beyond that.
    #[serde(default)]
    pub wants: Wants,
    /// The release's files the CPC uses.
    #[serde(rename = "file")]
    pub files: Vec<ReleaseFile>,
}

/// A volume of the system: its release file on a device.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    /// The device.
    pub device: DeviceNumber,
    /// The device type the system was generated with.
    #[serde(rename = "type")]
    pub kind: String,
    /// The release file, a `path` of the files.
    pub file: String,
}

/// A device of the system's generation that carries no volume of it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceNeed {
    /// The first device.
    pub device: DeviceNumber,
    /// How many devices, from [`Self::device`] on.
    #[serde(default = "one")]
    pub count: u16,
    /// Their type.
    #[serde(rename = "type")]
    pub kind: String,
    /// Their control unit's model in `cpc.toml`, where the system depends
    /// on it (MVS/CE's TSO queries a 3274 D unit, `41D`).
    #[serde(default)]
    pub cu: Option<String>,
}

fn one() -> u16 {
    1
}

/// `[requires]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    /// `S/370`.
    pub architecture: String,
    /// The CPUs.
    pub cpus: Cpus,
    /// The main storage.
    pub storage: Storage,
    /// The facilities the system needs, by their names in `cpc.toml`.
    #[serde(default)]
    pub facilities: Vec<String>,
    /// The processor models the system depends on; empty for any.
    #[serde(default)]
    pub models: Vec<String>,
}

/// The CPUs a system takes.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cpus {
    /// The fewest.
    pub min: u16,
    /// The most the system was accepted with: more is a warning.
    #[serde(default)]
    pub max: Option<u16>,
}

/// The main storage a system takes.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    /// The least, in MiB.
    pub min: u32,
}

/// `[wants]`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wants {
    /// The facilities the release's configuration has beyond what the
    /// system needs.
    #[serde(default)]
    pub facilities: Vec<String>,
}

/// A file of the release that the CPC uses.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseFile {
    /// Its path in the directory the archive unpacks to, with `/`.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256, in hexadecimal.
    pub sha256: String,
    /// Its format as released.
    pub form: Form,
}

/// A release file's format, by its header: a compressed one is its base
/// as it is; a plain one becomes a compressed base, as shadow files need
/// one (D133), checked by its hash before the copy (D234 Q3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Form {
    /// A compressed CKD image (CCKD).
    Cckd,
    /// A compressed CKD image with 64-bit offsets (CCKD64).
    Cckd64,
    /// A compressed FBA image (CFBA).
    Cfba,
    /// A plain CKD image: copied to a CCKD base.
    Ckd,
    /// A plain FBA image: copied to a CFBA base.
    Fba,
}

impl Form {
    /// Whether the file is its base as it is.
    pub fn compressed(self) -> bool {
        matches!(self, Form::Cckd | Form::Cckd64 | Form::Cfba)
    }

    /// Whether the volume is an FBA volume.
    pub fn fba(self) -> bool {
        matches!(self, Form::Cfba | Form::Fba)
    }
}

/// A system: its manifest, its own files and where it came from.
#[derive(Clone, Debug)]
pub struct System {
    /// `system.toml`.
    pub manifest: SystemManifest,
    /// Its own files, by their paths in the CPC directory: the README,
    /// the load profiles, the scripts.
    pub files: Vec<(String, String)>,
    /// Where it was found.
    pub source: Source,
}

impl System {
    /// The system of the manifest `manifest` and the own files `files`,
    /// checked: the texts ([`shown`]), the names, the version, which names
    /// directories, every path relative, each release file's
    /// SHA-256, each release file the volume of exactly one device, no
    /// device twice, the requirements, and no file of the hardware among
    /// its own (Q7).
    pub fn parse(
        manifest: &str,
        files: Vec<(String, String)>,
        source: Source,
    ) -> Result<System, String> {
        // The own files in the order of their paths, as a directory gives
        // them: a system is the same built in and read from a directory.
        let mut files = files;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        // Until its name is known, the system is told by its file.
        let file = match &source {
            Source::BuiltIn => MANIFEST.to_string(),
            Source::Home(dir) | Source::Path(dir) => dir.join(MANIFEST).display().to_string(),
            Source::Release(dir) => dir.join(RELEASE_MANIFEST).display().to_string(),
        };
        ferrite_se::config::from_toml(manifest)
            .and_then(|v| shown(&v))
            .map_err(|e| format!("{file}: {e}"))?;
        let m: SystemManifest =
            ferrite_se::config::from_toml(manifest).map_err(|e| format!("{file}: {e}"))?;
        let at = |e: String| format!("system {} ({source}): {e}", m.system);
        crate::name::catalogue(&m.system).map_err(|e| format!("{file}: system {e}"))?;
        crate::name::version(&m.version).map_err(|e| at(format!("version {e}")))?;
        crate::name::catalogue(&m.template).map_err(|e| at(format!("template {e}")))?;
        let image = crate::name::image(&m.image).map_err(at)?;
        if image != m.image {
            return Err(at(format!("image {:?}: write it as {image:?}", m.image)));
        }
        if sha::parse_hex(&m.archive_sha256).is_none() {
            return Err(at(format!("archive_sha256 {:?}", m.archive_sha256)));
        }
        match (&m.url, m.archive_size) {
            (None, None) => {}
            (Some(url), Some(size)) => {
                let plain = url.chars().all(|c| c.is_ascii_graphic());
                if !plain || crate::fetch::url_host(url).is_none_or(|h| h.contains('@')) {
                    return Err(at(format!(
                        "url {url:?}: not an https:// address of a host"
                    )));
                }
                if size == 0 {
                    return Err(at("archive_size 0".into()));
                }
                if ![".zip", ".tar"].iter().any(|e| m.archive.ends_with(e)) {
                    return Err(at(format!(
                        "url with the archive {:?}: Ferrite unpacks a .zip or a .tar",
                        m.archive
                    )));
                }
            }
            _ => return Err(at("url and archive_size: both or neither".into())),
        }
        if let Some(dir) = &m.archive_dir {
            relative(dir).map_err(|e| at(format!("archive_dir {e}")))?;
        }
        for f in &m.files {
            if sha::parse_hex(&f.sha256).is_none() {
                return Err(at(format!("{}: sha256 {:?}", f.path, f.sha256)));
            }
            relative(&f.path).map_err(at)?;
        }
        let r = &m.requires;
        if r.architecture != "S/370" {
            return Err(at(format!(
                "requires architecture {:?}: Ferrite has S/370",
                r.architecture
            )));
        }
        if r.cpus.min == 0 || r.cpus.max.is_some_and(|max| max < r.cpus.min) {
            return Err(at(format!(
                "requires cpus: min {} and max {:?}, not at least 1 and min <= max",
                r.cpus.min, r.cpus.max
            )));
        }
        if r.storage.min == 0 {
            return Err(at("requires storage: min 0".into()));
        }

        // Each release file the volume of exactly one device, each device
        // once.
        let mut devices = BTreeSet::new();
        let mut used = BTreeSet::new();
        for v in &m.volumes {
            if !m.files.iter().any(|f| f.path == v.file) {
                return Err(at(format!(
                    "volume {}: file {:?} is not a release file of the system",
                    v.device, v.file
                )));
            }
            if !used.insert(v.file.as_str()) {
                return Err(at(format!(
                    "volume {}: file {:?} is another volume's already",
                    v.device, v.file
                )));
            }
            if !devices.insert(v.device.0) {
                return Err(at(format!("device {} twice", v.device)));
            }
        }
        for f in &m.files {
            if !used.contains(f.path.as_str()) {
                return Err(at(format!("file {:?} is no volume's", f.path)));
            }
        }
        for d in &m.devices {
            if d.count == 0 || u32::from(d.device.0) + u32::from(d.count) > 0x1000 {
                return Err(at(format!(
                    "device {}: count {} beyond FFF",
                    d.device, d.count
                )));
            }
            for n in d.device.0..d.device.0 + d.count {
                if !devices.insert(n) {
                    return Err(at(format!("device {n:03X} twice")));
                }
            }
        }

        // Its own files.
        let mut paths = BTreeSet::new();
        for (p, t) in &files {
            relative(p).map_err(at)?;
            if !paths.insert(p.as_str()) {
                return Err(at(format!("{p}: twice")));
            }
            if HARDWARE
                .iter()
                .any(|h| p == h || h.ends_with('/') && p.starts_with(h))
            {
                return Err(at(format!(
                    "{p}: a file of the hardware, which is the template's; a system holds its \
                     README, its load profiles and its scripts"
                )));
            }
            if let Some(name) = p
                .strip_prefix("profiles/load/")
                .and_then(|n| n.strip_suffix(".toml"))
            {
                if !ferrite_se::config::profile_name(name) {
                    return Err(at(format!("{p}: not a load profile's name")));
                }
                ferrite_se::config::from_toml::<ferrite_se::config::LoadProfile>(t)
                    .map_err(|e| at(format!("{p}: {e}")))?;
            }
        }
        Ok(System {
            manifest: m,
            files,
            source,
        })
    }

    /// The directory of the bases in the shared media library: the
    /// system and the version, `mvsce-4.1.2`.
    pub fn base_name(&self) -> String {
        format!("{}-{}", self.manifest.system, self.manifest.version)
    }

    /// The release file of the volume `v`.
    pub fn release_file(&self, v: &Volume) -> &ReleaseFile {
        self.manifest
            .files
            .iter()
            .find(|f| f.path == v.file)
            .expect("checked by parse")
    }

    /// The system's own file `path`.
    pub fn file(&self, path: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, t)| t.as_str())
    }
}
