//! `ferrite cpc new <name>` with the hardware as options (D278): a CPC
//! without a template and without a system, for a system that is to be
//! installed, from tape for instance.
//!
//! Each kind of device has an option of its own, given as often as needed,
//! with a value of one form, `<device>[,<count>][=<type>][:<what is in
//! it>]` (`Spec`): `--display 0C0,8`, `--disk 150=3350:WORK01`,
//! `--tape 180=3420:starter.aws`. What is behind the colon is a new disk's
//! volume serial or the file of a tape. The channels, the control units and
//! the IOCP source come from the list of the devices, by the code of
//! `ferrite import hercules` ([`iocp`]); channels of one's own and two paths
//! to a control unit are a matter of the IOCP source, changed afterwards.
//!
//! What cannot be as asked for is refused with the reason before anything is
//! written (`Options::machine`); then the CPC directory is written whole,
//! its volumes as `ferrite dasd init` makes them, or not at all
//! ([`ferrite_system::place::new_of_parts`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ferrite_dasd::InitRequest;
use ferrite_devices::fba;
use ferrite_system::place::{NewRequest, Parts, new_of_parts};

use crate::import::hercules::Origin;
use crate::import::map::{self, Class, Cpc, Device, Value};
use crate::import::{cpc_toml, full, iocp, quoted, run_command, table};
use crate::message::{Message, number};

/// The processor models whose number is known, with what STORE CPU ID
/// stores: "leftmost zero digits, if necessary, followed by the digits of
/// the System/370 model number. For example, a Model 145 or 3033 system
/// would store 0145 hex or 3033 hex" (GA22-7000-10 p. 10-49). The machine
/// types 3115 to 3168 are the models 115 to 168, which GC35-0152-05 (1.2.22)
/// lists as 0115 to 0168; the 3084 stores 3084 (GA22-7088-4 p. 2-8).
const MODELS: [(&str, &str); 22] = [
    ("3115", "0115"),
    ("3125", "0125"),
    ("3135", "0135"),
    ("3138", "0138"),
    ("3145", "0145"),
    ("3148", "0148"),
    ("3155", "0155"),
    ("3158", "0158"),
    ("3165", "0165"),
    ("3168", "0168"),
    ("3031", "3031"),
    ("3032", "3032"),
    ("3033", "3033"),
    ("3081", "3081"),
    ("3083", "3083"),
    ("3084", "3084"),
    ("3090", "3090"),
    ("4321", "4321"),
    ("4331", "4331"),
    ("4341", "4341"),
    ("4361", "4361"),
    ("4381", "4381"),
];

/// The CPU identification without `--model`, cpc.toml's default.
const CPU_ID: &str = ferrite_se::config::DEFAULT_CPU_ID;

/// Main storage without `--storage`, in MiB.
const STORAGE: u32 = 16;
/// The most main storage, in MiB, as `storage` in cpc.toml takes it with
/// extended real addressing: its 26-bit addresses reach 64 MiB (GA22-7000-10,
/// pp. 1-1, 1-2). The facility is standard, and no option here removes it.
const MAX_STORAGE: u32 = 64;

/// A kind of device, each with its option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Console,
    Display,
    Disk,
    Tape,
    Reader,
    Punch,
    Printer,
}

impl Kind {
    /// The kind of the option `option`.
    fn of(option: &str) -> Option<Self> {
        Some(match option {
            "--console" => Self::Console,
            "--display" => Self::Display,
            "--disk" => Self::Disk,
            "--tape" => Self::Tape,
            "--reader" => Self::Reader,
            "--punch" => Self::Punch,
            "--printer" => Self::Printer,
            _ => return None,
        })
    }

    /// The type without `=<type>`; none for a disk, which has to name it.
    fn default_type(self) -> Option<&'static str> {
        match self {
            Self::Console => Some("3215"),
            Self::Display => Some("3278-2"),
            Self::Disk => None,
            Self::Tape => Some("3420"),
            Self::Reader => Some("3505"),
            Self::Punch => Some("3525"),
            Self::Printer => Some("1403"),
        }
    }

    /// The types it has, for a refusal.
    fn types(self) -> &'static str {
        match self {
            Self::Console => "3215 or 1052",
            Self::Display => "3278-2, 3278-3, 3278-4 or 3278-5",
            Self::Disk => {
                "one of `ferrite dasd init`, such as 3350, 3330-11, 3380-K or 3370-A1 (`ferrite \
                 dasd --help` has them all)"
            }
            Self::Tape => "3420, 3410 or 3480",
            Self::Reader => "3505 or 2501",
            Self::Punch => "3525",
            Self::Printer => "1403, 3203 or 3211",
        }
    }

    /// A device of the type `ty`, upper case: the IOCP's UNIT and MODEL,
    /// the UNIT of its control unit, and how many unit addresses a control
    /// unit may span, as the import has them ([`map`]).
    fn device(self, ty: &str) -> Option<Type> {
        // The disks whose model their image's size does not tell.
        let model = match ty {
            "3330-11" => Some("11"),
            "3380-D" => Some("D"),
            "3380-J" => Some("J"),
            "3370-B1" => Some("B1"),
            "3370-B2" => Some("B2"),
            _ => None,
        };
        let of = |unit: &str, cu, block| Type {
            unit: unit.to_string(),
            model: model.map(str::to_string),
            cu,
            block,
        };
        Some(match (self, ty) {
            (Self::Console, "3215") => of(ty, "3215", 16),
            (Self::Console, "1052") => of(ty, "1052", 16),
            (Self::Display, _) => {
                let model = match ty {
                    "3278" => "2",
                    _ => ty.strip_prefix("3278-")?,
                };
                if !["2", "3", "4", "5"].contains(&model) {
                    return None;
                }
                Type {
                    model: Some(model.to_string()),
                    ..of("3278", "3274", 32)
                }
            }
            (Self::Disk, _) => {
                let unit = ty.split('-').next().unwrap_or(ty);
                if ferrite_dasd::fba_type(ty).is_some() {
                    return Some(of(unit, fba::control_unit(unit)?, 8));
                }
                ferrite_dasd::device_type(ty)?;
                let (_, cu) = map::dasd_type(unit)?;
                // A 3880 takes the later 3380s with a feature only (D203),
                // a 3990 takes them all.
                let later = unit == "3380" && !matches!(ty, "3380" | "3380-1");
                of(unit, if later { "3990" } else { cu }, 8)
            }
            (Self::Tape, "3420" | "3410") => of(ty, "3803", 8),
            (Self::Tape, "3480") => of(ty, "3480", 8),
            (Self::Reader, "3505" | "2501") | (Self::Punch, "3525") => of(ty, "2821", 16),
            (Self::Printer, "1403") => of(ty, "2821", 16),
            // The model 5 has its control unit in it (GA32-0039-2 p. 8-3203-2);
            // a control unit for each model 4 is our choice.
            (Self::Printer, "3203") => of(ty, "3203", 1),
            (Self::Printer, "3211") => of(ty, "3811", 16),
            _ => return None,
        })
    }

    /// The import's class of its devices.
    fn class(self) -> Class {
        match self {
            Self::Console => Class::Console,
            Self::Display => Class::Display,
            Self::Disk => Class::Dasd,
            Self::Tape => Class::Tape,
            Self::Reader => Class::Reader,
            Self::Punch | Self::Printer => Class::Output,
        }
    }
}

/// A type of device in the IOCP.
struct Type {
    unit: String,
    model: Option<String>,
    cu: &'static str,
    block: u16,
}

/// The value of a device's option, taken apart but not looked at with the
/// others.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Spec {
    /// The first device number.
    first: u16,
    /// How many, from `first` on.
    count: u16,
    /// The type, upper case, where one is given.
    ty: Option<String>,
    /// What is behind the colon.
    content: Option<String>,
}

/// A device number: three hexadecimal digits, as in the IOCP source and in
/// emio.toml.
fn device_number(text: &str) -> Result<u16, String> {
    if text.len() == 3 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return u16::from_str_radix(text, 16).map_err(|e| e.to_string());
    }
    let hint = match text.split(['.', '-']).next() {
        Some(first) if first.len() < text.len() => {
            format!(": several devices are given with their count, as {first},8")
        }
        _ => String::new(),
    };
    Err(format!(
        "{text:?} is no device number, which has three hexadecimal digits, such as 00C or 150{hint}"
    ))
}

impl Spec {
    /// Takes `<device>[,<count>][=<type>][:<what is in it>]` apart: at the
    /// first colon first, as a path behind it may have every other sign.
    fn parse(text: &str) -> Result<Self, String> {
        let (head, content) = match text.split_once(':') {
            Some((_, "")) => return Err("nothing behind the colon".into()),
            Some((h, c)) => (h, Some(c.to_string())),
            None => (text, None),
        };
        let (address, ty) = match head.split_once('=') {
            Some((_, "")) => return Err("no type behind the =".into()),
            Some((a, t)) => (a, Some(t.to_ascii_uppercase())),
            None => (head, None),
        };
        let (number, count) = match address.split_once(',') {
            Some((n, c)) => {
                let count = c
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| c.parse::<u16>().ok())
                    .flatten()
                    .filter(|c| (1..=256).contains(c))
                    .ok_or_else(|| {
                        format!("{c:?} is no count of devices, a decimal number from 1 to 256")
                    })?;
                (n, count)
            }
            None => (address, 1),
        };
        let first = device_number(number)?;
        if (first & 0xFF) + count > 0x100 {
            return Err(format!(
                "{count} devices from {first:03X} on go beyond {:X}FF, the last device of the \
                 channel",
                first >> 8
            ));
        }
        Ok(Self {
            first,
            count,
            ty,
            content,
        })
    }
}

/// The hardware options of a command line, in their order.
#[derive(Debug, Default)]
pub struct Options {
    model: Option<String>,
    storage: Option<String>,
    cpus: Option<String>,
    load: Option<String>,
    load_at_power_on: bool,
    /// Each device's option, its kind and its value.
    devices: Vec<(String, Kind, String)>,
    /// The first option given.
    first: Option<String>,
}

/// A CPC of [`Options`], checked.
#[derive(Debug)]
struct Machine {
    cpc: Cpc,
    units: Vec<iocp::ControlUnit>,
    /// The new volumes: the device and the volume.
    volumes: Vec<(u16, InitRequest)>,
    /// The display whose client the load at power-on waits for.
    waits_for: Option<u16>,
}

impl Options {
    /// Takes the option `a` with its value of `args`; false for one that is
    /// none of the hardware.
    pub fn take<'a>(
        &mut self,
        a: &str,
        args: &mut impl Iterator<Item = &'a String>,
    ) -> Result<bool, String> {
        let kind = Kind::of(a);
        if kind.is_none()
            && !matches!(
                a,
                "--model" | "--storage" | "--cpus" | "--load" | "--load-at-power-on"
            )
        {
            return Ok(false);
        }
        self.first.get_or_insert_with(|| a.to_string());
        if a == "--load-at-power-on" {
            self.load_at_power_on = true;
            return Ok(true);
        }
        let value = args
            .next()
            .ok_or_else(|| wrong(format!("{a}: its value is missing")))?
            .clone();
        if let Some(kind) = kind {
            self.devices.push((a.to_string(), kind, value));
            return Ok(true);
        }
        let of = match a {
            "--model" => &mut self.model,
            "--storage" => &mut self.storage,
            "--cpus" => &mut self.cpus,
            _ => &mut self.load,
        };
        if of.replace(value).is_some() {
            return Err(wrong(format!("{a}: given twice")));
        }
        Ok(true)
    }

    /// The first of them on the command line, if there is one.
    pub fn given(&self) -> Option<&str> {
        self.first.as_deref()
    }

    /// The machine they describe, for the CPC `name`, or why there is none.
    /// Nothing is written.
    fn machine(&self, name: &str) -> Result<Machine, String> {
        let mut cpc = Cpc {
            name: name.to_string(),
            storage: in_range(
                "--storage",
                self.storage.as_deref(),
                STORAGE,
                MAX_STORAGE,
                "MiB",
            )?,
            cpu_id: CPU_ID.to_string(),
            load_at_power_on: self.load_at_power_on,
            ..Cpc::default()
        };
        let cpus = u32::from(ferrite_arch_s370::mp::MAX_CPUS);
        cpc.cpus = in_range("--cpus", self.cpus.as_deref(), 1, cpus, "CPUs")? as u16;
        if let Some(m) = &self.model {
            let Some((model, stored)) = MODELS.iter().find(|(model, _)| model == m) else {
                let known: Vec<&str> = MODELS.iter().map(|(m, _)| *m).collect();
                return Err(format!(
                    "--model {m}: not a model whose CPU identification is known: {}; for another \
                     one leave --model out and set model and cpu_id in cpc.toml",
                    known.join(", ")
                ));
            };
            cpc.model = Some((*model).to_string());
            cpc.cpu_id = format!("00000001{stored}0000");
        }
        if self.devices.is_empty() {
            return Err(
                "no device: a CPC needs at least what its system is loaded from, such as \
                 `--tape 180`"
                    .into(),
            );
        }
        let mut volumes = Vec::new();
        for (option, kind, value) in &self.devices {
            add(&mut cpc, &mut volumes, option, *kind, value)
                .map_err(|e| format!("{option} {value}: {e}"))?;
        }
        serials(&volumes)?;
        self.load(&mut cpc, &volumes)?;
        // An IOCDS needs a reader or a tape (ICP300I).
        iocp::add_reader(&mut cpc, Path::new(""))?;
        let units = iocp::control_units(&cpc)?;
        // MVS that is loaded before a client is on its 3270 console ends in
        // the wait 007; the integrated console needs no client.
        let console = cpc.devices.values().any(|d| d.class == Class::Console);
        let waits_for = (self.load_at_power_on && !console)
            .then(|| self.devices.iter().find(|(_, k, _)| *k == Kind::Display))
            .flatten()
            .map(|(_, _, value)| Spec::parse(value).map(|s| s.first))
            .transpose()?;
        Ok(Machine {
            cpc,
            units,
            volumes,
            waits_for,
        })
    }

    /// The load device, and whether it has something to load at power-on.
    fn load(&self, cpc: &mut Cpc, volumes: &[(u16, InitRequest)]) -> Result<(), String> {
        let Some(load) = &self.load else {
            return if self.load_at_power_on {
                Err("--load-at-power-on: from which device? Give it with --load".into())
            } else {
                Ok(())
            };
        };
        let n = device_number(load).map_err(|e| format!("--load: {e}"))?;
        let d = cpc
            .devices
            .get(&n)
            .ok_or_else(|| format!("--load {n:03X}: no such device among the options"))?;
        let empty = match d.class {
            Class::Dasd if volumes.iter().any(|(v, _)| *v == n) => "the disk is new and empty",
            Class::Tape if d.backend.is_none() => "no tape is mounted on it",
            Class::Reader => "the reader is empty",
            Class::Dasd | Class::Tape => "",
            _ => {
                return Err(format!(
                    "--load {n:03X}: a {} cannot load a system: a tape unit, a disk or a card \
                     reader can",
                    d.unit
                ));
            }
        };
        if self.load_at_power_on && !empty.is_empty() {
            return Err(format!(
                "--load-at-power-on: there is nothing to load from {n:03X} ({empty}): leave the \
                 option out, and type `load` when there is"
            ));
        }
        cpc.load = Some(n);
        Ok(())
    }
}

/// An error of the command line, with where the options are explained.
fn wrong(what: String) -> String {
    format!("{what}\nwhat each option is for: ferrite cpc --help")
}

/// The number of `option`, from 1 to `max`, or `default`.
fn in_range(
    option: &str,
    text: Option<&str>,
    default: u32,
    max: u32,
    what: &str,
) -> Result<u32, String> {
    let Some(text) = text else {
        return Ok(default);
    };
    text.parse()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| format!("{option} {text}: a number from 1 to {max} ({what})"))
}

/// The devices of one option put into `cpc`, and the new volume of each disk
/// into `volumes`.
fn add(
    cpc: &mut Cpc,
    volumes: &mut Vec<(u16, InitRequest)>,
    option: &str,
    kind: Kind,
    value: &str,
) -> Result<(), String> {
    let spec = Spec::parse(value)?;
    let ty = match (&spec.ty, kind.default_type()) {
        (Some(ty), _) => ty.as_str(),
        (None, Some(ty)) => ty,
        (None, None) => {
            return Err(format!(
                "of which type? Give it as {option} {:03X}=3350; the types are {}",
                spec.first,
                kind.types()
            ));
        }
    };
    let device = kind
        .device(ty)
        .ok_or_else(|| format!("{ty} is no type of {option}, which has {}", kind.types()))?;
    if kind == Kind::Console
        && (spec.count > 1 || cpc.devices.values().any(|d| d.class == Class::Console))
    {
        return Err(
            "a CPC has one integrated console; more 3215s are for telnet clients: put them into \
             the IOCP source, with the backend telnet in emio.toml"
                .into(),
        );
    }
    // What is in it, as the host side.
    let mut backend = None;
    match (kind, &spec.content) {
        (Kind::Disk, Some(_)) if spec.count > 1 => {
            return Err(
                "one volume serial for several disks: give each disk with its own, or leave it \
                 out"
                .into(),
            );
        }
        (Kind::Disk, _) => {}
        (Kind::Tape, Some(_)) if spec.count > 1 => {
            return Err("one tape for several drives: give the drive with the tape alone".into());
        }
        (Kind::Tape, Some(file)) => backend = Some(tape(file)?),
        (_, Some(_)) => {
            return Err(format!(
                "{option} takes nothing behind a colon: only --disk does, a volume serial, and \
                 --tape, a file"
            ));
        }
        _ => {}
    }
    for number in spec.first..spec.first + spec.count {
        if let Some(other) = cpc.devices.get(&number) {
            return Err(format!(
                "{number:03X} is there already, a {}: a device number is given once",
                other.unit
            ));
        }
        let text = |s: String| Value::Str(s);
        let backend = match kind {
            Kind::Console => Some(vec![("backend", text("integrated".into()))]),
            Kind::Printer => Some(vec![
                ("backend", text("print-file".into())),
                ("path", text(format!("printers/prt{number:03x}.txt"))),
            ]),
            Kind::Punch => Some(vec![
                ("backend", text("punch-file".into())),
                ("path", text(format!("punchcards/pch{number:03x}.txt"))),
            ]),
            Kind::Disk => {
                let fba = ferrite_dasd::fba_type(ty).is_some();
                let volser = match &spec.content {
                    Some(serial) => ferrite_dasd::volume_serial(serial)?,
                    None => format!("VOL{number:03X}"),
                };
                // By the device number too, so that no serial makes a name
                // that Windows keeps for a device.
                let path = format!(
                    "dasd/{number:03x}-{}.{}",
                    volser.to_ascii_lowercase(),
                    if fba { "cfba" } else { "cckd" }
                );
                volumes.push((
                    number,
                    InitRequest {
                        path: PathBuf::from(&path),
                        device: ty.to_string(),
                        size: None,
                        volser: Some(volser),
                        vtoc: None,
                        raw: false,
                        format: None,
                        compress: None,
                    },
                ));
                let name = if fba { "fba" } else { "ckd" };
                Some(vec![("backend", text(name.into())), ("path", text(path))])
            }
            Kind::Tape => backend.clone(),
            Kind::Display | Kind::Reader => None,
        };
        cpc.devices.insert(
            number,
            Device {
                number,
                set: 0,
                unit: device.unit.clone(),
                model: device.model.clone(),
                cu: device.cu,
                block: device.block,
                features: Vec::new(),
                backend,
                withheld: None,
                hardware: Vec::new(),
                origin: Origin {
                    file: PathBuf::new(),
                    line: 0,
                },
                statement: String::new(),
                class: kind.class(),
                group: None,
                control: None,
            },
        );
    }
    Ok(())
}

/// The host side of a tape unit with the tape `file`, from the current
/// directory: without a write ring, as it is the original of an
/// installation.
fn tape(file: &str) -> Result<map::Table, String> {
    let path = Path::new(file);
    let meta = std::fs::metadata(path).map_err(|e| format!("the tape {file}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("the tape {file}: not a file"));
    }
    let path = std::fs::canonicalize(path)
        .map(|p| ferrite_se::config::plain(&p))
        .map_err(|e| format!("the tape {file}: {e}"))?;
    let path = path
        .to_str()
        .ok_or_else(|| format!("the tape {file}: its path is not UTF-8"))?;
    Ok(vec![
        ("backend", Value::Str("tape".into())),
        ("path", Value::Str(path.to_string())),
        ("readonly", Value::Bool(true)),
    ])
}

/// Refuses two volumes of one serial, of which a system takes one.
fn serials(volumes: &[(u16, InitRequest)]) -> Result<(), String> {
    let mut seen: BTreeMap<&str, u16> = BTreeMap::new();
    for (number, v) in volumes {
        let volser = v.volser.as_deref().unwrap_or_default();
        if let Some(other) = seen.insert(volser, *number) {
            return Err(format!(
                "the disks {other:03X} and {number:03X} both have the volume serial {volser}: a \
                 system takes only one of them"
            ));
        }
    }
    Ok(())
}

impl Machine {
    /// The files of the CPC directory, as the import's ([`crate::import`]),
    /// `line` the command line for their comments.
    fn files(&self, line: &str) -> Vec<(String, String)> {
        let cpc = &self.cpc;
        let header = vec![format!("{}, made by ferrite cpc new", cpc.name)];
        let mut of_line = header.clone();
        of_line.push(line.to_string());
        if self.units.iter().any(|u| u.unit == "3274") {
            of_line.push(
                "A 3274 is a D unit here (model 41D). VM/370 CE needs B units, model 21B.".into(),
            );
        }
        let mut emio = format!("# The host side of {}'s devices.\n", cpc.name);
        for d in cpc.devices.values() {
            if let Some(t) = &d.backend {
                emio.push('\n');
                table(&mut emio, &format!("[device.\"{:03X}\"]", d.number), t, "");
            }
        }
        let mut reset = match (cpc.load, cpc.load_at_power_on) {
            (Some(_), true) => {
                "# The load at power-on, by profiles/load/default.toml.\nload = true\n"
            }
            (Some(_), false) => {
                "# No load at power-on: ferrite run waits for the operator's `load`\n\
                 # (profiles/load/default.toml).\nload = false\n"
            }
            (None, _) => {
                "# No load at power-on: the operator's `load` needs a load profile in\n\
                 # profiles/load/.\nload = false\n"
            }
        }
        .to_string();
        if let Some(n) = self.waits_for {
            reset.push_str(&format!(
                "# The load waits until a 3270 client is on this display.\n\
                 load_waits_for = {}\n",
                quoted(&format!("{n:03X}"))
            ));
        }
        let mut files = vec![
            (
                "iocds/A0.iocp".to_string(),
                iocp::source(cpc, &self.units, &header, &cpc.name),
            ),
            ("cpc.toml".to_string(), cpc_toml(cpc, &self.units, &of_line)),
            ("emio.toml".to_string(), emio),
            ("profiles/reset/default.toml".to_string(), reset),
        ];
        if let Some(n) = cpc.load {
            files.push((
                "profiles/load/default.toml".to_string(),
                format!("address = \"{n:03X}\"\n"),
            ));
        }
        files
    }

    /// What is said of the CPC written: its disks, what was chosen, and the
    /// next command, `run` the one that runs it.
    fn ending(&self, run: &str) -> String {
        let mut text = String::new();
        if !self.volumes.is_empty() {
            let all: Vec<String> = self
                .volumes
                .iter()
                .map(|(n, v)| {
                    let volser = v.volser.as_deref().unwrap_or_default();
                    format!("{n:03X} {volser} ({})", v.device)
                })
                .collect();
            text.push_str(&format!("\nnew and empty disks: {}", all.join(", ")));
        }
        // The reader that an IOCDS needs.
        for n in &self.cpc.notes {
            text.push_str(&format!("\n{}", n.text));
        }
        let has = |class| self.cpc.devices.values().any(|d| d.class == class);
        let display = has(Class::Display);
        if !display && !has(Class::Console) {
            text.push_str("\nno console and no display: most systems need one of them");
        }
        text.push_str("\nnext: ");
        // The console is a 3270 where there is no other.
        let client = if display && !has(Class::Console) {
            "connect a 3270 client, "
        } else {
            ""
        };
        let Some(n) = self.cpc.load else {
            let example = self
                .cpc
                .devices
                .values()
                .filter(|d| matches!(d.class, Class::Tape | Class::Dasd | Class::Reader))
                .min_by_key(|d| (d.class != Class::Tape, d.class != Class::Dasd, d.number))
                .map_or(0x180, |d| d.number);
            text.push_str(&format!(
                "make the file profiles/load/default.toml in the CPC directory, with a line such \
                 as `address = \"{example:03X}\"` that names the device to load from; then {run}, \
                 {client}and `load` at its prompt"
            ));
            return text;
        };
        if let Some(d) = self.waits_for {
            text.push_str(&format!(
                "{run}, and connect a 3270 client to the display {d:03X}: then the system loads \
                 from {n:03X} (load_waits_for in profiles/reset/default.toml names the display)"
            ));
        } else if self.cpc.load_at_power_on {
            text.push_str(&format!("{run}, which loads from {n:03X}"));
        } else {
            let d = &self.cpc.devices[&n];
            let before = match d.class {
                Class::Tape if d.backend.is_none() => {
                    format!("`mount {n:03X} <file> ro` with the tape to load from, ")
                }
                Class::Reader => format!("`mount {n:03X} <file>` with the deck to load from, "),
                _ => String::new(),
            };
            text.push_str(&format!("{run}, {client}{before}and `load` at its prompt"));
            if d.class == Class::Dasd {
                text.push_str(&format!(
                    "; the disk {n:03X} is still empty, so put a system on it first"
                ));
            }
        }
        text
    }
}

/// `ferrite cpc new` with the hardware of `options`, for the request `req`;
/// `line` is the command line as it was typed.
pub fn new(options: &Options, req: &NewRequest, line: &str) -> Result<ExitCode, String> {
    let machine = options
        .machine(&req.name)
        .map_err(|e| format!("{e}; no CPC is written"))?;
    let mut directories: BTreeSet<String> = machine.cpc.output_directories();
    if !machine.volumes.is_empty() {
        directories.insert("dasd".into());
    }
    let parts = Parts {
        files: machine.files(line),
        directories: directories.into_iter().collect(),
        volumes: machine.volumes.iter().map(|(_, v)| v.clone()).collect(),
    };
    let (dir, outside) = new_of_parts(parts, req, &mut |m| eprintln!("{m}"))?;
    let dir = full(&dir);
    eprintln!(
        "{}",
        Message::info(
            number::RECIPE_WRITTEN,
            format!(
                "CPC {} in {}, of the hardware given, without a system: {} device{} in the IOCP; \
                 IOCDS A0 built{outside}{}",
                req.name,
                dir.display(),
                machine.cpc.devices.len(),
                if machine.cpc.devices.len() == 1 {
                    ""
                } else {
                    "s"
                },
                machine.ending(&run_command(&dir))
            )
        )
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(line: &[&str]) -> Options {
        let args: Vec<String> = line.iter().map(|a| a.to_string()).collect();
        let mut it = args.iter();
        let mut options = Options::default();
        while let Some(a) = it.next() {
            assert!(options.take(a, &mut it).unwrap(), "{a}");
        }
        options
    }

    fn machine(line: &[&str]) -> Result<Machine, String> {
        options(line).machine("TEST")
    }

    fn spec(first: u16, count: u16, ty: Option<&str>, content: Option<&str>) -> Spec {
        Spec {
            first,
            count,
            ty: ty.map(String::from),
            content: content.map(String::from),
        }
    }

    #[test]
    fn a_device_is_taken_apart() {
        for (text, is) in [
            ("00c", spec(0x00C, 1, None, None)),
            ("0C0,8", spec(0x0C0, 8, None, None)),
            ("400,256=3278-4", spec(0x400, 256, Some("3278-4"), None)),
            (
                "150=3380-k:Work01",
                spec(0x150, 1, Some("3380-K"), Some("Work01")),
            ),
            // A path has every other sign too.
            (
                r"180:C:\t\a=1,2.aws",
                spec(0x180, 1, None, Some(r"C:\t\a=1,2.aws")),
            ),
            (
                "180=3420:/t/a:b",
                spec(0x180, 1, Some("3420"), Some("/t/a:b")),
            ),
        ] {
            assert_eq!(Spec::parse(text), Ok(is), "{text}");
        }
        for (text, why) in [
            ("", "no device number"),
            ("0180", "no device number"),
            ("18", "no device number"),
            ("+18", "no device number"),
            ("0C0.8", "with their count, as 0C0,8"),
            ("0C0-0C7", "with their count, as 0C0,8"),
            ("0C0,0", "no count of devices"),
            ("0C0,", "no count of devices"),
            ("0C0,+8", "no count of devices"),
            ("0C0,257", "no count of devices"),
            ("0F9,8", "beyond 0FF, the last device of the channel"),
            ("150=", "no type behind the ="),
            ("150=3350:", "nothing behind the colon"),
        ] {
            let e = Spec::parse(text).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
    }

    /// GA22-7000-10 p. 10-49.
    #[test]
    fn the_model_number_of_store_cpu_id() {
        for (model, id) in [
            ("3145", "0000000101450000"),
            ("3158", "0000000101580000"),
            ("3033", "0000000130330000"),
        ] {
            let m = machine(&["--model", model, "--tape", "180"]).unwrap();
            assert_eq!(m.cpc.cpu_id, id);
            assert_eq!(m.cpc.model.as_deref(), Some(model));
        }
        let m = machine(&["--tape", "180"]).unwrap();
        assert_eq!((m.cpc.cpu_id.as_str(), m.cpc.model), (CPU_ID, None));
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let tape = ["--tape", "180"];
        for (line, why) in [
            (&["--storage", "16"][..], "no device"),
            (&["--storage", "65"], "1 to 64 (MiB)"),
            (&["--storage", "0"], "1 to 64 (MiB)"),
            (&["--cpus", "1000"], "(CPUs)"),
            (&["--model", "158"], "3158"),
            (
                &["--tape", "180"],
                "--tape 180: 180 is there already, a 3420",
            ),
            (
                &["--display", "17F", "--disk", "17C,8=3350"],
                "17F is there already, a 3278",
            ),
            (&["--disk", "150"], "of which type?"),
            (&["--disk", "150=3420"], "3420 is no type of --disk"),
            (&["--disk", "150=3350:TOOLONG"], "volume serial"),
            (
                &["--disk", "150,2=3350:WORK01"],
                "one volume serial for several disks",
            ),
            (
                &["--disk", "150=3350:work01", "--disk", "151=3350:WORK01"],
                "the disks 150 and 151 both have the volume serial WORK01",
            ),
            // Against the serial that another gets without one.
            (
                &["--disk", "150=3350:vol151", "--disk", "151=3350"],
                "the disks 150 and 151 both have the volume serial VOL151",
            ),
            (&["--tape", "181:not/there.aws"], "the tape not/there.aws: "),
            (&["--tape", "181,2:a.aws"], "one tape for several drives"),
            (&["--tape", "181:."], "not a file"),
            (
                &["--reader", "00C:deck"],
                "--reader takes nothing behind a colon",
            ),
            (&["--display", "0C0=3279"], "3279 is no type of --display"),
            (
                &["--display", "0C0=3278-6"],
                "3278-6 is no type of --display",
            ),
            (
                &["--console", "009", "--console", "01F"],
                "one integrated console",
            ),
            (&["--console", "009,2"], "one integrated console"),
            (&["--load", "190"], "--load 190: no such device"),
            (&["--printer", "00E", "--load", "00E"], "a 1403 cannot load"),
            (&["--load-at-power-on"], "Give it with --load"),
            (
                &["--load", "180", "--load-at-power-on"],
                "no tape is mounted on it",
            ),
            (
                &["--reader", "00C", "--load", "00C", "--load-at-power-on"],
                "the reader is empty",
            ),
            (
                &["--disk", "150=3350", "--load", "150", "--load-at-power-on"],
                "the disk is new and empty",
            ),
        ] {
            let all = match line {
                ["--storage", "16"] => line.to_vec(),
                _ => [&tape[..], line].concat(),
            };
            let e = machine(&all).expect_err(&line.join(" "));
            assert!(e.contains(why), "{line:?}: {e}");
        }
    }

    /// A channel path takes sixteen control units (ICP307I): for the
    /// seventeenth block of disks the control units grow, as in the import.
    #[test]
    fn no_more_than_sixteen_control_units_on_a_channel() {
        let disks: Vec<String> = (0..17u16)
            .map(|i| format!("{:03X}=3350", 0x100 + i % 16 * 16 + i / 16 * 8))
            .collect();
        let of = |n: usize| {
            let line: Vec<&str> = disks[..n].iter().flat_map(|d| ["--disk", d]).collect();
            let units = machine(&line).unwrap().units;
            units.iter().filter(|u| u.chpid == 1).count()
        };
        assert_eq!((of(16), of(17)), (16, 16));
    }

    #[test]
    fn each_3203_has_a_control_unit_of_its_own() {
        let of = |ty: &str| {
            let printers = format!("00E,2={ty}");
            let units = machine(&["--tape", "180", "--printer", &printers])
                .unwrap()
                .units;
            units.iter().filter(|u| u.chpid == 0).count()
        };
        assert_eq!((of("3203"), of("3211"), of("1403")), (2, 1, 1));
    }

    #[test]
    fn what_the_load_waits_for() {
        let tape = std::env::temp_dir().join(format!("ferrite-hardware-{}", std::process::id()));
        std::fs::write(&tape, "a tape").unwrap();
        let of = format!("180:{}", tape.display());
        let line = ["--tape", &of, "--load", "180", "--load-at-power-on"];
        let waits = |more: &[&str]| machine(&[more, &line].concat()).unwrap().waits_for;
        // The display given first, whatever its number.
        assert_eq!(
            waits(&["--display", "0C0,2", "--display", "010"]),
            Some(0x0C0)
        );
        // The integrated console needs no client, and no display no wait.
        assert_eq!(waits(&["--display", "0C0", "--console", "009"]), None);
        assert_eq!(waits(&[]), None);
        // Nor does a load by the operator.
        let m = machine(&["--display", "0C0", "--tape", &of, "--load", "180"]).unwrap();
        assert_eq!(m.waits_for, None);
        let _ = std::fs::remove_file(&tape);
    }
}
