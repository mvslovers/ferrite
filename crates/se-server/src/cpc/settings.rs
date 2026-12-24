//! The SE's settings for its CPC (D241 Q1): its description, the lockout
//! of disruptive tasks (D240 Q2), the reset profile that `activate`
//! uses and the IOCDS slots that are write-protected (D242 Q3, a list of
//! slots, as the real SE protects each slot). The SE keeps them in the CPC directory's `run/settings.toml`,
//! the one file of `run` that lasts: the SE writes it alone, whole, as it
//! writes the configuration files ([`write_whole`]), and reads it at its
//! start, so
//! that the settings outlive the SE's restart and the CPC process's, as
//! the real SE keeps them on its disk.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_control::{Message, Severity};
use ferrite_se_api::{self as api, Problem, ProblemType};
use serde::{Deserialize, Serialize};

use super::files::write_whole;
use super::script::member;
use super::{profile_name, slot_name};
use crate::{Se, number, problem};

/// The file's name in `run`.
pub(crate) const FILE: &str = "settings.toml";

/// The reset profile `activate` uses where none is set.
pub(crate) const DEFAULT_PROFILE: &str = "default";

/// What the file starts with.
const HEADER: &str = "# The SE's settings for this CPC, written by the SE: change them\n\
                      # through the SE API's changeCpcSettings and changeIocdsSlot.\n";

/// The settings, as the file has them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    /// The CPC's description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    /// Lock out disruptive tasks: each console applies it to its own
    /// user's tasks; the SE refuses nothing for it (D240 Q2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) lockout_disruptive_tasks: bool,
    /// The reset profile `activate` uses without `reset_profile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) activation_profile: Option<String>,
    /// The IOCDS slots' settings (`[iocds]`).
    #[serde(default, skip_serializing_if = "IocdsSettings::is_empty")]
    pub(crate) iocds: IocdsSettings,
}

/// The IOCDS slots' settings: those write-protected (D242 Q3).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IocdsSettings {
    /// The slots write-protected, by name, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) write_protected: Vec<String>,
}

impl IocdsSettings {
    fn is_empty(&self) -> bool {
        self.write_protected.is_empty()
    }

    /// Whether the slot `slot` is write-protected.
    pub(crate) fn protected(&self, slot: &str) -> bool {
        self.write_protected.iter().any(|s| s == slot)
    }

    /// Protects the slot `slot`, or removes its protection.
    pub(crate) fn protect(&mut self, slot: &str, protected: bool) {
        self.write_protected.retain(|s| s != slot);
        if protected {
            self.write_protected.push(slot.to_string());
            self.write_protected.sort();
        }
    }
}

impl Settings {
    /// The file of the CPC directory `dir`.
    pub(crate) fn path(dir: &Path) -> PathBuf {
        dir.join("run").join(FILE)
    }

    /// The reset profile `activate` uses.
    pub(crate) fn activation_profile(&self) -> &str {
        self.activation_profile
            .as_deref()
            .unwrap_or(DEFAULT_PROFILE)
    }

    /// The settings of the CPC directory `dir`: the defaults where it has
    /// no file; why not where the file cannot be read or is not theirs.
    pub(crate) fn read(dir: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(Self::path(dir)) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let settings: Self = toml::from_str(&text).map_err(|e| e.to_string())?;
        if let Some(p) = &settings.activation_profile
            && !profile_name(p)
        {
            return Err(format!("`{p}` is not a reset profile's name"));
        }
        if let Some(s) = settings
            .iocds
            .write_protected
            .iter()
            .find(|s| !slot_name(s))
        {
            return Err(format!("`{s}` is not an IOCDS slot's name"));
        }
        Ok(settings)
    }

    /// Writes the settings to the CPC directory `dir`, whole, so that a
    /// reader never sees half of them ([`write_whole`]).
    pub(crate) fn write(&self, dir: &Path) -> io::Result<()> {
        let run = dir.join("run");
        fs::create_dir_all(&run)?;
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_whole(&run.join(FILE), &format!("{HEADER}{text}"))
    }
}

impl Se {
    /// Takes the settings of the CPC directory at the SE's start: the
    /// defaults, with FE0812W, where its file cannot be read.
    pub(crate) fn read_settings(&self) -> Option<Message> {
        match Settings::read(&self.dir) {
            Ok(settings) => {
                self.state().settings = settings;
                None
            }
            Err(why) => Some(Message::new(
                number::SETTINGS_IGNORED,
                Severity::Warning,
                format!(
                    "run/{FILE} cannot be read ({why}): the SE's settings for the CPC are the \
                     defaults until they are changed"
                ),
            )),
        }
    }

    /// Changes the settings that `request` gives (`changeCpcSettings`):
    /// stored before the answer, which is the CPC with them, and published
    /// as a `status` event. An empty description removes it. Never refused
    /// for a job or the lockout, which it turns off (D240 Q2).
    pub fn change_settings(&self, request: &api::CpcSettings) -> Result<api::Cpc, Problem> {
        if let Some(p) = &request.activation_profile {
            if !profile_name(p) {
                return Err(member("activation_profile", "not a reset profile's name"));
            }
            let directory = self
                .directory()
                .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
            directory
                .reset_profile(p)
                .map_err(|e| member("activation_profile", e))?;
        }
        // One change at a time, so that the file holds the last.
        let _writing = self
            .settings_written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut next = self.state().settings.clone();
        if let Some(d) = &request.description {
            next.description = (!d.is_empty()).then(|| d.clone());
        }
        if let Some(l) = request.lockout_disruptive_tasks {
            next.lockout_disruptive_tasks = l;
        }
        if let Some(p) = &request.activation_profile {
            next.activation_profile = Some(p.clone());
        }
        let changed = next != self.state().settings;
        if changed {
            next.write(&self.dir)
                .map_err(|e| crate::not_written(&format!("run/{FILE}"), None, &self.dir, &e))?;
        }
        let mut s = self.state();
        s.settings = next;
        if changed {
            self.publish_status(&s);
        }
        Ok(self.shown(&s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ferrite-se-settings-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_settings_go_to_their_file_and_back() {
        let dir = scratch("round");
        assert_eq!(Settings::read(&dir), Ok(Settings::default()));
        assert_eq!(Settings::default().activation_profile(), "default");
        let mut settings = Settings {
            description: Some("The lab's 3033".into()),
            lockout_disruptive_tasks: true,
            activation_profile: Some("mvs".into()),
            iocds: IocdsSettings::default(),
        };
        settings.iocds.protect("A2", true);
        settings.iocds.protect("A1", true);
        settings.iocds.protect("A1", true);
        settings.write(&dir).unwrap();
        let text = fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(text.starts_with("# The SE's settings"), "{text}");
        assert!(
            !dir.join("run")
                .join(format!("{}{FILE}", super::super::files::TEMPORARY))
                .exists()
        );
        assert!(
            text.contains("[iocds]\nwrite_protected = [\"A1\", \"A2\"]"),
            "{text}"
        );
        assert_eq!(Settings::read(&dir), Ok(settings.clone()));
        assert_eq!(settings.activation_profile(), "mvs");
        assert!(settings.iocds.protected("A1") && !settings.iocds.protected("A0"));
        settings.iocds.protect("A1", false);
        assert_eq!(settings.iocds.write_protected, ["A2"]);
        // The defaults are not written.
        Settings::default().write(&dir).unwrap();
        let text = fs::read_to_string(Settings::path(&dir)).unwrap();
        assert_eq!(text, HEADER);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_settings_is_refused() {
        let dir = scratch("bad");
        fs::create_dir_all(dir.join("run")).unwrap();
        for text in [
            "lockout_disruptive_tasks = \"yes\"\n",
            "activation_profile = \"../x\"\n",
            "description = \n",
            "[iocds]\nwrite_protected = [\"../A0\"]\n",
            "[iocds]\nwrite_protected = \"A0\"\n",
        ] {
            fs::write(Settings::path(&dir), text).unwrap();
            assert!(Settings::read(&dir).is_err(), "{text}");
        }
        // A member of a newer SE is passed over.
        fs::write(Settings::path(&dir), "description = \"x\"\nnewer = 1\n").unwrap();
        assert_eq!(
            Settings::read(&dir).map(|s| s.description),
            Ok(Some("x".into()))
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
