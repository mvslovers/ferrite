//! The check of a system against a CPC's hardware (D247 Q3): what the
//! system needs, and whether the CPC has it. It never changes the
//! hardware; it says what to change.
//!
//! The hardware is the CPC's `cpc.toml`, the IOCDS of the slot that the
//! default reset profile names (A0 without one), and the devices
//! `emio.toml` gives a host side. Errors refuse the system:
//!
//! - another architecture;
//! - fewer CPUs or less storage than the system's minimum;
//! - a processor model the system depends on, and the CPC is another;
//! - a needed facility not installed;
//! - a device of the system missing from the IOCDS, or of another type;
//! - a volume's device that has a host side already (in use);
//! - a control unit's model other than the one the system needs.
//!
//! Warnings take the system all the same: more CPUs than the system was
//! accepted with, a wanted facility not installed, another processor
//! model than the system's template's.
//!
//! Each line is structured (H3): its severity, a code, the subject (a
//! device, a facility, the CPUs), the text and a hint naming the file and
//! the line to change. The command line says each as FE0831E or FE0832W,
//! and the result as FE0833I.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use ferrite_command::message::{Message, number};
use ferrite_se::config::{Cpc, Emio, ResetProfile};
use ferrite_se::iocp;

use crate::system::SystemManifest;

/// The architecture Ferrite has.
pub const ARCHITECTURE: &str = "S/370";

/// A line's severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The system is refused.
    Error,
    /// The system is taken all the same.
    Warning,
}

/// A line of the check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Error or warning.
    pub severity: Severity,
    /// What is checked: `architecture`, `cpus`, `cpus-max`, `storage`,
    /// `model`, `template-model`, `facility`, `facility-wanted`,
    /// `device-missing`, `device-type`, `device-in-use`, `cu-model`.
    pub code: &'static str,
    /// What the line is about: `CPUs`, `storage`, `facility tcpip`,
    /// `device 150`, `devices 400-41F`.
    pub subject: String,
    /// What the system needs and what the CPC has.
    pub text: String,
    /// What to change, by file and line.
    pub hint: String,
}

impl Line {
    /// The line as the command line says it: FE0831E or FE0832W.
    pub fn message(&self) -> Message {
        let text = format!("{}: {}; {}", self.subject, self.text, self.hint);
        match self.severity {
            Severity::Error => Message::error(number::CHECK_ERROR, text),
            Severity::Warning => Message::warning(number::CHECK_WARNING, text),
        }
    }
}

/// A CPC's hardware as the check reads it.
#[derive(Clone, Debug)]
pub struct Hardware {
    /// The CPC's name.
    pub name: String,
    /// The processor model.
    pub model: String,
    /// The CPUs.
    pub cpus: u16,
    /// The main storage in MiB.
    pub storage: u32,
    /// The facilities of `cpc.toml`.
    pub facilities: Vec<String>,
    /// The IOCDS slot.
    pub slot: String,
    /// The IOCDS's devices by device number.
    pub devices: BTreeMap<u16, iocp::Device>,
    /// The control units' models in `cpc.toml`, by CUNUMBR; `None` where
    /// it gives none.
    pub control_units: BTreeMap<u16, Option<String>>,
    /// The devices with a host side in `emio.toml`.
    pub attached: BTreeSet<u16>,
}

impl Hardware {
    /// The hardware of a CPC directory's files `files`, by their paths
    /// there: `cpc.toml`, the default reset profile, the IOCP source of
    /// its slot, `emio.toml`.
    pub fn read(files: &[(String, String)]) -> Result<Hardware, String> {
        Self::read_with(files, DEFAULT)
    }

    /// [`Self::read`] with the reset profile `profile`.
    fn read_with(files: &[(String, String)], profile: &str) -> Result<Hardware, String> {
        let get = |p: &str| files.iter().find(|(q, _)| q == p).map(|(_, t)| t.as_str());
        let cpc: Cpc = ferrite_se::config::from_toml(get("cpc.toml").ok_or("no cpc.toml")?)
            .map_err(|e| format!("cpc.toml: {e}"))?;
        let slot = slot_of(files, profile)?;
        let source_path = format!("iocds/{slot}.iocp");
        let source = get(&source_path).ok_or_else(|| format!("no {source_path}"))?;
        let (iocds, messages) = iocp::compile(source);
        let iocds = iocds.ok_or_else(|| {
            let first = messages
                .iter()
                .find(|m| m.severity == iocp::Severity::Error)
                .map(|m| format!(": {} line {}: {}", m.id, m.line, m.text))
                .unwrap_or_default();
            format!("{source_path}: the IOCDS is not built{first}")
        })?;
        let mut control_units = BTreeMap::new();
        for cu in &iocds.control_units {
            let model = cpc.control_unit(cu.number)?.and_then(|h| h.model.clone());
            control_units.insert(cu.number, model);
        }
        let attached = match get("emio.toml") {
            Some(t) => ferrite_se::config::from_toml::<Emio>(t)
                .map_err(|e| format!("emio.toml: {e}"))?
                .devices()?
                .into_keys()
                .collect(),
            None => BTreeSet::new(),
        };
        Ok(Hardware {
            name: cpc.name,
            model: cpc.model,
            cpus: cpc.cpus,
            storage: cpc.storage,
            facilities: cpc.facilities,
            slot,
            devices: iocds.devices.into_iter().map(|d| (d.number, d)).collect(),
            control_units,
            attached,
        })
    }

    /// The hardware of the CPC directory `dir` as its files give it
    /// (`ferrite image check` and `image new`, Q4): `cpc.toml`, the
    /// default reset profile where it has a file, the IOCP source of the
    /// slot that profile names, and `emio.toml` where it has one.
    pub fn of_dir(dir: &Path) -> Result<Hardware, String> {
        Self::of_profile(dir, DEFAULT)
    }

    /// [`Self::of_dir`] with the reset profile `profile` in place of the
    /// default one, as the Support Element's power-on reset takes it.
    pub fn of_profile(dir: &Path, profile: &str) -> Result<Hardware, String> {
        let read = |p: &str| -> Result<Option<(String, String)>, String> {
            let path = dir.join(p);
            match std::fs::read_to_string(&path) {
                Ok(text) => Ok(Some((p.to_string(), text))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("{}: {e}", path.display())),
            }
        };
        let mut files = Vec::new();
        for p in ["cpc.toml", &profile_path(profile), "emio.toml"] {
            files.extend(read(p)?);
        }
        let in_dir = |e: String| format!("{}: {e}", dir.display());
        let slot = slot_of(&files, profile).map_err(in_dir)?;
        files.extend(read(&format!("iocds/{slot}.iocp"))?);
        Hardware::read_with(&files, profile).map_err(in_dir)
    }
}

/// The reset profile of a power-on reset that names none.
const DEFAULT: &str = "default";

fn profile_path(profile: &str) -> String {
    format!("profiles/reset/{profile}.toml")
}

/// The IOCDS slot that the reset profile `profile` among `files` names;
/// that of a profile without keys where `default` has no file.
fn slot_of(files: &[(String, String)], profile: &str) -> Result<String, String> {
    let path = profile_path(profile);
    match files.iter().find(|(p, _)| *p == path) {
        Some((_, t)) => ferrite_se::config::from_toml::<ResetProfile>(t)
            .map(|p| p.iocds)
            .map_err(|e| format!("{path}: {e}")),
        None if profile == DEFAULT => Ok(ResetProfile::default().iocds),
        None => Err(format!("no {path}")),
    }
}

/// A device type of `system.toml` against the IOCDS's device: the UNIT,
/// and the MODEL where the type names one (`3278-2`).
fn same_type(kind: &str, d: &iocp::Device) -> bool {
    match kind.split_once('-') {
        Some((unit, model)) => d.unit == unit && d.model.as_deref() == Some(model),
        None => d.unit == kind,
    }
}

/// The type of the IOCDS's device as `system.toml` writes it.
fn type_of(d: &iocp::Device) -> String {
    match &d.model {
        Some(m) => format!("{}-{m}", d.unit),
        None => d.unit.clone(),
    }
}

/// Device numbers as ranges: `150, 400-41F`.
pub struct Ranges<'a>(pub &'a [u16]);

impl fmt::Display for Ranges<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut i = 0;
        let mut first = true;
        while i < self.0.len() {
            let mut j = i;
            while j + 1 < self.0.len() && self.0[j + 1] == self.0[j] + 1 {
                j += 1;
            }
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            if i == j {
                write!(f, "{:03X}", self.0[i])?;
            } else {
                write!(f, "{:03X}-{:03X}", self.0[i], self.0[j])?;
            }
            i = j + 1;
        }
        Ok(())
    }
}

/// `devices 400-41F` or `device 150`.
fn subject(numbers: &[u16]) -> String {
    if numbers.len() == 1 {
        format!("device {:03X}", numbers[0])
    } else {
        format!("devices {}", Ranges(numbers))
    }
}

/// The check of the system `system` against the hardware `hw`;
/// `template_model` is the processor model of the system's template,
/// where it is known.
pub fn check(system: &SystemManifest, hw: &Hardware, template_model: Option<&str>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = |severity, code, subject: String, text: String, hint: String| {
        lines.push(Line {
            severity,
            code,
            subject,
            text,
            hint,
        });
    };
    use Severity::{Error, Warning};
    let r = &system.requires;
    if r.architecture != ARCHITECTURE {
        line(
            Error,
            "architecture",
            "architecture".into(),
            format!(
                "the system needs {}, the CPC is {ARCHITECTURE}",
                r.architecture
            ),
            "another system or another CPC".into(),
        );
    }
    if hw.cpus < r.cpus.min {
        line(
            Error,
            "cpus",
            "CPUs".into(),
            format!(
                "the system needs {} at least, the CPC has {}",
                r.cpus.min, hw.cpus
            ),
            format!("cpc.toml: cpus = {}", r.cpus.min),
        );
    }
    if let Some(max) = r.cpus.max
        && hw.cpus > max
    {
        line(
            Warning,
            "cpus-max",
            "CPUs".into(),
            format!(
                "the CPC has {}, the system was accepted with {max} at most",
                hw.cpus
            ),
            format!("cpc.toml: cpus = {max} for the system as accepted"),
        );
    }
    if hw.storage < r.storage.min {
        line(
            Error,
            "storage",
            "storage".into(),
            format!(
                "the system needs {} MiB at least, the CPC has {} MiB",
                r.storage.min, hw.storage
            ),
            format!("cpc.toml: storage = {}", r.storage.min),
        );
    }
    if !r.models.is_empty() && !r.models.contains(&hw.model) {
        line(
            Error,
            "model",
            "processor model".into(),
            format!(
                "the system depends on the model {}, the CPC is a {:?}",
                r.models.join(" or "),
                hw.model
            ),
            format!("cpc.toml: model = {:?}", r.models[0]),
        );
    }
    if let Some(m) = template_model
        && m != hw.model
        && r.models.is_empty()
    {
        line(
            Warning,
            "template-model",
            "processor model".into(),
            format!(
                "the system was accepted on a {m} ({}), the CPC is a {:?}",
                system.template, hw.model
            ),
            format!("cpc.toml: model = {m:?} for the system as accepted"),
        );
    }
    for f in &r.facilities {
        if !hw.facilities.contains(f) {
            line(
                Error,
                "facility",
                format!("facility {f}"),
                "the system needs it, the CPC does not have it".into(),
                format!("cpc.toml: add {f:?} to facilities"),
            );
        }
    }
    for f in &system.wants.facilities {
        if !hw.facilities.contains(f) {
            line(
                Warning,
                "facility-wanted",
                format!("facility {f}"),
                "the release's configuration has it, the CPC does not".into(),
                format!("cpc.toml: add {f:?} to facilities"),
            );
        }
    }
    let source = format!("iocds/{}.iocp", hw.slot);
    for v in &system.volumes {
        let n = v.device.0;
        match hw.devices.get(&n) {
            None => line(
                Error,
                "device-missing",
                subject(&[n]),
                format!(
                    "the volume {} needs a {} here, the IOCDS {} has no device {n:03X}",
                    v.file, v.kind, hw.slot
                ),
                format!("{source}: {}", iodevice(&[n], &v.kind)),
            ),
            Some(d) if !same_type(&v.kind, d) => line(
                Error,
                "device-type",
                subject(&[n]),
                format!(
                    "the volume {} needs a {}, the IOCDS {} has a {}",
                    v.file,
                    v.kind,
                    hw.slot,
                    type_of(d)
                ),
                format!("{source}: {}", iodevice(&[n], &v.kind)),
            ),
            Some(_) if hw.attached.contains(&n) => line(
                Error,
                "device-in-use",
                subject(&[n]),
                format!(
                    "the volume {} needs it, and it has a host side already",
                    v.file
                ),
                format!("emio.toml: [device.\"{n:03X}\"], or another device for the volume"),
            ),
            Some(_) => {}
        }
    }
    for need in &system.devices {
        let range: Vec<u16> = (need.device.0..need.device.0 + need.count).collect();
        let missing: Vec<u16> = range
            .iter()
            .copied()
            .filter(|n| !hw.devices.contains_key(n))
            .collect();
        if !missing.is_empty() {
            line(
                Error,
                "device-missing",
                subject(&missing),
                format!(
                    "the system's generation has a {} here, the IOCDS {} has none",
                    need.kind, hw.slot
                ),
                format!("{source}: {}", iodevice(&missing, &need.kind)),
            );
        }
        let other: Vec<u16> = range
            .iter()
            .copied()
            .filter(|n| hw.devices.get(n).is_some_and(|d| !same_type(&need.kind, d)))
            .collect();
        if let Some(first) = other.first() {
            line(
                Error,
                "device-type",
                subject(&other),
                format!(
                    "the system's generation has a {} here, the IOCDS {} a {}",
                    need.kind,
                    hw.slot,
                    type_of(&hw.devices[first])
                ),
                format!("{source}: {}", iodevice(&other, &need.kind)),
            );
        }
        let Some(want) = &need.cu else { continue };
        let mut cus = BTreeSet::new();
        let wrong: Vec<u16> = range
            .iter()
            .copied()
            .filter(|n| {
                let Some(d) = hw.devices.get(n) else {
                    return false;
                };
                let models: Vec<Option<&String>> = d
                    .control_units
                    .iter()
                    .map(|c| hw.control_units.get(c).and_then(Option::as_ref))
                    .collect();
                let ok = models.contains(&Some(want));
                if !ok {
                    cus.extend(d.control_units.iter().copied());
                }
                !ok
            })
            .collect();
        if !wrong.is_empty() {
            let cu = cus.first().copied().unwrap_or(0);
            let has = hw
                .control_units
                .get(&cu)
                .and_then(Option::as_ref)
                .map_or("none in cpc.toml (its type's default)".to_string(), |m| {
                    m.clone()
                });
            line(
                Error,
                "cu-model",
                subject(&wrong),
                format!(
                    "the system needs their control unit's model {want}, control unit {cu:03X} \
                     has {has}"
                ),
                format!("cpc.toml: [control-unit.\"{cu:03X}\"] model = {want:?}"),
            );
        }
    }
    lines
}

/// The UNIT of a type of `system.toml`.
/// The IOCP statements that give the devices `numbers` the type `kind`:
/// `IODEVICE ADDRESS=015,UNIT=1403` or `IODEVICE
/// ADDRESS=(400,32),UNIT=3278,MODEL=2`, one per run of numbers.
fn iodevice(numbers: &[u16], kind: &str) -> String {
    let unit = match kind.split_once('-') {
        Some((unit, model)) => format!("UNIT={unit},MODEL={model}"),
        None => format!("UNIT={kind}"),
    };
    let mut runs: Vec<(u16, u16)> = Vec::new();
    for &n in numbers {
        match runs.last_mut() {
            Some((first, count)) if *first + *count == n => *count += 1,
            _ => runs.push((n, 1)),
        }
    }
    runs.iter()
        .map(|&(first, count)| match count {
            1 => format!("IODEVICE ADDRESS={first:03X},{unit}"),
            _ => format!("IODEVICE ADDRESS=({first:03X},{count}),{unit}"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// FE0833I: the result of the check of the system `system` against the
/// CPC `hw`.
pub fn summary(system: &SystemManifest, hw: &Hardware, lines: &[Line]) -> Message {
    let errors = lines
        .iter()
        .filter(|l| l.severity == Severity::Error)
        .count();
    let warnings = lines.len() - errors;
    let plural = |n: usize, one: &str, many: &str| match n {
        0 => format!("no {one}"),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    Message::info(
        number::CHECK_RESULT,
        format!(
            "system {} ({} {}) checked against the hardware of CPC {} (IOCDS {}): {}, {}{}",
            system.system,
            system.title,
            system.version,
            hw.name,
            hw.slot,
            plural(errors, "error", "errors"),
            plural(warnings, "warning", "warnings"),
            if errors > 0 {
                "; the system is refused"
            } else {
                ""
            }
        ),
    )
}
