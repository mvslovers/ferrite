//! A hardware template (D247 Q1): a CPC without a system.
//!
//! Its files are a CPC directory's, with `{name}` for the CPC's name in
//! `cpc.toml` (`name = "{name}"`), and `template.toml`: its name, title,
//! description, architecture and the directories made in the CPC
//! directory. Its `emio.toml` gives the devices without a medium their
//! host side; a DASD or tape device has no entry there until a system
//! puts its volume on it. A load profile is a system's, not the
//! hardware's.
//!
//! A template from outside the binary may not turn on DIAGNOSE X'008''s
//! host shell (`[diag8] shell = true`, Q7): a downloaded file would make
//! Ferrite run host commands. Only a built-in template, which the tests
//! cover, or the user's own edit of a CPC's `cpc.toml` turns it on.

use serde::Deserialize;

use ferrite_se::config::{Backend, Cpc, Emio};

use crate::catalogue::Source;
use crate::files::relative;

/// A template's manifest.
pub const MANIFEST: &str = "template.toml";

/// What stands for the CPC's name in a template's `cpc.toml`.
pub const NAME: &str = "{name}";

/// `template.toml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateManifest {
    /// The template's name, which `--template` takes.
    pub name: String,
    /// A short title.
    pub title: String,
    /// What it is, in a sentence.
    pub description: String,
    /// `S/370`.
    pub architecture: String,
    /// The directories made in the CPC directory: of the print and punch
    /// files.
    #[serde(default)]
    pub directories: Vec<String>,
}

/// A template: its manifest, its files and where it came from.
#[derive(Clone, Debug)]
pub struct Template {
    /// `template.toml`.
    pub manifest: TemplateManifest,
    /// The files of the CPC directory, by their paths there: every file
    /// but `template.toml`.
    pub files: Vec<(String, String)>,
    /// Where it was found.
    pub source: Source,
}

impl Template {
    /// The template of the files `files`, one of them `template.toml`,
    /// checked: its name and architecture, every path relative,
    /// `cpc.toml` with `{name}` as the CPC's name, `emio.toml` without a
    /// medium, no load profile, and from outside the binary no host shell
    /// (Q7).
    pub fn parse(mut files: Vec<(String, String)>, source: Source) -> Result<Template, String> {
        // In the order of their paths, as a directory gives them.
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let text = files
            .iter()
            .find(|(p, _)| p == MANIFEST)
            .map(|(_, t)| t.clone())
            .ok_or_else(|| format!("a template ({source}) without {MANIFEST}"))?;
        ferrite_se::config::from_toml(&text)
            .and_then(|v| crate::files::shown(&v))
            .map_err(|e| format!("{MANIFEST} ({source}): {e}"))?;
        let manifest: TemplateManifest = ferrite_se::config::from_toml(&text)
            .map_err(|e| format!("{MANIFEST} ({source}): {e}"))?;
        let at = |e: String| format!("template {} ({source}): {e}", manifest.name);
        crate::name::catalogue(&manifest.name)
            .map_err(|e| format!("{MANIFEST} ({source}): template {e}"))?;
        if manifest.architecture != "S/370" {
            return Err(at(format!(
                "architecture {:?}: Ferrite has S/370",
                manifest.architecture
            )));
        }
        for d in &manifest.directories {
            relative(d).map_err(at)?;
        }
        let files: Vec<(String, String)> =
            files.into_iter().filter(|(p, _)| p != MANIFEST).collect();
        for (p, _) in &files {
            relative(p).map_err(at)?;
            if p.starts_with("profiles/load/") {
                return Err(at(format!(
                    "{p}: a load profile is the system's, not the hardware's"
                )));
            }
            if p == crate::system::MANIFEST || p == crate::system::RELEASE_MANIFEST {
                return Err(at(format!("{p}: a system's manifest in a template")));
            }
        }
        let get = |p: &str| files.iter().find(|(q, _)| q == p).map(|(_, t)| t.as_str());
        let cpc_text = get("cpc.toml").ok_or_else(|| at("no cpc.toml".into()))?;
        // `{name}` is the CPC's name, and only that: a name put in its
        // place is the name read.
        let probe = "TEMPLATE-NAME";
        let cpc: Cpc = ferrite_se::config::from_toml(&cpc_text.replace(NAME, probe))
            .map_err(|e| at(format!("cpc.toml: {e}")))?;
        if cpc.name != probe {
            return Err(at(format!(
                "cpc.toml: name = {:?}, not \"{NAME}\", which the CPC's name takes",
                cpc.name
            )));
        }
        if cpc.diag8.shell && source != Source::BuiltIn {
            return Err(at(
                "cpc.toml: [diag8] shell = true, which a template from outside Ferrite may not \
                 set: a guest program would run host commands as your user. Turn it \
                 on in the CPC's own cpc.toml, for a system you trust"
                    .into(),
            ));
        }
        if let Some(emio) = get("emio.toml") {
            if emio.contains(NAME) || emio.contains("{base}") {
                return Err(at(
                    "emio.toml: {name} or {base}, which a template's emio.toml does not take"
                        .into(),
                ));
            }
            let emio: Emio =
                ferrite_se::config::from_toml(emio).map_err(|e| at(format!("emio.toml: {e}")))?;
            for (n, b) in emio.devices().map_err(at)? {
                if medium(&b) {
                    return Err(at(format!(
                        "emio.toml: device {n:03X} has a medium, which is a system's: a template's \
                         DASD and tape devices have no entry until a system puts its volume on \
                         them"
                    )));
                }
            }
        }
        Ok(Template {
            manifest,
            files,
            source,
        })
    }

    /// The template's files for the CPC `name`: its name put in
    /// `cpc.toml`.
    pub fn files_for(&self, name: &str) -> Vec<(String, String)> {
        self.files
            .iter()
            .map(|(p, t)| {
                let t = if p == "cpc.toml" {
                    t.replace(NAME, &crate::compose::toml_inside(name))
                } else {
                    t.clone()
                };
                (p.clone(), t)
            })
            .collect()
    }

    /// The template's file `path`.
    pub fn file(&self, path: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, t)| t.as_str())
    }
}

/// Whether the backend `b` carries a medium: a DASD volume or a tape,
/// local or served.
pub fn medium(b: &Backend) -> bool {
    matches!(
        b,
        Backend::Ckd { .. }
            | Backend::Fba { .. }
            | Backend::CkdRemote { .. }
            | Backend::FbaRemote { .. }
            | Backend::Tape { .. }
    )
}
