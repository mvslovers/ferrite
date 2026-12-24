//! The bodies only requests carry. Each keeps the members it does not
//! know ([`Extra`]) for [`Check`].

use serde::{Deserialize, Serialize};

use crate::check::{Check, FieldError, Pointer, check_members};
use crate::model::{Compression, DasdFormat, MediaRef, Rate};
use crate::wire::{CpuAddress, DasdType, DeviceNumber, Extra};

wire_enum! {
    /// A load's reset (D160).
    pub enum LoadType {
        /// Clear.
        Clear = "clear",
        /// Normal.
        Normal = "normal",
    }
}

wire_enum! {
    /// A system reset's kind.
    pub enum ResetType {
        /// Normal.
        Normal = "normal",
        /// Clear.
        Clear = "clear",
    }
}

/// The SE's settings for the CPC (`changeCpcSettings`, a PATCH).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpcSettings {
    /// The description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Lock out disruptive tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockout_disruptive_tasks: Option<bool>,
    /// The reset profile `activate` uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_profile: Option<String>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(CpcSettings {
    description => "description",
    lockout_disruptive_tasks => "lockout_disruptive_tasks",
    activation_profile => "activation_profile",
});

/// Power off (`powerOff`), and deactivate.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PowerOffRequest {
    /// Also while a system is up (D183).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(PowerOffRequest { force => "force" });

/// Deactivate (`deactivate`): as power-off.
pub type DeactivateRequest = PowerOffRequest;

/// A power-on reset (`powerOnReset`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PowerOnResetRequest {
    /// The reset profile; default the CPC's activation profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_profile: Option<String>,
    /// An IOCDS slot instead of the profile's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iocds: Option<String>,
    /// Also while a system is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(PowerOnResetRequest {
    reset_profile => "reset_profile",
    iocds => "iocds",
    force => "force",
});

/// Activate (`activate`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivateRequest {
    /// The reset profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_profile: Option<String>,
    /// A load profile, or no load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<LoadChoice>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(ActivateRequest { reset_profile => "reset_profile", load => "load" });

/// Activate's load: a load profile (`--load P`), or `false`, no load
/// (`--no-load`). `true` is no value (422).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LoadChoice {
    /// A load profile.
    Profile(String),
    /// `false`, no load.
    Flag(bool),
}

impl Check for LoadChoice {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if *self == Self::Flag(true) {
            errors.push(FieldError::member(
                at,
                "a load profile's name, or false for no load",
            ));
        }
    }
}

/// A load (`load`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadRequest {
    /// The load profile; default as `load` without a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Overrides the profile's reset for this load (D160).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<LoadType>,
    /// Load and stop (D179).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<bool>,
    /// The profile's script; false: noscript (D185). By default it runs,
    /// but not with an `address`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<bool>,
    /// Store status before a normal load. Default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_status: Option<bool>,
    /// The device to load from for this load, in place of the profile's
    /// address or list-directed IPL (draft.9); its script does not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<DeviceNumber>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(LoadRequest {
    profile => "profile",
    kind => "type",
    stop => "stop",
    script => "script",
    store_status => "store_status",
    address => "address",
});

/// An order to a CPU, or without one to the operation's default CPUs
/// (start, stop, restart, interrupt, store status, check-stop).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OptionalCpu {
    /// The CPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(OptionalCpu { cpu => "cpu" });

/// A system reset (`reset`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResetRequest {
    /// Normal or clear.
    #[serde(rename = "type")]
    pub kind: ResetType,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(ResetRequest { kind => "type" });

/// The rate control (`setRate`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetRateRequest {
    /// Process or step.
    pub rate: Rate,
    /// One CPU; without, every CPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(SetRateRequest { rate => "rate", cpu => "cpu" });

/// A script by its file (`runScript` as JSON; as text/plain the body is
/// the steps).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunScriptRequest {
    /// A file in the CPC directory.
    pub file: String,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(RunScriptRequest { file => "file" });

/// A line at the integrated console (`consoleInput`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsoleInputRequest {
    /// The line; empty: END without text.
    pub text: String,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(ConsoleInputRequest { text => "text" });

/// An IOCDS slot's write protection (`changeIocdsSlot`, a PATCH).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChangeIocdsSlotRequest {
    /// Write-protected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_protected: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(ChangeIocdsSlotRequest { write_protected => "write_protected" });

/// A build of an IOCDS slot (`buildIocds`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BuildIocdsRequest {
    /// Check only, without writing the IOCDS. Default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(BuildIocdsRequest { check => "check" });

/// A new volume (`newDasd`, `ferrite dasd init`, D46).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DasdInit {
    /// The file.
    pub file: MediaRef,
    /// The type.
    #[serde(rename = "type")]
    pub kind: DasdType,
    /// CKD: the cylinders, alternates included; default the model's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cylinders: Option<u32>,
    /// FBA: the blocks; default the model's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<u64>,
    /// The format; default cckd for CKD, cfba for FBA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<DasdFormat>,
    /// The compression of a CCKD or CFBA image; default zlib.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress: Option<Compression>,
    /// The volume serial; default FERRIT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volser: Option<String>,
    /// The VTOC's tracks, CKD only; default 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vtoc: Option<u32>,
    /// No label and no VTOC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(DasdInit {
    file => "file",
    kind => "type",
    cylinders => "cylinders",
    blocks => "blocks",
    format => "format",
    compress => "compress",
    volser => "volser",
    vtoc => "vtoc",
    raw => "raw",
});

/// Whether `name` is a system's name of the catalogue: 1 to 32 lower-case
/// letters, digits and `-`, the first a letter or a digit (D247 Q7).
pub fn is_system_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Whether `name` is an image's name: 1 to 8 letters and digits, the first
/// a letter, in either case (D247 Q5).
pub fn is_image_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=8).contains(&b.len())
        && b[0].is_ascii_alphabetic()
        && b.iter().all(u8::is_ascii_alphanumeric)
}

fn check_system_name(name: &str, at: &Pointer, errors: &mut Vec<FieldError>) {
    if !is_system_name(name) {
        errors.push(FieldError::member(
            at,
            format!(
                "not a system's name (1 to 32 lower-case letters, digits and -, \
                 the first a letter or a digit): `{name}`"
            ),
        ));
    }
}

/// `checkSystem`'s body: the system to check against the CPC's hardware.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckSystemRequest {
    /// A system's name, as `listSystems` lists it.
    pub system: String,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

impl Check for CheckSystemRequest {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        self.extra.check_at(at, errors);
        check_system_name(&self.system, &at.child("system"), errors);
    }
}

/// A system to put on the CPC as its image (`addImage`, `ferrite image
/// new`, D247 Q4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddImage {
    /// A system's name, as `listSystems` lists it.
    pub system: String,
    /// The image's name; default the system's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Fetch the release first where it is not on the SE's host, as
    /// `fetchRelease` does. Default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<bool>,
    /// Keep the image's bases in its own directory, as `ferrite image new
    /// --standalone` does. Default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standalone: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

impl Check for AddImage {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        self.extra.check_at(at, errors);
        check_system_name(&self.system, &at.child("system"), errors);
        if let Some(image) = &self.image
            && !is_image_name(image)
        {
            errors.push(FieldError::member(
                &at.child("image"),
                format!(
                    "not an image's name (1 to 8 letters and digits, the first a letter): \
                     `{image}`"
                ),
            ));
        }
        self.fetch.check_at(&at.child("fetch"), errors);
    }
}

/// A check of a volume (`checkDasd`, `ferrite dasd check`, D59).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DasdCheck {
    /// The file.
    pub file: MediaRef,
    /// The template of its shadow files (D133); not with `repair`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<MediaRef>,
    /// Repair. Default false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(DasdCheck { file => "file", shadow => "shadow", repair => "repair" });

/// A copy of a volume (`copyDasd`, `ferrite dasd copy`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DasdCopy {
    /// From.
    pub from: MediaRef,
    /// To; never written over.
    pub to: MediaRef,
    /// The template of `from`'s shadow files, merged into one image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<MediaRef>,
    /// The new image's format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<DasdFormat>,
    /// The new image's compression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress: Option<Compression>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(DasdCopy {
    from => "from",
    to => "to",
    shadow => "shadow",
    format => "format",
    compress => "compress",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activate_takes_a_profile_or_a_flag() {
        let a: ActivateRequest = toml::from_str("load = \"ipl\"").unwrap();
        assert_eq!(a.load, Some(LoadChoice::Profile("ipl".into())));
        let a: ActivateRequest = toml::from_str("load = false").unwrap();
        assert_eq!(a.load, Some(LoadChoice::Flag(false)));
        assert!(a.check().is_ok());
        // `true` says nothing that no `load` does not.
        let a: ActivateRequest = toml::from_str("load = true").unwrap();
        let e = a.check().unwrap_err();
        assert_eq!(e[0].pointer.as_deref(), Some("/load"));
    }

    #[test]
    fn dasd_init_checks_its_type_and_its_file() {
        let d: DasdInit =
            toml::from_str("type = \"3390-27\"\n[file]\npath = \"a.cckd\"\nlibrary = \"host\"\n")
                .unwrap();
        // `host` is a device's medium's, not a request's.
        let mut e: Vec<_> = d
            .check()
            .unwrap_err()
            .into_iter()
            .map(|e| e.pointer.unwrap())
            .collect();
        e.sort();
        assert_eq!(e, ["/file/library", "/type"]);
    }

    #[test]
    fn add_image_checks_its_names() {
        let a: AddImage = toml::from_str("system = \"mvs38j\"\nimage = \"tk5\"\n").unwrap();
        assert_eq!(a.check(), Ok(()));
        let a: AddImage =
            toml::from_str("system = \"MVS38J\"\nimage = \"9TK\"\nfetch = true\n").unwrap();
        let e: Vec<_> = a
            .check()
            .unwrap_err()
            .into_iter()
            .map(|e| e.pointer.unwrap())
            .collect();
        assert_eq!(e, ["/system", "/image"]);
        assert!(is_system_name("vm370-sixpack"));
        assert!(!is_system_name("-vm"));
        assert!(!is_system_name(&"a".repeat(33)));
        assert!(is_image_name("MVS38J"));
        assert!(!is_image_name("TOOLONG99"));
    }

    #[test]
    fn an_empty_body_is_a_request_without_members() {
        let o: OptionalCpu = toml::from_str("").unwrap();
        assert_eq!(o, OptionalCpu::default());
        let o: OptionalCpu = toml::from_str("cpu = 16").unwrap();
        assert_eq!(o.check().unwrap_err()[0].pointer.as_deref(), Some("/cpu"));
    }

    #[test]
    fn an_unknown_member_is_never_sent() {
        let l: LoadRequest = toml::from_str("profile = \"p\"\nquick = true\n").unwrap();
        assert_eq!(l.extra.0.len(), 1);
        assert_eq!(toml::to_string(&l).unwrap(), "profile = \"p\"\n");
    }
}
