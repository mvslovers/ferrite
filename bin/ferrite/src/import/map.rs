//! The statements of a Hercules configuration mapped to a CPC of
//! Ferrite: the CPU statements to `cpc.toml`, each device statement
//! to devices of the IOCP with their host side in `emio.toml` and their
//! hardware in `cpc.toml`, and a note for what is not mapped. The device
//! types, backends and keys are those of `docs/reference/devices.md` and
//! `configuration.md`; the arguments of the statements are those of
//! Hercules' user documentation (`hercconf.html`, its device statements
//! and system parameters), CTCT and TCPNJE as `configuration.md` gives
//! them (D76, D78).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ferrite_devices::dasd::{
    Geometry, IBM_2314, IBM_3330, IBM_3330_11, IBM_3340_35, IBM_3350, IBM_3375, IBM_3380, IBM_3390,
    MODELS_3340, MODELS_3375, MODELS_3380, MODELS_3390, model_of,
};
use ferrite_devices::fba::{self, Model as FbaModel};
use ferrite_host::listen::{self, LOCALHOST, is_localhost, is_part_of_localhost};
use ferrite_media::fba::FbaImage;

use super::hercules::{self, Origin, Statement, device_numbers, device_symbols};

/// What a note says, each with its message (`docs/messages.md`, 06).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// FE0602W: a statement or argument that is not mapped.
    NotMapped,
    /// FE0603I: a statement or argument without effect on the machine
    /// (Hercules' panel, logging, tuning), not mapped.
    NoEffect,
    /// FE0604W: a device of a type Ferrite does not model.
    NotModelled,
    /// FE0605W: a device whose host side Ferrite does not take (yet).
    NoHostSide,
    /// FE0606W: a value mapped otherwise than the configuration has it.
    Changed,
    /// FE0607W: a port taken.
    PortTaken,
    /// FE0608W: a file of the configuration that is not there or not
    /// usable.
    NoFile,
    /// FE0609I: a choice of the import that the configuration does not
    /// settle.
    Choice,
}

/// A note of the import: what, where, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// What the note says.
    pub kind: Kind,
    /// The statement, if the note is of one.
    pub origin: Option<Origin>,
    /// The statement's text.
    pub statement: String,
    /// What is not as configured, and why.
    pub text: String,
}

/// A value of TOML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// A string.
    Str(String),
    /// An integer.
    Int(i64),
    /// A boolean.
    Bool(bool),
    /// A list of strings.
    Strs(Vec<String>),
}

/// Keys and values of a TOML table, in order.
pub type Table = Vec<(&'static str, Value)>;

/// A device of the CPC.
#[derive(Clone, Debug)]
pub struct Device {
    /// The device number.
    pub number: u16,
    /// The channel set.
    pub set: u8,
    /// The IOCP's UNIT.
    pub unit: String,
    /// The IOCP's MODEL.
    pub model: Option<String>,
    /// The UNIT of its control unit.
    pub cu: &'static str,
    /// Devices in an aligned block of this many unit addresses may share
    /// a control unit.
    pub block: u16,
    /// The special features its control unit needs.
    pub features: Vec<&'static str>,
    /// Its entry in `emio.toml`, the backend first.
    pub backend: Option<Table>,
    /// The entry it would have, written commented out: what Ferrite cannot
    /// take yet, for the user to make usable.
    pub withheld: Option<Table>,
    /// Its hardware in `cpc.toml` (`[device."nnn"]`).
    pub hardware: Table,
    /// The statement it is of.
    pub origin: Origin,
    /// The statement's text.
    pub statement: String,
    /// Its class.
    pub class: Class,
    /// A 3270's group name, upper case.
    pub group: Option<String>,
    /// A 2703 line's terminal control.
    pub control: Option<&'static str>,
}

/// What kind of device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A 3270 display.
    Display,
    /// A printer, punch or 3287.
    Output,
    /// A card reader.
    Reader,
    /// A disk.
    Dasd,
    /// A tape unit.
    Tape,
    /// A console printer-keyboard.
    Console,
    /// A channel-to-channel adapter of a kind.
    Ctc,
    /// A 2703 line.
    Line,
    /// A device Ferrite does not model.
    Other,
}

/// The options of the import.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The directory Hercules runs in, from which relative paths are
    /// resolved; else guessed.
    pub base: Option<PathBuf>,
    /// The CPC's name.
    pub name: String,
    /// The device to load from (IPL), hexadecimal.
    pub load: Option<String>,
    /// Whether the CPC loads at power-on (D153 Q1); else `ferrite run`
    /// waits for the operator's `load`, as Hercules waits for `ipl`.
    pub load_at_power_on: bool,
    /// Hercules' run-command file (`hercules -r`, D153 Q2).
    pub rc: Option<PathBuf>,
    /// Whether to try the ports on this host; not where they are moved
    /// (D251 Q8).
    pub try_ports: bool,
}

/// A network of CTCI devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    /// Its name in `emio.toml`.
    pub name: String,
    /// The guest's address.
    pub guest: String,
    /// The host's address as the guest sees it.
    pub host: String,
}

/// The CPC the import makes.
#[derive(Clone, Debug, Default)]
pub struct Cpc {
    /// The name.
    pub name: String,
    /// The model, CPUMODEL.
    pub model: Option<String>,
    /// Main storage in MiB.
    pub storage: u32,
    /// The CPUs.
    pub cpus: u16,
    /// The CPU identification, 16 hexadecimal digits.
    pub cpu_id: String,
    /// The facilities installed.
    pub facilities: Vec<String>,
    /// The TN3270 server's port and address, if the configuration gives
    /// them.
    pub tn3270: (Option<u16>, Option<String>),
    /// `[diag8] shell`.
    pub shell: bool,
    /// `[device-server]`'s port: the configuration's `SHRDPORT` (D135).
    pub device_server: Option<u16>,
    /// The devices, by number.
    pub devices: BTreeMap<u16, Device>,
    /// The networks of CTCI devices.
    pub networks: Vec<Network>,
    /// The device to load from.
    pub load: Option<u16>,
    /// The load from [`Self::load`] fails as the configuration stands
    /// (told by FE0606W): no such device, one that no load is from, one
    /// that is not attached, or one outside channel set 0.
    pub load_fails: bool,
    /// The load clears the configuration first (`IPLC`, D160).
    pub load_clear: bool,
    /// The CPC loads at power-on (D153 Q1).
    pub load_at_power_on: bool,
    /// The notes.
    pub notes: Vec<Note>,
    /// The directory of relative paths.
    pub base: PathBuf,
    /// The files read.
    pub files: Vec<PathBuf>,
}

impl Cpc {
    /// The directories the output files go to in the CPC directory.
    pub fn output_directories(&self) -> BTreeSet<String> {
        self.devices
            .values()
            .filter_map(|d| d.backend.as_ref().or(d.withheld.as_ref()))
            .filter(|t| {
                t.iter().any(|(k, v)| {
                    *k == "backend"
                        && matches!(v, Value::Str(b) if b == "print-file" || b == "punch-file")
                })
            })
            .filter_map(|t| {
                t.iter().find_map(|(k, v)| match (k, v) {
                    (&"path", Value::Str(p)) => Path::new(p)
                        .parent()
                        .map(|d| d.to_string_lossy().to_string()),
                    _ => None,
                })
            })
            .filter(|d| !d.is_empty())
            .collect()
    }
}

/// A string value.
fn vs(v: impl Into<String>) -> Value {
    Value::Str(v.into())
}

/// The not-modelled types: the IOCP's UNIT of the device and of its
/// control unit, and why (an issue, or none planned). The 3480 is mapped
/// in [`Mapper::tape`] since D136.
fn not_modelled(ty: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match ty {
        "3705" => ("3705", "3705", "and none is planned"),
        "2305" => ("2305", "2835", "not yet"),
        "2311" => ("2311", "2841", "not yet"),
        "9345" => ("9345", "9343", "not yet"),
        "3422" => ("3422", "3422", "not yet"),
        "3430" => ("3430", "3430", "not yet"),
        "3490" => ("3490", "3490", "not yet"),
        "3590" => ("3590", "3590", "not yet"),
        "9347" => ("9347", "9347", "not yet"),
        "8809" => ("8809", "8809", "not yet"),
        "1442" => ("1442", "1442", "not yet"),
        _ => return None,
    })
}

/// The unit and control unit of a console printer-keyboard: the 1052 or
/// the 3215 (D162).
fn console_unit(unit: &str) -> &'static str {
    if unit == "1052" { "1052" } else { "3215" }
}

/// Hercules' own devices, which no IOCP of an IBM machine has.
fn hercules_only(ty: &str) -> bool {
    matches!(
        ty,
        "SYSG"
            | "LCS"
            | "QETH"
            | "OSA"
            | "OSD"
            | "PTP"
            | "ZFCP"
            | "TLNT"
            | "TCPH"
            | "UDPH"
            | "HCHAN"
    )
}

/// The DASD Ferrite models: its geometry and storage control.
pub(crate) fn dasd_type(ty: &str) -> Option<(Geometry, &'static str)> {
    Some(match ty {
        "2314" => (IBM_2314, "2314"),
        "3330" => (IBM_3330, "3830"),
        // The 3340 on the 3830 model 2, as TK4-'s page volumes run (D132;
        // a 3340 on a 3880 by cu=); the model by the image's size.
        "3340" => (IBM_3340_35, "3830"),
        "3350" => (IBM_3350, "3880"),
        // The 3375 on the 3880 only (D134).
        "3375" => (IBM_3375, "3880"),
        "3380" => (IBM_3380, "3880"),
        "3390" => (IBM_3390, "3990"),
        _ => return None,
    })
}

/// Hercules' storage control of a CKD drive whose statement has no cu=
/// (its documentation's table of defaults, as Hercules 4.9.1.0 attaches
/// them, H222).
fn hercules_cu(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "2314" => "2314",
        "3330" | "3340" | "3350" => "3830",
        "3375" | "3380" => "3880",
        "3390" => "2107",
        _ => return None,
    })
}

/// The cylinders of the largest 3380 model A: a 3380 image with more is
/// a model E or K, on a 3990 (D131).
const A_3380: u32 = 887;

/// Hercules' version code, its default for CPUVERID: no IBM value, by
/// which a program may take the machine for Hercules (D208).
const HERCULES_VERSION: &str = "FD";
/// The version code the import writes in its place (D208 Q1), as a real
/// processor that is not a virtual machine has it.
const VERSION: &str = "00";
/// Why (D208 Q1).
const NOT_HERCULES: &str = "FD is Hercules' own; Ferrite is not Hercules";

/// A port as an integer of 1 to 65535.
fn port(v: &str) -> Option<u16> {
    v.parse::<u16>().ok().filter(|p| *p > 0)
}

/// An address to bind to: `*` as all of the host's addresses, another as
/// it is, `localhost` too, which is 127.0.0.1 and ::1 (D257).
fn bind_address(host: &str) -> String {
    match host {
        "*" => "0.0.0.0".into(),
        h => h.into(),
    }
}

/// Whether listeners on one port of `a` and `b` are in each other's way.
/// `0.0.0.0` is every IPv4 address, `::` every address: most hosts give it
/// IPv4 as well. An IPv4 address written as an IPv6 one, `::ffff:127.0.0.1`,
/// is that IPv4 address (RFC 4291, 2.5.5.2).
fn overlap(a: &str, b: &str) -> bool {
    let ip = |a: &str| Some(a.parse::<std::net::IpAddr>().ok()?.to_canonical());
    let within = |a: &str, b: &str| match ip(a) {
        Some(every) if every.is_unspecified() => {
            every.is_ipv6() || !ip(b).is_some_and(|b| b.is_ipv6())
        }
        // An IPv6 address has several spellings.
        Some(one) => ip(b) == Some(one),
        None => is_localhost(a) && ip(b).is_some_and(|b| is_part_of_localhost(&b.to_string())),
    };
    a.eq_ignore_ascii_case(b) || within(a, b) || within(b, a)
}

/// What [`Mapper::listeners`] calls the telnet lines.
const TELNET_LINES: &str = "the telnet lines";

/// Whether `v` is an IPv4 address.
fn ipv4(v: &str) -> bool {
    v.parse::<std::net::Ipv4Addr>().is_ok()
}

/// Whether the offset `v` of TZOFFSET, YROFFSET or SYSEPOCH is none:
/// absent, or zero with or without a sign.
fn zero_offset(v: &str) -> bool {
    v.trim_start_matches(['+', '-'])
        .trim_start_matches('0')
        .is_empty()
}

/// The state of the mapping.
struct Mapper<'a> {
    base: PathBuf,
    options: &'a Options,
    cpc: Cpc,
    notes: Vec<Note>,
    /// The values of the CPU statements.
    serial: Option<String>,
    cpu_model: Option<String>,
    version: Option<String>,
    numcpu: Option<(u16, Origin, String)>,
    maxcpu: Option<(u16, Origin, String)>,
    facilities: Vec<String>,
    tcpip: bool,
    tcpip_problem_state: Option<(Origin, String)>,
    diag8: bool,
    shell: Option<(Origin, String)>,
    /// The last IPL or IPLC of the run-command file.
    ipl: Option<Statement>,
    /// The integrated console.
    integrated: Option<u16>,
    /// The configuration's architecture is S/370 (or not given).
    s370: bool,
    /// The names of the output files in the CPC directory.
    outputs: BTreeSet<String>,
    /// Output files that Hercules empties at the start.
    emptied: bool,
    /// The files the disks attached so far open, as `ferrite run` will
    /// (D133, N57).
    disks: crate::DiskFiles,
}

/// Maps the configuration `path` to a CPC.
pub fn import(path: &Path, options: &Options, env: &dyn Fn(&str) -> Option<String>) -> Cpc {
    let base = options
        .base
        .clone()
        .unwrap_or_else(|| guess_base(path, env));
    // Absolute, so that what is written from it (the shadow files' template)
    // does not depend on the directory the import was run in: `ferrite run`
    // takes a relative path from the CPC directory.
    let base = std::path::absolute(&base).unwrap_or(base);
    let configuration = hercules::read(path, &base, env);
    let mut m = Mapper {
        base: base.clone(),
        options,
        cpc: Cpc {
            name: options.name.clone(),
            storage: 2,
            cpus: 1,
            base,
            files: configuration.files.clone(),
            ..Cpc::default()
        },
        notes: Vec::new(),
        serial: None,
        cpu_model: None,
        version: None,
        numcpu: None,
        maxcpu: None,
        facilities: Vec::new(),
        tcpip: false,
        tcpip_problem_state: None,
        diag8: false,
        shell: None,
        ipl: None,
        integrated: None,
        s370: true,
        outputs: BTreeSet::new(),
        emptied: false,
        disks: crate::DiskFiles::default(),
    };
    for p in &configuration.problems {
        m.notes.push(Note {
            kind: Kind::NoFile,
            origin: p.origin.clone(),
            statement: String::new(),
            text: p.text.clone(),
        });
    }
    for s in &configuration.statements {
        m.statement(s);
    }
    // The run-command file's commands, as Hercules gives them after the
    // configuration (D153 Q2).
    let mut order = configuration.order.clone();
    if let Some(rc) = &options.rc {
        match hercules::commands(rc, &configuration.symbols, env) {
            Ok(commands) => {
                for c in &commands {
                    order.push(c.origin.clone());
                    m.command(c);
                }
            }
            Err(e) => m.general(Kind::NoFile, format!("--rc {e}")),
        }
    }
    m.finish();
    let mut cpc = m.cpc;
    // Each note once, in the order of the statements, those of the whole
    // configuration after them.
    let mut seen = Vec::new();
    for n in m.notes {
        if !seen.contains(&n) {
            seen.push(n);
        }
    }
    let order = |o: &Option<Origin>| {
        o.as_ref()
            .and_then(|o| order.iter().position(|x| x == o))
            .unwrap_or(usize::MAX)
    };
    seen.sort_by_key(|n| order(&n.origin));
    cpc.notes = seen;
    cpc
}

/// The directory Hercules runs in, as far as the configuration shows it:
/// of the configuration's directory and the one above it, the one from
/// which more of the files it names are found (an INCLUDE, a device's
/// file), the configuration's on a tie.
pub fn guess_base(path: &Path, env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut candidates = vec![dir.clone()];
    if let Some(up) = dir.parent().filter(|u| !u.as_os_str().is_empty()) {
        candidates.push(up.to_path_buf());
    } else if dir == Path::new(".") {
        candidates.push(PathBuf::from(".."));
    }
    let score = |base: &Path| {
        let c = hercules::read(path, base, env);
        let mut found = c.files.len();
        for s in &c.statements {
            if device_numbers(&s.words[0]).is_some()
                && let Some(file) = s.words.get(2)
                && (file.contains('/') || file.contains('.'))
                && !file.contains(':')
                && hercules::resolve(file, base, None).is_some()
            {
                found += 1;
            }
        }
        found
    };
    let mut best = (score(&dir), dir.clone());
    for c in candidates.into_iter().skip(1) {
        let n = score(&c);
        if n > best.0 {
            best = (n, c);
        }
    }
    best.1
}

impl Mapper<'_> {
    fn note(&mut self, kind: Kind, s: &Statement, text: impl Into<String>) {
        self.notes.push(Note {
            kind,
            origin: Some(s.origin.clone()),
            statement: s.text.clone(),
            text: text.into(),
        });
    }

    fn general(&mut self, kind: Kind, text: impl Into<String>) {
        self.notes.push(Note {
            kind,
            origin: None,
            statement: String::new(),
            text: text.into(),
        });
    }

    /// A command of the run-command file (D153 Q2): `facility` as the
    /// configuration's statement, `ipl` and `iplc` the load device and a
    /// load at power-on; the others are told, not run.
    fn command(&mut self, s: &Statement) {
        match s.words[0].to_ascii_uppercase().as_str() {
            "FACILITY" => self.facility(s),
            "IPL" | "IPLC" => {
                if s.words.len() < 2 {
                    return self.note(Kind::NotMapped, s, "no device to load from");
                }
                if let Some(rest) = s.words.get(2) {
                    self.note(
                        Kind::NotMapped,
                        s,
                        format!(
                            "{rest}: Ferrite's load profiles have no load parameter; the load \
                             from {} is taken",
                            s.words[1]
                        ),
                    );
                }
                self.ipl = Some(s.clone());
            }
            "PAUSE" => self.note(
                Kind::NoEffect,
                s,
                "a pause of the run-command file: Ferrite runs none",
            ),
            _ => self.note(
                Kind::NotMapped,
                s,
                "a command of Hercules' console: not run; of the run-command file the import \
                 maps facility and ipl",
            ),
        }
    }

    fn statement(&mut self, s: &Statement) {
        let w = &s.words;
        if let Some((set, numbers)) = device_numbers(&w[0]) {
            return self.devices(s, set, &numbers, &w[1..]);
        }
        let key = w[0].to_ascii_uppercase();
        if key == "ATTACH"
            && let Some(first) = w.get(1)
            && let Some((set, numbers)) = device_numbers(first)
        {
            return self.devices(s, set, &numbers, &w[2..]);
        }
        let arg = |i: usize| w.get(i).map(String::as_str).unwrap_or("");
        let upper = |i: usize| arg(i).to_ascii_uppercase();
        match key.as_str() {
            // Hercules' names of S/370, in any case: S/370, S370 and 370
            // (black-box probe of 4.9.1, its message HHC02204I "set
            // to S/370" for each).
            "ARCHMODE" | "ARCHLVL" => match upper(1).as_str() {
                "S/370" | "S370" | "370" => self.s370 = true,
                a => {
                    self.s370 = false;
                    self.note(
                        Kind::Changed,
                        s,
                        format!("Ferrite is a System/370: the CPC is one, not {a}"),
                    )
                }
            },
            "CPUSERIAL" => self.hex_value(s, arg(1), 6, "CPUSERIAL", |m, v| m.serial = Some(v)),
            "CPUMODEL" => self.hex_value(s, arg(1), 4, "CPUMODEL", |m, v| m.cpu_model = Some(v)),
            "CPUVERID" => {
                self.hex_value(s, arg(1), 2, "CPUVERID", |m, v| m.version = Some(v));
                // X'FD' is no IBM version code: Hercules' own, by which a
                // program may take it for Hercules and use Hercules'
                // interfaces, which Ferrite does not have (D208 Q1). Every
                // other value is kept, X'FF' (VM's) included.
                if self.version.as_deref() == Some(HERCULES_VERSION) {
                    self.version = Some(VERSION.into());
                    self.note(
                        Kind::Choice,
                        s,
                        format!("CPUVERID {HERCULES_VERSION} -> {VERSION}: {NOT_HERCULES}"),
                    );
                }
                if w.len() > 2 {
                    self.note(Kind::NoEffect, s, "FORCE: for z/Architecture only");
                }
            }
            "MAINSIZE" => self.mainsize(s, arg(1)),
            "XPNDSIZE" => {
                if !arg(1).trim_start_matches('0').is_empty() {
                    self.note(
                        Kind::NotMapped,
                        s,
                        "expanded storage: Ferrite's S/370 has none",
                    );
                }
            }
            "NUMCPU" | "MAXCPU" => match arg(1).parse::<u16>() {
                Ok(n) if n >= 1 => {
                    let v = Some((n, s.origin.clone(), s.text.clone()));
                    if key == "NUMCPU" {
                        self.numcpu = v;
                    } else {
                        self.maxcpu = v;
                    }
                }
                _ => self.note(Kind::NotMapped, s, "not a number of CPUs"),
            },
            "ECPSVM" => self.ecpsvm(s),
            "FACILITY" => self.facility(s),
            "DIAG8CMD" => match upper(1).as_str() {
                "ENABLE" => {
                    self.diag8 = true;
                    if upper(2) == "NOECHO" {
                        self.note(
                            Kind::Changed,
                            s,
                            "NOECHO: Ferrite shows each command a program gives (FE0309I)",
                        );
                    }
                }
                "DISABLE" => self.diag8 = false,
                _ => self.note(Kind::NotMapped, s, "not ENABLE or DISABLE"),
            },
            "SHCMDOPT" => match (upper(1).as_str(), upper(2).as_str()) {
                ("ENABLE", "DIAG8") => self.shell = Some((s.origin.clone(), s.text.clone())),
                ("DISABLE", _) => self.shell = None,
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    "Ferrite's `sh` is allowed at the console and through DIAGNOSE X'008' \
                     together ([diag8] shell), not at the console alone",
                ),
            },
            "CNSLPORT" => {
                let v = arg(1);
                let (host, p) = match v.rsplit_once(':') {
                    Some((h, p)) => (Some(h), p),
                    None => (None, v),
                };
                match port(p) {
                    Some(p) => {
                        self.cpc.tn3270 = (Some(p), host.map(bind_address));
                    }
                    None => self.note(Kind::NotMapped, s, "not a port"),
                }
            }
            "LOADPARM" => self.note(
                Kind::NotMapped,
                s,
                "Ferrite's load profiles have no load parameter",
            ),
            "SHRDPORT" => self.shrdport(s),
            // A zero offset and the epoch of 1900 are what Ferrite's TOD
            // clock has. SYSEPOCH's optional second operand is a year
            // offset, as YROFFSET's (hercconf.html, SYSEPOCH).
            "TZOFFSET" | "YROFFSET" if zero_offset(arg(1)) => self.note(
                Kind::NoEffect,
                s,
                "no offset: Ferrite's TOD clock is the host's time",
            ),
            "SYSEPOCH" if arg(1) == "1900" && zero_offset(arg(2)) => self.note(
                Kind::NoEffect,
                s,
                "the epoch of 1900: Ferrite's TOD clock has it",
            ),
            "TZOFFSET" | "YROFFSET" | "SYSEPOCH" => self.note(
                Kind::NotMapped,
                s,
                "Ferrite's TOD clock is the host's time, with no offset",
            ),
            "CODEPAGE" => self.note(
                Kind::NotMapped,
                s,
                "Ferrite translates between ASCII and EBCDIC by its own table",
            ),
            "LDMOD" => self.note(
                Kind::NotMapped,
                s,
                "Hercules' loadable modules: in Ferrite, what they add is a facility, if it has it",
            ),
            "HTTP"
            | "HTTPPORT"
            | "HTTPROOT"
            | "PANOPT"
            | "PANRATE"
            | "PANTITLE"
            | "OSTAILOR"
            | "MSGLEVEL"
            | "MSGHLD"
            | "LOGOPT"
            | "TIMERINT"
            | "DEVTMAX"
            | "CCKD"
            | "CONKPALV"
            | "MODPATH"
            | "HERCPRIO"
            | "TODPRIO"
            | "DEVPRIO"
            | "CPUPRIO"
            | "HERCLOGO"
            | "LOGO"
            | "REXX"
            | "CMDSEP"
            | "CMDLEVEL"
            | "HMCWDT"
            | "NETDEV"
            | "SYSGPORT"
            | "WSCNSLPORT"
            | "MOUNTED_TAPE_REINIT"
            | "AUTOINIT"
            | "SCSIMOUNT" => self.note(
                Kind::NoEffect,
                s,
                "a setting of Hercules itself, such as its panel, logging or tuning: nothing to take over",
            ),
            _ => self.note(
                Kind::NotMapped,
                s,
                "no setting of Ferrite's for this statement",
            ),
        }
    }

    fn hex_value(
        &mut self,
        s: &Statement,
        v: &str,
        digits: usize,
        what: &str,
        set: impl FnOnce(&mut Self, String),
    ) {
        if !v.is_empty() && v.len() <= digits && v.chars().all(|c| c.is_ascii_hexdigit()) {
            set(self, format!("{:0>digits$}", v.to_ascii_uppercase()));
        } else {
            self.note(
                Kind::NotMapped,
                s,
                format!("{what}: not {digits} hexadecimal digits"),
            );
        }
    }

    fn mainsize(&mut self, s: &Statement, v: &str) {
        let (digits, unit) = match v.find(|c: char| !c.is_ascii_digit()) {
            Some(i) => (&v[..i], v[i..].to_ascii_uppercase()),
            None => (v, "M".to_string()),
        };
        let Ok(n) = digits.parse::<u64>() else {
            return self.note(Kind::NotMapped, s, "not a storage size");
        };
        let shift = match unit.as_str() {
            "K" => 10,
            "M" | "" => 20,
            "G" => 30,
            "T" => 40,
            "P" => 50,
            "E" => 60,
            _ => return self.note(Kind::NotMapped, s, "not a storage size"),
        };
        let bytes = u128::from(n) << shift;
        let mib = bytes.div_ceil(1 << 20).max(1);
        // 64 MiB with extended real addressing, a standard facility
        // (GA22-7000-10, p. 1-2; SA22-7121-6, p. 7-18; D137).
        if mib > 64 {
            self.note(
                Kind::Changed,
                s,
                format!("{mib} MiB: Ferrite's S/370 has 64 MiB at most, so 64"),
            );
            self.cpc.storage = 64;
        } else {
            if bytes % (1 << 20) != 0 {
                self.note(Kind::Changed, s, format!("storage in whole MiB: {mib}"));
            }
            self.cpc.storage = mib as u32;
        }
    }

    /// A drive of another CPC's device server, `host[:port[:devnum]]`
    /// (Hercules' shared devices): the backend ckd-remote with the server
    /// `host:port` (3990 if not given) and the drive's device number there
    /// (this one's if not given), D135 Q7. The CPC reads the drive's type
    /// and geometry from the server at its power-on reset. A 3380 without
    /// cu= is on a 3990: its model is the server's image, which the import
    /// does not see, and the 3990 attaches every 3380 model, the 3880 the
    /// model A only (D131).
    fn remote_dasd(
        &mut self,
        s: &Statement,
        number: u16,
        ty: &str,
        cu_given: bool,
        file: &str,
        options: bool,
    ) {
        if self.remote(s, number, "ckd-remote", file).is_none() {
            return;
        }
        if ty == "3380" && !cu_given {
            let d = self.cpc.devices.get_mut(&number).unwrap();
            if d.cu != "3990" {
                d.cu = "3990";
                self.note(
                    Kind::Changed,
                    s,
                    format!(
                        "{file}: on a 3990, which attaches every 3380 model: the model is the \
                         server's image, which the import does not see, and a 3880 takes the \
                         others only with a feature, which a Hercules configuration does not \
                         name"
                    ),
                );
            }
        }
        self.served(s, file, "ckd-remote", "geometry", options);
    }

    /// Whether `file` names a drive of a shared device server,
    /// `host:port[:devnum]` or an address alone, and no file.
    fn is_served(&self, file: &str) -> bool {
        !Path::new(file).exists()
            && hercules::resolve(file, &self.base, None).is_none()
            && (file
                .split(':')
                .nth(1)
                .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && !file.contains('/')
                || ipv4(file))
    }

    /// The backend `backend` of a drive of another CPC's device server,
    /// `host[:port[:devnum]]`: the server `host:port` (3990 if not given)
    /// and the drive's device number there, written only where it is not
    /// this one's. The number given, or `None` with a note if `file` is no
    /// such form (not attached).
    fn remote(
        &mut self,
        s: &Statement,
        number: u16,
        backend: &'static str,
        file: &str,
    ) -> Option<Option<u16>> {
        let mut parts = file.split(':');
        let host = parts.next().unwrap_or_default().to_string();
        let not = |m: &mut Self| {
            m.note(
                Kind::NoHostSide,
                s,
                format!("{file}: not host:port:devnum; not attached"),
            );
        };
        let server_port = match parts.next() {
            Some("") | None => 3990,
            Some(p) => match port(p) {
                Some(p) => p,
                None => {
                    not(self);
                    return None;
                }
            },
        };
        let device = match parts.next() {
            Some("") | None => None,
            Some(d) => match u16::from_str_radix(d, 16) {
                Ok(d) if d <= 0xFFF => Some(d),
                _ => {
                    not(self);
                    return None;
                }
            },
        };
        let mut entry = vec![
            ("backend", vs(backend)),
            ("server", vs(format!("{host}:{server_port}"))),
        ];
        if let Some(d) = device.filter(|d| *d != number) {
            entry.push(("device", vs(format!("{d:03X}"))));
        }
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(entry);
        Some(device)
    }

    /// The notes of a drive served elsewhere: the serving CPC first, and
    /// `options` (sf=, ro) not mapped, as the server's image decides.
    fn served(&mut self, s: &Statement, file: &str, backend: &str, size: &str, options: bool) {
        self.note(
            Kind::Choice,
            s,
            format!(
                "{file}: a drive of another Ferrite CPC's device server ({backend}): power \
                 on the CPC that serves it first (FE0111I there, then FE0217I here), as this CPC \
                 reads the drive's type and {size} at its power-on reset; a Hercules SHRDPORT \
                 cannot serve it"
            ),
        );
        if options {
            self.note(
                Kind::NotMapped,
                s,
                "sf= and ro of a drive served: the server's image decides",
            );
        }
    }

    /// A 3370 of another CPC's device server (D213): `fba-remote`, on the
    /// 3880 as a 3370 of its own, the model by MODEL= or the server's
    /// blocks. Hercules takes only `host:port` for an FBA device
    /// (HHC00501E for `host:port:devnum`, a black-box probe), and its own
    /// FBA client stops at the first data transfer; Ferrite takes either
    /// form.
    fn remote_fba(&mut self, s: &Statement, number: u16, file: &str, options: bool) {
        let Some(device) = self.remote(s, number, "fba-remote", file) else {
            return;
        };
        self.served(s, file, "fba-remote", "blocks", options);
        if device.is_some() {
            self.note(
                Kind::Choice,
                s,
                format!(
                    "{file}: host:port:devnum, which Hercules refuses for an FBA device \
                     (HHC00501E); Ferrite takes it"
                ),
            );
        }
    }

    /// `SHRDPORT port`: Ferrite's device server on that port (D135 Q7),
    /// and a channel-switch feature for each storage control of a drive
    /// it serves (in [`Self::finish`]).
    fn shrdport(&mut self, s: &Statement) {
        let words = &s.words[1..];
        let Some(p) = words.first().and_then(|w| port(w)) else {
            return self.note(Kind::NotMapped, s, "not a port: no device server");
        };
        self.cpc.device_server = Some(p);
        self.note(
            Kind::Choice,
            s,
            format!(
                "the device server on port {p} ([device-server] in cpc.toml): another \
                 Ferrite CPC reaches its CKD drives with ckd-remote and its 3370s with \
                 fba-remote; the protocol is Ferrite's own, so neither a Hercules client \
                 nor a Hercules server can take part. Each storage control of a drive gets a \
                 channel-switch feature, so that its drives are served, as on a configuration \
                 shared physically (a 3370's 3880 too; a 3990 serves without \
                 one)"
            ),
        );
        if words.len() > 1 {
            self.note(
                Kind::NotMapped,
                s,
                format!(
                    "{}: not an argument of Ferrite's device server",
                    words[1..].join(" ")
                ),
            );
        }
    }

    fn ecpsvm(&mut self, s: &Statement) {
        let words: Vec<String> = s.words[1..]
            .iter()
            .map(|w| w.to_ascii_uppercase())
            .collect();
        match words.first().map(String::as_str) {
            Some("NO") => {}
            // The two assists of ECPS:VM not made for one CP (D150 C,
            // amended); ECPSVM NO installs none (VM/SP HPO wants NO).
            // `cp-assist` and `expanded-vm-assist` are built on VM/370
            // R6's CP; a CP of the VM/SP line asks the same level and
            // needs `cp-assist-vmsp` in their place (D121). The
            // configuration does not tell which CP it is for, and the
            // wrong one can damage storage: none is installed, and the
            // note names the entries for each.
            Some("YES" | "LEVEL") => {
                self.facilities
                    .extend(["vm-assist", "vm-timer-assist"].map(String::from));
                self.note(
                    Kind::Choice,
                    s,
                    "ECPS:VM as the facilities vm-assist and vm-timer-assist, without the assist \
                     for CP, as the configuration does not tell which CP it is for; to have it, \
                     add to `facilities` in cpc.toml for VM/370 \"cp-assist\", \
                     \"expanded-vm-assist\", or for a CP of the VM/SP line (VM/SP, VM/ESA 370) \
                     \"cp-assist-vmsp\"",
                );
                if words.iter().skip(1).any(|w| w != "TRAP" && w != "NOTRAP") || words[0] == "LEVEL"
                {
                    self.note(
                        Kind::NotMapped,
                        s,
                        "the level and the other options: Ferrite's assists store level 20",
                    );
                }
            }
            _ => self.note(Kind::NotMapped, s, "not YES, NO or LEVEL"),
        }
    }

    fn facility(&mut self, s: &Statement) {
        let what = s
            .words
            .get(1)
            .map(|w| w.to_ascii_uppercase())
            .unwrap_or_default();
        let name = s
            .words
            .get(2)
            .map(|w| w.to_ascii_uppercase())
            .unwrap_or_default();
        let ids: &[&str] = match name.as_str() {
            "HERC_370_EXTENSION" => &["hercules-370-extension"],
            "017_MSA" | "MSA" => &["message-security-assist", "msa-dea"],
            "HERC_MSA_EXTENSION_1" => &["msa-extension-1"],
            "HERC_MSA_EXTENSION_2" => &["msa-extension-2"],
            "076_MSA_EXTENSION_3" => &["msa-extension-3"],
            "077_MSA_EXTENSION_4" => &["msa-extension-4"],
            "HERC_TCPIP_EXTENSION" => &["tcpip"],
            "HERC_TCPIP_PROB_STATE" => &[],
            _ => {
                if what != "QUERY" {
                    self.note(
                        Kind::NotMapped,
                        s,
                        format!("{name}: no facility of Ferrite's (`ferrite facilities`)"),
                    );
                }
                return;
            }
        };
        match what.as_str() {
            "ENABLE" => {
                if name == "HERC_TCPIP_EXTENSION" {
                    self.tcpip = true;
                } else if name == "HERC_TCPIP_PROB_STATE" {
                    self.tcpip_problem_state = Some((s.origin.clone(), s.text.clone()));
                } else {
                    self.facilities.extend(ids.iter().map(|i| i.to_string()));
                }
            }
            "DISABLE" => {
                if name == "HERC_TCPIP_EXTENSION" {
                    self.tcpip = false;
                } else if name == "HERC_TCPIP_PROB_STATE" {
                    self.tcpip_problem_state = None;
                } else {
                    self.facilities.retain(|f| !ids.contains(&f.as_str()));
                }
            }
            "QUERY" => {}
            _ => self.note(Kind::NotMapped, s, "not ENABLE or DISABLE"),
        }
    }

    /// A device statement: its devices, each with its arguments.
    fn devices(&mut self, s: &Statement, set: u8, numbers: &[u32], rest: &[String]) {
        let Some(ty) = rest.first() else {
            return self.note(Kind::NotMapped, s, "no device type");
        };
        if set > 1 {
            return self.note(
                Kind::NotMapped,
                s,
                "channel sets are 0 and 1 on a System/370",
            );
        }
        let mut ty = ty.to_ascii_uppercase();
        let mut args: Vec<String> = rest[1..].to_vec();
        // `3088 CTCT ...`: the emulation as the first argument, as older
        // configurations give it.
        if (ty == "3088" || ty == "CTCA")
            && let Some(first) = args.first()
            && matches!(
                first.to_ascii_uppercase().as_str(),
                "CTCT" | "CTCE" | "CTCI" | "LCS" | "CTCI-W32"
            )
        {
            ty = first.to_ascii_uppercase();
            args.remove(0);
        }
        for &n in numbers {
            if n > 0xFFF {
                self.note(
                    Kind::NotMapped,
                    s,
                    format!("device {n:04X}: the device numbers of a System/370 are 000 to FFF"),
                );
                continue;
            }
            let number = n as u16;
            if self.cpc.devices.contains_key(&number) {
                self.note(
                    Kind::NotMapped,
                    s,
                    format!("device {number:03X} is defined before; that one is kept"),
                );
                continue;
            }
            let args: Vec<String> = args.iter().map(|a| device_symbols(a, number)).collect();
            self.device(s, set, number, &ty, &args, numbers.len());
        }
    }

    /// A new device of the IOCP.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        s: &Statement,
        set: u8,
        number: u16,
        unit: &str,
        cu: &'static str,
        block: u16,
        class: Class,
    ) -> &mut Device {
        self.cpc.devices.entry(number).or_insert(Device {
            number,
            set,
            unit: unit.to_string(),
            model: None,
            cu,
            block,
            features: Vec::new(),
            backend: None,
            withheld: None,
            hardware: Vec::new(),
            origin: s.origin.clone(),
            statement: s.text.clone(),
            class,
            group: None,
            control: None,
        })
    }

    /// A device of a statement by its type: where Hercules' device types
    /// are mapped.
    fn device(&mut self, s: &Statement, set: u8, number: u16, ty: &str, args: &[String], n: usize) {
        if hercules_only(ty) {
            return self.note(
                Kind::NotModelled,
                s,
                format!("{ty} is a device of Hercules' own, which Ferrite has not: left out"),
            );
        }
        if let Some(rest) = ty.strip_suffix("-C")
            && (rest == "3215" || rest == "1052")
        {
            return self.console(s, set, number, rest, args);
        }
        if let Some((geometry, cu)) = dasd_type(ty) {
            return self.dasd(s, set, number, ty, geometry, cu, args);
        }
        if let Some(cu) = fba::control_unit(ty) {
            return self.fba(s, set, number, ty, cu, args);
        }
        if let Some((unit, cu, why)) = not_modelled(ty) {
            self.add(s, set, number, unit, cu, 8, Class::Other);
            return self.note(
                Kind::NotModelled,
                s,
                format!(
                    "Ferrite does not model the {unit}, {why}: in the IOCP, not attached \
                     (FE0103W at power-on)"
                ),
            );
        }
        match ty {
            "3270" => self.display(s, set, number, args),
            "3287" => self.printer_3287(s, set, number, args),
            "3215" | "1052" => self.telnet_console(s, set, number, ty, args),
            "3505" | "2501" => self.reader(s, set, number, ty, args),
            "3525" => self.punch(s, set, number, args),
            "1403" | "3203" | "3211" => self.printer(s, set, number, ty, args),
            "3420" | "3410" | "3480" => self.tape(s, set, number, ty, args),
            "CTCE" => self.ctce(s, set, number, args),
            "CTCT" => self.ctct(s, set, number, args),
            "CTCI" | "CTCI-W32" => self.ctci(s, set, number, args, n),
            "2703" => self.line(s, set, number, args),
            "TCPNJE" => self.tcpnje(s, set, number, args),
            _ => self.note(
                Kind::NotModelled,
                s,
                format!("{ty}: no device type the import knows: left out"),
            ),
        }
    }

    /// Hercules' integrated console, a 3215-C or 1052-C (`unit`): the
    /// first is Ferrite's integrated console (D49, D162); Ferrite has one,
    /// so a second is for telnet clients (D163).
    fn console(&mut self, s: &Statement, set: u8, number: u16, unit: &str, args: &[String]) {
        if let Some(other) = self.integrated {
            self.note(
                Kind::Changed,
                s,
                format!(
                    "a second integrated console: Ferrite has one, {other:03X}; this one is \
                     for telnet clients (backend telnet)"
                ),
            );
            let args: Vec<String> = args.iter().filter(|a| *a != "/").cloned().collect();
            return self.telnet_console(s, set, number, unit, &args);
        }
        let unit = console_unit(unit);
        let d = self.add(s, set, number, unit, unit, 16, Class::Console);
        d.backend = Some(vec![("backend", vs("integrated"))]);
        self.integrated = Some(number);
        for a in args {
            if a.eq_ignore_ascii_case("noprompt") {
                self.note(
                    Kind::NoEffect,
                    s,
                    "NOPROMPT: Ferrite tells a read that waits by FE0501I",
                );
            } else if a != "/" {
                self.note(
                    Kind::Changed,
                    s,
                    format!(
                        "the prefix {a}: the integrated console takes the lines that begin with /"
                    ),
                );
            }
        }
    }

    /// A 3215 or 1052 (`unit`) for telnet clients (D163): the backend
    /// `telnet`, prompting as Hercules does unless `NOPROMPT`; a group
    /// name is its name or group, as a display's ([`Self::groups`]).
    fn telnet_console(&mut self, s: &Statement, set: u8, number: u16, unit: &str, args: &[String]) {
        let prompt = !args.iter().any(|a| a.eq_ignore_ascii_case("noprompt"));
        let mut rest: Vec<&String> = args
            .iter()
            .filter(|a| !a.eq_ignore_ascii_case("noprompt"))
            .collect();
        let mut group = None;
        if let Some(first) = rest.first() {
            if *first == "*" {
                rest.remove(0);
            } else if !ipv4(first) {
                group = Some(first.to_ascii_uppercase());
                rest.remove(0);
            }
        }
        if !rest.is_empty() {
            self.note(
                Kind::NotMapped,
                s,
                "the client addresses: Ferrite's TN3270 port takes a telnet client from any \
                 address",
            );
        }
        let unit = console_unit(unit);
        let d = self.add(s, set, number, unit, unit, 16, Class::Console);
        d.backend = Some(vec![
            ("backend", vs("telnet")),
            ("prompt", Value::Bool(prompt)),
        ]);
        d.group = group;
    }

    fn display(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        let mut rest = args;
        let mut group = None;
        if let Some(first) = rest.first() {
            if first == "*" {
                rest = &rest[1..];
            } else if !ipv4(first) {
                group = Some(first.to_ascii_uppercase());
                rest = &rest[1..];
            }
        }
        if !rest.is_empty() {
            self.note(
                Kind::NotMapped,
                s,
                "the client addresses: Ferrite's TN3270 server takes a client from any address",
            );
        }
        let d = self.add(s, set, number, "3278", "3274", 32, Class::Display);
        d.model = Some("2".into());
        d.group = group;
    }

    fn printer_3287(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        if !args.is_empty() {
            self.note(
                Kind::NotMapped,
                s,
                "the group name and client addresses of a TN3270 printer session",
            );
        }
        let path = self.output("printers", "", number, "prt", ".txt");
        let d = self.add(s, set, number, "3287", "3274", 32, Class::Output);
        d.backend = Some(vec![
            ("backend", vs("print-file")),
            ("path", vs(path.clone())),
        ]);
        self.note(
            Kind::Changed,
            s,
            format!(
                "a TN3270 printer session on Hercules; a print file here, {path}: Ferrite has \
                 no TN3270E printer session yet"
            ),
        );
    }

    /// The name of an output file in the CPC directory: `dir/` and the
    /// base name of Hercules' file, or `prefix` and the device number;
    /// another device's name is not taken twice.
    fn output(&mut self, dir: &str, file: &str, number: u16, prefix: &str, ext: &str) -> String {
        let name = Path::new(file)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .filter(|f| !f.is_empty() && !f.starts_with('|'))
            .unwrap_or_else(|| format!("{prefix}{number:03x}{ext}"));
        let mut path = format!("{dir}/{name}");
        if self.outputs.contains(&path) {
            let p = Path::new(&name);
            let stem = p
                .file_stem()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default();
            let ext = p
                .extension()
                .map(|x| format!(".{}", x.to_string_lossy()))
                .unwrap_or_default();
            path = format!("{dir}/{stem}-{number:03x}{ext}");
        }
        self.outputs.insert(path.clone());
        path
    }

    /// A file of the configuration as an absolute path, if it is there.
    fn input(&self, file: &str) -> Option<PathBuf> {
        hercules::resolve(file, &self.base, None)
            .map(|p| std::fs::canonicalize(&p).map_or(p, |full| ferrite_se::config::plain(&full)))
    }

    fn reader(&mut self, s: &Statement, set: u8, number: u16, ty: &str, args: &[String]) {
        let mut files = Vec::new();
        let (mut sockdev, mut eof, mut format) = (false, false, None);
        for a in args {
            match a.to_ascii_lowercase().as_str() {
                "sockdev" => sockdev = true,
                "eof" => eof = true,
                "intrq" => eof = false,
                "ebcdic" => format = Some("binary"),
                "ascii" => format = Some("text"),
                // What Ferrite's reader does anyway: a longer line is cut
                // at 80 columns, a short last card padded.
                "trunc" | "autopad" => {}
                "multifile" => self.note(
                    Kind::NotMapped,
                    s,
                    "multifile: a card-reader of Ferrite has one deck",
                ),
                l if l.contains('=') => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the reader"),
                ),
                _ => files.push(a.clone()),
            }
        }
        self.add(s, set, number, ty, "2821", 16, Class::Reader);
        if files.len() > 1 {
            self.note(
                Kind::NotMapped,
                s,
                "the files after the first: a card-reader of Ferrite has one deck",
            );
        }
        let Some(file) = files.first().filter(|f| *f != "*") else {
            return;
        };
        if sockdev {
            let (host, p) = match file.rsplit_once(':') {
                Some((h, p)) => (Some(h), p),
                None => (None, file.as_str()),
            };
            let Some(p) = port(p) else {
                return self.note(
                    Kind::NoHostSide,
                    s,
                    format!(
                        "{file}: a socket reader of Ferrite takes a TCP port, not a Unix socket"
                    ),
                );
            };
            let mut t = vec![
                ("backend", vs("socket-reader")),
                ("port", Value::Int(p.into())),
            ];
            if let Some(h) = host {
                t.push(("bind", vs(bind_address(h))));
            }
            if format == Some("binary") {
                t.push(("format", vs("binary")));
            }
            t.push(("eof", Value::Bool(eof)));
            self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
            return;
        }
        let Some(path) = self.input(file) else {
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: no such file; the reader is empty"),
            );
        };
        if format.is_none() {
            self.note(
                Kind::Changed,
                s,
                "Hercules tells ASCII from EBCDIC by the file; text (ASCII) here",
            );
        }
        let mut t = vec![
            ("backend", vs("card-reader")),
            ("path", vs(path.to_string_lossy())),
        ];
        if format == Some("binary") {
            t.push(("format", vs("binary")));
        }
        t.push(("eof", Value::Bool(eof)));
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
    }

    fn punch(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        let mut file = None;
        let (mut text, mut append, mut sockdev) = (false, false, false);
        for a in args {
            match a.to_ascii_lowercase().as_str() {
                "ascii" => text = true,
                "ebcdic" => text = false,
                "append" | "noclear" => append = true,
                "sockdev" => sockdev = true,
                "crlf" => self.note(
                    Kind::NotMapped,
                    s,
                    "crlf: Ferrite's punch file ends a card's line with LF",
                ),
                _ if file.is_none() => file = Some(a.clone()),
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the punch"),
                ),
            }
        }
        self.add(s, set, number, "3525", "2821", 16, Class::Output);
        if sockdev {
            let file = file.unwrap_or_default();
            let (host, p) = match file.rsplit_once(':') {
                Some((h, p)) => (Some(h), p),
                None => (None, file.as_str()),
            };
            let Some(p) = port(p) else {
                return self.note(
                    Kind::NoHostSide,
                    s,
                    format!(
                        "{file}: a socket punch of Ferrite takes a TCP port, not a Unix socket; \
                         attached without one"
                    ),
                );
            };
            let mut t = vec![
                ("backend", vs("socket-punch")),
                ("port", Value::Int(p.into())),
            ];
            if let Some(h) = host {
                t.push(("bind", vs(bind_address(h))));
            }
            if !text {
                t.push(("format", vs("binary")));
            }
            self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
            return self.note(
                Kind::Changed,
                s,
                "sockdev: a connection carries one deck, and Ferrite closes it after the deck; \
                 the client connects again for the next one",
            );
        }
        if !append {
            self.emptied = true;
        }
        let f = file.unwrap_or_default();
        let path = self.output("punchcards", &f, number, "pch", ".txt");
        let mut t = vec![("backend", vs("punch-file")), ("path", vs(path))];
        if !text {
            t.push(("format", vs("binary")));
        }
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
    }

    fn printer(&mut self, s: &Statement, set: u8, number: u16, ty: &str, args: &[String]) {
        let mut file: Option<String> = None;
        let (mut append, mut sockdev) = (false, false);
        for a in args {
            let lower = a.to_ascii_lowercase();
            let key = lower.split('=').next().unwrap_or("");
            match key {
                "append" | "noclear" => append = true,
                "sockdev" => sockdev = true,
                "crlf" => self.note(
                    Kind::NotMapped,
                    s,
                    "crlf: Ferrite's print file ends a line with LF",
                ),
                "fcbcheck" | "nofcbcheck" => self.note(
                    Kind::NoEffect,
                    s,
                    format!("{a}: deprecated by Hercules, without effect"),
                ),
                "cctape" | "fcb" | "index" | "lpi" | "lpp" | "optprint" => self.note(
                    Kind::NotMapped,
                    s,
                    format!(
                        "{a}: Ferrite's 1403 has its carriage tape, its 3203 and 3211 the \
                         program's FCB (66 lines until one is loaded)"
                    ),
                ),
                _ if file.is_none() => file = Some(a.clone()),
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the printer"),
                ),
            }
        }
        // The 3203 model 5 has its control unit in it (GA32-0039-2
        // p. 8-3203-2): one for each printer.
        let (cu, block) = match ty {
            "3211" => ("3811", 16),
            "3203" => ("3203", 1),
            _ => ("2821", 16),
        };
        self.add(s, set, number, ty, cu, block, Class::Output);
        let f = file.unwrap_or_default();
        let piped = f.starts_with('|');
        let path = if sockdev || piped {
            self.output("printers", "", number, "prt", ".txt")
        } else {
            self.output("printers", &f, number, "prt", ".txt")
        };
        if sockdev {
            self.note(
                Kind::Changed,
                s,
                format!("sockdev: a socket on Hercules, a print file here, {path}"),
            );
        } else if piped {
            self.note(
                Kind::Changed,
                s,
                format!("a pipe to a program on Hercules, a print file here, {path}"),
            );
        } else if !append {
            self.emptied = true;
        }
        self.cpc.devices.get_mut(&number).unwrap().backend =
            Some(vec![("backend", vs("print-file")), ("path", vs(path))]);
        // Hercules' 1403 takes the UCS commands, which a system generated
        // for the feature gives (D193 Q3): the 1403 with the feature.
        if ty == "1403" {
            self.cpc.devices.get_mut(&number).unwrap().hardware = vec![("ucs", Value::Bool(true))];
            self.note(
                Kind::Choice,
                s,
                "the 1403 with the UCS feature (ucs = true), as Hercules' 1403 takes the UCS \
                 commands; until a load the UCS storage prints every code",
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dasd(
        &mut self,
        s: &Statement,
        set: u8,
        number: u16,
        ty: &str,
        geometry: Geometry,
        default_cu: &'static str,
        args: &[String],
    ) {
        let mut file: Option<String> = None;
        let (mut shadow, mut readonly, mut cu_given) = (None::<String>, false, None::<String>);
        for a in args {
            let lower = a.to_ascii_lowercase();
            let (key, value) = match lower.split_once('=') {
                Some((k, _)) => (k.to_string(), a.split_once('=').map(|(_, v)| v.to_string())),
                None => (lower.clone(), None),
            };
            match key.as_str() {
                "sf" => shadow = value,
                "ro" | "rdonly" | "readonly" => readonly = true,
                "cu" => cu_given = value,
                "fakewrite" | "fakewrt" | "fw" => self.note(
                    Kind::NotMapped,
                    s,
                    "fakewrite: Ferrite has no volume whose writes are dropped",
                ),
                "ser" => self.note(
                    Kind::NotMapped,
                    s,
                    "ser=: the serial number of the image's header is the device's",
                ),
                "lazywrite" | "nolazywrite" | "fulltrackio" | "fulltrkio" | "ftio"
                | "nofulltrackio" => self.note(
                    Kind::NoEffect,
                    s,
                    format!("{a}: deprecated by Hercules, without effect"),
                ),
                _ if file.is_none() => file = Some(a.clone()),
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the disk"),
                ),
            }
        }
        // The storage control: Ferrite's of the device type, the 3380's,
        // the 3340's and the 3330's by cu= (D48: the 3390 on a 3990 only;
        // D132: the 3340 on a 3830 or a 3880; D134: the 3375 on a 3880
        // only; D206: the 3330 on a 3830 or a 3880).
        let cu: &'static str = match (ty, cu_given.as_deref()) {
            ("3380", Some(c)) if c.starts_with("3990") => "3990",
            ("3340" | "3330", Some(c)) if c.starts_with("3880") => "3880",
            _ => default_cu,
        };
        if let Some(c) = &cu_given
            && !c.starts_with(cu)
        {
            self.note(
                Kind::Changed,
                s,
                format!("cu={c}: Ferrite's {ty} is on a {cu}"),
            );
        } else if cu_given.is_none()
            && let Some(h) = hercules_cu(ty)
            && h != cu
        {
            // Without cu=, Hercules attaches the 3350 to a 3830 and the
            // 3390 to a 2107, which Ferrite does not (H222): told as the
            // version code for no CPUVERID is (D208), not as a warning.
            self.note(
                Kind::Choice,
                s,
                format!("no cu=: Ferrite's {ty} is on a {cu}; Hercules' default would be a {h}"),
            );
        }
        self.add(s, set, number, ty, cu, 8, Class::Dasd);
        let Some(file) = file else {
            return self.note(Kind::NotMapped, s, "no image file");
        };
        if self.is_served(&file) {
            return self.remote_dasd(
                s,
                number,
                ty,
                cu_given.is_some(),
                &file,
                shadow.is_some() || readonly,
            );
        }
        let Some(path) = self.input(&file) else {
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: no such file; not attached (FE0104W at power-on)"),
            );
        };
        let entry = vec![("backend", vs("ckd")), ("path", vs(path.to_string_lossy()))];
        // The image, read and not written.
        let inspected = std::fs::File::open(&path).and_then(|mut f| {
            let mut magic = [0u8; 8];
            std::io::Read::read_exact(&mut f, &mut magic)?;
            if &magic == b"CKD_S370" || &magic == b"CKD_S064" {
                return Err(std::io::Error::other("a shadow file, not a base image"));
            }
            ferrite_media::ckd::inspect(&mut f)
        });
        let (header, _, cylinders) = match inspected {
            Ok(i) => i,
            Err(e) => {
                return self.note(
                    Kind::NoFile,
                    s,
                    format!("{file}: not an image Ferrite reads ({e}); not attached"),
                );
            }
        };
        if header.device_type != geometry.image_type || header.heads != u32::from(geometry.heads) {
            return self.note(
                Kind::NoFile,
                s,
                format!(
                    "{file}: not a {ty} image (type X'{:02X}', {} heads); not attached",
                    header.device_type, header.heads
                ),
            );
        }
        let mut geometry = geometry;
        if ty == "3330" && cylinders > u32::from(IBM_3330.cylinders) {
            geometry = IBM_3330_11;
            self.cpc.devices.get_mut(&number).unwrap().model = Some("11".into());
        }
        // A 3380 larger than the model A's 887 cylinders (the 3380-E and
        // -K of Hercules' images) is on a 3990 (D131): a 3880 takes it only
        // with a feature, which a Hercules configuration does not name
        // (D203).
        if ty == "3380" && cylinders > A_3380 {
            let d = self.cpc.devices.get_mut(&number).unwrap();
            if d.cu != "3990" {
                d.cu = "3990";
                self.note(
                    Kind::Changed,
                    s,
                    format!(
                        "{file} has {cylinders} cylinders, more than a 3380 model A (887): on a \
                         3990; a 3880 takes it only with a feature, which a Hercules \
                         configuration does not name"
                    ),
                );
            }
        }
        // The 3340, 3375, 3380 and 3390: the model by the image's size,
        // as Ferrite takes it with no MODEL= (D131, D132, D134); an image
        // larger than every model is refused at power-on, so not attached.
        let models = match ty {
            "3340" => Some(&MODELS_3340[..]),
            "3375" => Some(&MODELS_3375[..]),
            "3380" => Some(&MODELS_3380[..]),
            "3390" => Some(&MODELS_3390[..]),
            _ => None,
        };
        if let Some(models) = models {
            if let Err(why) = model_of(models, None, cylinders) {
                return self.note(Kind::NoFile, s, format!("{file}: {why}; not attached"));
            }
        } else if cylinders > u32::from(geometry.cylinders) {
            self.note(
                Kind::Changed,
                s,
                format!(
                    "{file} has {cylinders} cylinders, Ferrite's {} {}: the cylinders beyond are \
                     not reached",
                    geometry.name, geometry.cylinders
                ),
            );
        }
        self.attach(s, number, &file, &path, entry, shadow, readonly, None);
    }

    /// Attaches a volume's image (`entry`, of the file `file` found at
    /// `path`; `part` a 3370's blocks of a plain image): with its shadow
    /// files by sf= and ro (D133), or alone if it can be written; not if
    /// a file it opens is another drive's that one of them writes, which
    /// `ferrite run` refuses ([`crate::DiskFiles`]).
    #[allow(clippy::too_many_arguments)]
    fn attach(
        &mut self,
        s: &Statement,
        number: u16,
        file: &str,
        path: &Path,
        entry: Table,
        shadow: Option<String>,
        readonly: bool,
        part: Option<(u64, u64)>,
    ) {
        if let Some(sf) = shadow {
            // As Hercules' sf= and ro (D133): the shadow files by their
            // name, the base and all but the current file read only; the
            // writes to the highest shadow file, with none yet to a new one
            // (ro) or to the base.
            let template = if Path::new(&sf).is_absolute() {
                PathBuf::from(&sf)
            } else {
                self.base.join(&sf)
            };
            let existing = shadow_files(&self.base, &sf);
            let mut entry = entry;
            entry.push(("shadow", vs(template.to_string_lossy())));
            if readonly {
                entry.push(("readonly", Value::Bool(true)));
            }
            let dir = template.parent().map(Path::to_path_buf).unwrap_or_default();
            let writes = match existing.last() {
                Some(top) => format!(
                    "the writes go to {}, or to a new shadow file if it is read-only",
                    top.display()
                ),
                None if readonly => {
                    "the base is not written, the writes go to a new shadow file".to_string()
                }
                None => "without ro and with no shadow file yet, the writes go to the base, as \
                         on Hercules"
                    .to_string(),
            };
            let found = match existing.len() {
                0 => "no shadow file yet".to_string(),
                n => format!("{n} shadow file(s) read"),
            };
            self.note(
                Kind::Choice,
                s,
                format!(
                    "sf={sf}: shadow files {}: {found}; {writes}",
                    template.display()
                ),
            );
            if !dir.is_dir() {
                self.note(
                    Kind::NoFile,
                    s,
                    format!(
                        "sf={sf}: the directory {} is not there; create it before the first \
                         write",
                        dir.display()
                    ),
                );
            }
            let plan = crate::chain_plan(path, Some(&template), readonly);
            return self.attach_files(s, number, file, entry, plan, part);
        }
        // `ro` without sf=: the drive read-only, its Write Inhibit switch
        // in the read-only position; the image read, never written (D141).
        if readonly {
            let mut entry = entry;
            entry.push(("readonly", Value::Bool(true)));
            self.note(
                Kind::Choice,
                s,
                "ro without sf=: the drive is read-only (readonly = true), its image read and \
                 never written; a write is rejected as by the drive's Write Inhibit switch",
            );
            let plan = crate::chain_plan(path, None, true);
            return self.attach_files(s, number, file, entry, plan, part);
        }
        if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
            self.cpc.devices.get_mut(&number).unwrap().withheld = Some(entry);
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: not writable, and Ferrite opens a volume to write; not attached"),
            );
        }
        let plan = crate::chain_plan(path, None, false);
        self.attach_files(s, number, file, entry, plan, part);
    }

    /// Attaches a drive whose files are `plan`'s, unless they collide
    /// with another drive's; notes the files it opens.
    fn attach_files(
        &mut self,
        s: &Statement,
        number: u16,
        file: &str,
        entry: Table,
        plan: Result<crate::ChainPlan, String>,
        part: Option<(u64, u64)>,
    ) {
        let plan = match plan {
            Ok(p) => p,
            Err(e) => return self.note(Kind::NoFile, s, format!("{file}: {e}; not attached")),
        };
        if let Some(why) = self.disks.collision(&plan, part) {
            return self.note(Kind::NoFile, s, format!("{file}: {why}; not attached"));
        }
        self.disks.note(number, &plan, part);
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(entry);
    }

    /// A 3370 (D140), an 0671 (D142) or a 3310 (D146) on a 3880, a 9332,
    /// 9335 or 9336 (D146) on a 6310, `ty` on `cu`: the `fba` backend. A
    /// plain image's part by Hercules' origin and numblks, a CFBA image
    /// whole and with its shadow files (sf=). The model by the image's blocks, as Ferrite
    /// takes it with no MODEL= (N54, N95, N100); an image larger than the
    /// largest model is refused at power-on (H139), so not attached; and so
    /// is what Hercules refuses too: origin or numblks for a CFBA image,
    /// sf= for a plain one.
    fn fba(
        &mut self,
        s: &Statement,
        set: u8,
        number: u16,
        ty: &str,
        cu: &'static str,
        args: &[String],
    ) {
        let mut file: Option<String> = None;
        let mut numbers: Vec<u32> = Vec::new();
        let (mut shadow, mut readonly, mut cu_given) = (None::<String>, false, None::<String>);
        for a in args {
            let lower = a.to_ascii_lowercase();
            let (key, value) = match lower.split_once('=') {
                Some((k, _)) => (k.to_string(), a.split_once('=').map(|(_, v)| v.to_string())),
                None => (lower.clone(), None),
            };
            match key.as_str() {
                "sf" => shadow = value,
                "ro" | "rdonly" | "readonly" => readonly = true,
                "cu" => cu_given = value,
                _ if file.is_none() => file = Some(a.clone()),
                _ if numbers.len() < 2 && a.parse::<u32>().is_ok() => {
                    numbers.push(a.parse().unwrap_or_default())
                }
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the {ty}"),
                ),
            }
        }
        if let Some(c) = &cu_given
            && !c.starts_with(cu)
        {
            self.note(
                Kind::Changed,
                s,
                format!("cu={c}: Ferrite's {ty} is on a {cu}"),
            );
        }
        // A 3370 of another CPC's device server (D213).
        let served = file.as_deref().is_some_and(|f| self.is_served(f));
        // Hercules refuses ro for an FBA device (HHC00503E, a black-box
        // probe); Ferrite takes it (D141).
        if readonly && !served {
            self.note(
                Kind::Choice,
                s,
                format!(
                    "ro: Hercules refuses it for an FBA device; Ferrite takes it, the {ty}'s \
                     Write Inhibit switch in the read-only position"
                ),
            );
        }
        self.add(s, set, number, ty, cu, 8, Class::Dasd);
        let Some(file) = file else {
            return self.note(Kind::NotMapped, s, "no image file");
        };
        if served {
            if ty != "3370" {
                return self.note(
                    Kind::NotModelled,
                    s,
                    format!(
                        "{file}: a drive of another CPC's device server: Ferrite serves the 3370 \
                         of the FBA drives only; not attached"
                    ),
                );
            }
            if !numbers.is_empty() {
                self.note(
                    Kind::NotMapped,
                    s,
                    "origin and numblks of a drive served: the server's image decides",
                );
            }
            return self.remote_fba(s, number, &file, shadow.is_some() || readonly);
        }
        let Some(path) = self.input(&file) else {
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: no such file; not attached (FE0104W at power-on)"),
            );
        };
        let (origin, blocks) = (
            numbers.first().copied().unwrap_or(0),
            numbers.get(1).copied(),
        );
        // The image as `ferrite run` opens it, read and not written.
        let opened = std::fs::File::open(&path)
            .map_err(|e| e.to_string())
            .and_then(|f| FbaImage::open(f, origin, blocks));
        let image = match opened {
            Ok(i) => i,
            Err(e) => {
                return self.note(
                    Kind::NoFile,
                    s,
                    format!("{file}: not an image Ferrite attaches ({e}); not attached"),
                );
            }
        };
        if shadow.is_some() && image.header().is_none() {
            return self.note(
                Kind::NoFile,
                s,
                format!(
                    "{file}: sf= needs a CFBA image, and this one is plain (Hercules refuses it \
                     too); not attached"
                ),
            );
        }
        let model = FbaModel::of_unit(ty, None, image.blocks()).expect("an FBA device type");
        if let Err(why) = model {
            let part = if image.header().is_none() {
                " (numblks takes a part of it)"
            } else {
                ""
            };
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: {why}; not attached{part}"),
            );
        }
        // A plain image's part of the file, for the other FBA devices on it
        // (N57).
        let part = image.header().is_none().then(|| {
            let from = u64::from(origin);
            (from, from + u64::from(image.blocks()))
        });
        let mut entry = vec![("backend", vs("fba")), ("path", vs(path.to_string_lossy()))];
        if origin > 0 {
            entry.push(("origin", Value::Int(i64::from(origin))));
        }
        if let Some(n) = blocks {
            entry.push(("blocks", Value::Int(i64::from(n))));
        }
        self.attach(s, number, &file, &path, entry, shadow, readonly, part);
    }

    fn tape(&mut self, s: &Statement, set: u8, number: u16, ty: &str, args: &[String]) {
        // The 3420 on a 3803, the 3480 on its own control unit (D136).
        let control = if ty == "3480" { "3480" } else { "3803" };
        self.add(s, set, number, ty, control, 8, Class::Tape);
        let Some(file) = args.first() else {
            return;
        };
        let mut t: Table = Vec::new();
        let mut readonly = false;
        for a in &args[1..] {
            let lower = a.to_ascii_lowercase();
            let (key, value) = match lower.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (lower.clone(), String::new()),
            };
            let number_value = value.parse::<i64>().ok();
            match (key.as_str(), number_value) {
                ("ro" | "noring", _) => readonly = true,
                ("rw" | "ring", _) => readonly = false,
                ("readonly", Some(v)) => readonly = v != 0,
                ("compress" | "idrc", Some(v)) => t.push(("compress", Value::Bool(v != 0))),
                ("method", Some(v)) => t.push(("method", Value::Int(v))),
                ("level", Some(v)) => t.push(("level", Value::Int(v))),
                ("chunksize", Some(v)) if v != 0 => t.push(("chunksize", Value::Int(v))),
                ("chunksize", Some(_)) => {}
                ("awstape", _) => {
                    t.push(("compress", Value::Bool(false)));
                    self.note(
                        Kind::Changed,
                        s,
                        "awstape: a HET image written without compression (compress = false)",
                    );
                }
                ("noautomount", _) => {}
                _ => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: no option of Ferrite's tape"),
                ),
            }
        }
        if file == "*" {
            return;
        }
        if file.starts_with('@') {
            return self.note(
                Kind::NotMapped,
                s,
                "an automatic cartridge feeder's list: Ferrite mounts one tape; no tape mounted",
            );
        }
        let Some(path) = self.input(file) else {
            return self.note(
                Kind::NoFile,
                s,
                format!("{file}: no such file; no tape mounted"),
            );
        };
        if !readonly && std::fs::metadata(&path).is_ok_and(|m| m.permissions().readonly()) {
            readonly = true;
            self.note(
                Kind::Changed,
                s,
                format!("{file} is not writable: mounted without a write ring"),
            );
        }
        let mut entry = vec![
            ("backend", vs("tape")),
            ("path", vs(path.to_string_lossy())),
        ];
        if readonly {
            entry.push(("readonly", Value::Bool(true)));
        }
        entry.extend(t);
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(entry);
    }

    fn ctce(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        self.add(s, set, number, "3088", "3088", 8, Class::Ctc);
        if args.iter().any(|a| a.contains('=')) {
            return self.note(
                Kind::NoHostSide,
                s,
                "the CTCE format with the remote device number (rdevnum=raddress): Ferrite's \
                 ctce takes lport, rhost, rport; not attached",
            );
        }
        // [lport] raddress rport, then mtu, sml, ATTNDELAY, FICON.
        let (lport, rhost, rport, extra) = match args {
            [l, h, r, rest @ ..] if port(l).is_some() && port(r).is_some() => {
                (port(l), h.clone(), port(r), rest)
            }
            [h, r, rest @ ..] if port(r).is_some() => (Some(3088), h.clone(), port(r), rest),
            _ => {
                return self.note(
                    Kind::NoHostSide,
                    s,
                    "not lport, rhost and rport: not attached",
                );
            }
        };
        if !extra.is_empty() {
            self.note(
                Kind::NotMapped,
                s,
                "mtu, sml, ATTNDELAY and FICON: Ferrite's ctce has none of them",
            );
        }
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(vec![
            ("backend", vs("ctce")),
            ("lport", Value::Int(lport.unwrap().into())),
            ("rhost", vs(rhost)),
            ("rport", Value::Int(rport.unwrap().into())),
        ]);
    }

    fn ctct(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        self.add(s, set, number, "3088", "3088", 8, Class::Ctc);
        let [l, h, r, rest @ ..] = args else {
            return self.note(
                Kind::NoHostSide,
                s,
                "not lport rhost rport bufsize: not attached",
            );
        };
        let (Some(l), Some(r)) = (port(l), port(r)) else {
            return self.note(
                Kind::NoHostSide,
                s,
                "lport and rport are not ports: not attached",
            );
        };
        let mut t = vec![
            ("backend", vs("ctct")),
            ("lport", Value::Int(l.into())),
            ("rhost", vs(h.clone())),
            ("rport", Value::Int(r.into())),
        ];
        match rest {
            [] => {}
            [b] if b.parse::<u32>().is_ok() => {
                t.push(("bufsize", Value::Int(b.parse::<i64>().unwrap())));
            }
            _ => self.note(Kind::NotMapped, s, "the arguments after bufsize"),
        }
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
    }

    fn ctci(&mut self, s: &Statement, set: u8, number: u16, args: &[String], n: usize) {
        self.add(s, set, number, "3088", "3088", 8, Class::Ctc);
        let addresses: Vec<&String> = args.iter().filter(|a| ipv4(a)).collect();
        let options: Vec<&String> = args.iter().filter(|a| !ipv4(a)).collect();
        let [guest, host] = addresses[..] else {
            return self.note(
                Kind::NoHostSide,
                s,
                "a CTCI on an interface of the host: Ferrite's ctci is a NAT between the \
                 guest's address and the host's (two IPv4 addresses); not attached",
            );
        };
        if !options.is_empty() {
            self.note(
                Kind::NotMapped,
                s,
                "the options of the tunnel device (-n, -s, -m and the others)",
            );
        }
        // The devices of one statement share one interface, as Hercules'
        // pair.
        let first = number & !1;
        let name = format!("ctci{first:03x}");
        if !self.cpc.networks.iter().any(|x| x.name == name) {
            self.cpc.networks.push(Network {
                name: name.clone(),
                guest: guest.clone(),
                host: host.clone(),
            });
            self.note(
                Kind::Changed,
                s,
                format!(
                    "a tun interface on Hercules, Ferrite's NAT here (network {name}): the guest \
                     reaches the host's network, the host reaches the guest only through ports \
                     in its forward list"
                ),
            );
        }
        if n == 1 {
            self.note(
                Kind::Changed,
                s,
                "one address: Hercules' CTCI is a pair, the even and the odd address",
            );
        }
        self.cpc.devices.get_mut(&number).unwrap().backend =
            Some(vec![("backend", vs("ctci")), ("network", vs(name))]);
    }

    fn line(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        let mut o: BTreeMap<String, String> = BTreeMap::new();
        for a in args {
            match a.split_once('=') {
                Some((k, v)) => {
                    o.insert(k.to_ascii_lowercase(), v.to_string());
                }
                None => self.note(
                    Kind::NotMapped,
                    s,
                    format!("{a}: not an option of the 2703"),
                ),
            }
        }
        let get = |k: &str| o.get(k).map(|v| v.to_ascii_lowercase());
        let term = get("term");
        let control = match (get("lnctl").as_deref(), term.as_deref()) {
            (Some("tele2"), _) | (None, Some("tty")) => "twx",
            (Some("ibm1"), _) | (None, Some("2741" | "rxvt4apl")) => "ibm1",
            (Some("bsc") | None, _) => "bsc",
            (Some(l), _) => {
                self.add(s, set, number, "2703", "2703", 32, Class::Line);
                return self.note(
                    Kind::NoHostSide,
                    s,
                    format!("lnctl={l}: not a terminal control of Ferrite's 2703; not attached"),
                );
            }
        };
        if term.as_deref() == Some("rxvt4apl") {
            self.note(
                Kind::NotMapped,
                s,
                "term=rxvt4apl: Ferrite's 2741 terminal is the 2741's code in UTF-8",
            );
        }
        let dial = get("dial").or_else(|| get("switched"));
        let (switched, autocall) = match dial.as_deref() {
            None | Some("in") => (true, control == "bsc"),
            Some("inout") => (true, true),
            Some("no") => (false, false),
            Some("out") => {
                self.note(
                    Kind::Changed,
                    s,
                    "dial=out: Ferrite's switched line also answers calls (dial=inout)",
                );
                (true, true)
            }
            Some(d) => {
                self.note(
                    Kind::NotMapped,
                    s,
                    format!("dial={d}: not in, out, inout or no"),
                );
                (true, false)
            }
        };
        let lport = o.get("lport").and_then(|p| port(p));
        let bind = o
            .get("lhost")
            .filter(|h| h.as_str() != "*")
            .map(|h| bind_address(h));
        let mut t: Table = Vec::new();
        let mut handled: BTreeSet<&str> = ["lnctl", "term", "dial", "switched", "lport", "lhost"]
            .into_iter()
            .collect();
        match control {
            "bsc" => {
                t.push(("backend", vs("bsc-line")));
                if let Some(p) = lport {
                    t.push(("port", Value::Int(p.into())));
                }
                if let Some(b) = &bind {
                    t.push(("bind", vs(b.clone())));
                }
                if !switched {
                    handled.extend(["rhost", "rport"]);
                    match (o.get("rhost"), o.get("rport").and_then(|p| port(p))) {
                        (Some(h), Some(p)) => t.push(("connect", vs(format!("{h}:{p}")))),
                        _ => self.note(
                            Kind::NotMapped,
                            s,
                            "dial=no without rhost and rport: the line calls nobody",
                        ),
                    }
                }
                if t.len() == 1 && !(switched && autocall) {
                    t.clear();
                    self.note(
                        Kind::NoHostSide,
                        s,
                        "no lport and no rhost: the line's other end has no port; no call comes",
                    );
                }
            }
            _ => {
                let Some(p) = lport else {
                    self.add(s, set, number, "2703", "2703", 32, Class::Line);
                    self.line_hardware(number, control, switched);
                    return self.note(
                        Kind::NoHostSide,
                        s,
                        "no lport: the line's terminal has no port; no call comes",
                    );
                };
                t.push(("backend", vs("telnet-line")));
                t.push(("port", Value::Int(p.into())));
                if let Some(b) = &bind {
                    t.push(("bind", vs(b.clone())));
                }
                handled.extend(["uctrans", "skip", "code"]);
                if get("uctrans").as_deref() == Some("no") {
                    self.note(
                        Kind::Changed,
                        s,
                        "uctrans=no: Ferrite's terminal sends letters in upper case",
                    );
                }
                if control == "twx" {
                    if let Some(skip) = o.get("skip") {
                        let bytes: Option<Vec<String>> = (skip.len() % 2 == 0
                            && skip.chars().all(|c| c.is_ascii_hexdigit()))
                        .then(|| {
                            skip.as_bytes()
                                .chunks(2)
                                .map(|c| String::from_utf8_lossy(c).to_ascii_uppercase())
                                .collect()
                        });
                        match bytes {
                            Some(b) => t.push(("skip", Value::Strs(b))),
                            None => self.note(
                                Kind::NotMapped,
                                s,
                                format!("skip={skip}: not pairs of hexadecimal digits"),
                            ),
                        }
                    }
                    if o.contains_key("code") {
                        self.note(
                            Kind::NotMapped,
                            s,
                            "code=: of a 2741 line, not of a TWX line",
                        );
                    }
                } else {
                    match get("code").as_deref() {
                        None | Some("corr") => t.push(("code", vs("correspondence"))),
                        Some("ebcd") => t.push(("code", vs("ebcd"))),
                        Some(c) => self.note(
                            Kind::NotMapped,
                            s,
                            format!("code={c}: Ferrite's 2741 has correspondence, bcd and ebcd"),
                        ),
                    }
                    if o.contains_key("skip") {
                        self.note(
                            Kind::NotMapped,
                            s,
                            "skip=: Ferrite's skip is a TWX line's; a 2741 line prints what it gets",
                        );
                    }
                }
            }
        }
        for k in o.keys() {
            if !handled.contains(k.as_str()) {
                self.note(
                    Kind::NotMapped,
                    s,
                    format!("{k}=: no option of Ferrite's line or its terminal"),
                );
            }
        }
        let d = self.add(s, set, number, "2703", "2703", 32, Class::Line);
        if control == "ibm1" {
            d.features.push("2741-break");
        }
        if control == "bsc" && switched && autocall {
            d.features.push("autocall");
        }
        if !t.is_empty() {
            d.backend = Some(t);
        }
        self.line_hardware(number, control, switched);
    }

    fn line_hardware(&mut self, number: u16, control: &'static str, switched: bool) {
        let d = self.cpc.devices.get_mut(&number).unwrap();
        d.control = Some(control);
        d.hardware = vec![("terminal_control", vs(control))];
        if !switched {
            d.hardware.push(("switched", Value::Bool(false)));
        }
    }

    fn tcpnje(&mut self, s: &Statement, set: u8, number: u16, args: &[String]) {
        self.add(s, set, number, "2703", "2703", 32, Class::Line);
        self.line_hardware(number, "bsc", false);
        let mut o: BTreeMap<String, String> = BTreeMap::new();
        for (i, a) in args.iter().enumerate() {
            match a.split_once('=') {
                Some((k, v)) => {
                    o.insert(k.to_ascii_uppercase(), v.to_string());
                }
                None if i == 0 && a == "2703" => {}
                None => self.note(Kind::NotMapped, s, format!("{a}: not an option of TCPNJE")),
            }
        }
        let field = |k: &str| o.get(k).cloned();
        let (Some(lnode), Some(rnode), Some(lport), Some(rhost), Some(rport)) = (
            field("LNODE"),
            field("RNODE"),
            field("LPORT").and_then(|p| port(&p)),
            field("RHOST"),
            field("RPORT").and_then(|p| port(&p)),
        ) else {
            return self.note(
                Kind::NoHostSide,
                s,
                "TCPNJE without LNODE, RNODE, LPORT, RHOST and RPORT: attached, no call comes",
            );
        };
        let mut t = vec![
            ("backend", vs("tcpnje")),
            ("lnode", vs(lnode.to_ascii_uppercase())),
            ("rnode", vs(rnode.to_ascii_uppercase())),
            ("lport", Value::Int(lport.into())),
            ("rhost", vs(rhost)),
            ("rport", Value::Int(rport.into())),
        ];
        if let Some(h) = field("LHOST").filter(|h| h != "*") {
            // A tcpnje binds one address, not a name.
            let bind = if is_localhost(&h) { "127.0.0.1" } else { &h };
            t.push(("bind", vs(bind)));
        }
        for k in o.keys() {
            if !["LNODE", "RNODE", "LPORT", "RHOST", "RPORT", "LHOST"].contains(&k.as_str()) {
                self.note(
                    Kind::NotMapped,
                    s,
                    format!("{k}=: no key of Ferrite's tcpnje"),
                );
            }
        }
        self.cpc.devices.get_mut(&number).unwrap().backend = Some(t);
    }

    /// What needs all statements: the CPU, the groups of displays, the
    /// pairs of CTCT, the line sets, the facilities, the load, the ports.
    fn finish(&mut self) {
        // The device server serves a drive whose storage control has a
        // channel-switch feature, or is a 3990 (D135 Q5): each storage
        // control of a drive with an image here gets the one its type
        // has, so that its drives are served; of the FBA drives the 3370
        // (D213 Q6), the others having one path.
        if self.cpc.device_server.is_some() {
            for d in self.cpc.devices.values_mut() {
                let served = |b: &str| b == "ckd" || (b == "fba" && d.unit == "3370");
                let local = d.backend.as_ref().is_some_and(|t| {
                    t.iter()
                        .any(|(k, v)| *k == "backend" && matches!(v, Value::Str(b) if served(b)))
                });
                let feature = match d.cu {
                    "2314" | "3830" => "two-channel-switch",
                    "3880" => "two-channel-switch-pair",
                    _ => continue,
                };
                if local && !d.features.contains(&feature) {
                    d.features.push(feature);
                }
            }
        }
        let version = match self.version.clone() {
            Some(v) => v,
            None => {
                self.general(
                    Kind::Choice,
                    format!(
                        "no CPUVERID -> {VERSION} (Hercules' default would be \
                         {HERCULES_VERSION}): {NOT_HERCULES}"
                    ),
                );
                VERSION.into()
            }
        };
        let serial = self.serial.clone().unwrap_or_else(|| "000001".into());
        let model = self.cpu_model.clone().unwrap_or_else(|| "0586".into());
        self.cpc.cpu_id = format!("{version}{serial}{model}0000");
        self.cpc.model = self.cpu_model.clone();
        let max = ferrite_arch_s370::mp::MAX_CPUS;
        if let Some((n, origin, text)) = self.numcpu.clone() {
            let st = Statement {
                origin,
                text,
                words: Vec::new(),
            };
            if n > max {
                self.note(
                    Kind::Changed,
                    &st,
                    format!("{n} CPUs: Ferrite has {max} at most"),
                );
            }
            self.cpc.cpus = n.min(max);
        }
        if let Some((n, origin, text)) = self.maxcpu.clone()
            && n > self.cpc.cpus
        {
            let st = Statement {
                origin,
                text,
                words: Vec::new(),
            };
            self.note(
                Kind::NotMapped,
                &st,
                "Ferrite has the CPUs of cpus, none to be configured later",
            );
        }
        self.groups();
        self.ctct_pairs();
        self.line_sets();
        // The facilities.
        let mut facilities = std::mem::take(&mut self.facilities);
        // What Hercules' S/370 has without an option (D150 D): the assists
        // for MVS (mvs-assists-3033x requires mvs-assists and
        // dual-address-space, which is standard) and IPM and DXR.
        if self.s370 {
            facilities.splice(
                0..0,
                ["mvs-assists", "mvs-assists-3033x", "hercules-ipm-dxr"].map(String::from),
            );
            self.general(
                Kind::Choice,
                "Hercules' S/370 has the MVS assists and IPM/DXR without an option: the \
                 facilities mvs-assists, mvs-assists-3033x and hercules-ipm-dxr",
            );
        }
        if self.tcpip {
            facilities.push("tcpip".into());
            if self.tcpip_problem_state.is_none() {
                self.general(
                    Kind::Changed,
                    "HERC_TCPIP_EXTENSION without HERC_TCPIP_PROB_STATE: Ferrite's tcpip \
                     serves the problem state too",
                );
            }
        } else if let Some((origin, text)) = self.tcpip_problem_state.clone() {
            let st = Statement {
                origin,
                text,
                words: Vec::new(),
            };
            self.note(
                Kind::NotMapped,
                &st,
                "without HERC_TCPIP_EXTENSION, which installs the instruction",
            );
        }
        if self.diag8 {
            facilities.push("diag8".into());
            // Hercules' scripts that a program starts are not converted
            // (D153 Q3): a directory `scripts` beside the configuration or
            // in the base is named.
            let mut dirs: Vec<PathBuf> = Vec::new();
            for d in [
                self.cpc.files.first().and_then(|f| f.parent()),
                Some(self.base.as_path()),
            ]
            .into_iter()
            .flatten()
            {
                // `scripts` in any case: MVS/CE's are in SCRIPTS.
                let Ok(entries) = std::fs::read_dir(d) else {
                    continue;
                };
                for e in entries.flatten() {
                    let p = e.path();
                    if e.file_name().eq_ignore_ascii_case("scripts")
                        && p.is_dir()
                        && !dirs.contains(&p)
                    {
                        dirs.push(p);
                    }
                }
            }
            let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            let found = match shown.as_slice() {
                [] => String::new(),
                l => format!(", such as those in {},", l.join(" and ")),
            };
            self.general(
                Kind::Choice,
                format!(
                    "DIAGNOSE X'008' (DIAG8CMD ENABLE) gives Ferrite's commands: a program's \
                     `script FILE` runs a Ferrite script, relative to the CPC directory; \
                     Hercules' scripts{found} are not converted"
                ),
            );
        }
        let mut unique = Vec::new();
        for f in facilities {
            if !unique.contains(&f) {
                unique.push(f);
            }
        }
        if let Err(e) = ferrite_arch_s370::facilities(&unique) {
            self.general(
                Kind::Changed,
                format!("the facilities {unique:?}: {e}; none"),
            );
            unique.clear();
        }
        self.cpc.facilities = unique;
        if let Some((origin, text)) = self.shell.clone() {
            if self.diag8 {
                self.cpc.shell = true;
            } else {
                let st = Statement {
                    origin,
                    text,
                    words: Vec::new(),
                };
                self.note(
                    Kind::NotMapped,
                    &st,
                    "without DIAG8CMD ENABLE: Ferrite's sh through DIAGNOSE X'008' needs it",
                );
            }
        }
        self.load();
        if self.integrated.is_none() {
            self.general(
                Kind::Choice,
                "no integrated console (3215-C): no device takes the lines of ferrite run \
                 that begin with /",
            );
        }
        if self.cpc.devices.values().any(|d| d.class == Class::Display) {
            self.general(
                Kind::Choice,
                "the 3270 displays are 3278 model 2 in the IOCP (MODEL=2): a display takes \
                 the size of its TN3270 client, as on Hercules (models 2 to 5 by the terminal \
                 type, an IBM-DYNAMIC client by its query reply); MVS/SP's NIP and TK5's TCAM \
                 displays need a client of model 4 (c3270 -model 3279-4). The IOCP's model is \
                 the size for a dynamic client whose size cannot be taken; a client smaller than \
                 it gets FE0504W",
            );
        }
        // Every 3274 a D unit, whatever the configuration has (D150 B,
        // amended); a B unit only by the user's own `model`.
        if self.cpc.devices.values().any(|d| d.cu == "3274") {
            self.general(
                Kind::Choice,
                "the 3274s are D units (model = \"41D\" in cpc.toml), which take Write \
                 Structured Field as Hercules' 3270s do. VM/370 CE needs B units for its \
                 MODEL=DYNAMIC displays until its HDKD8C takes a D unit's separate channel end \
                 and device end (s390guy/vm370#188): with c3270 on a D unit CP can fail \
                 with PRG006 at a write to a display; set its 3274s to model = \"21B\"",
            );
        }
        if self
            .cpc
            .devices
            .values()
            .any(|d| d.features.contains(&"2741-break"))
        {
            self.general(
                Kind::Choice,
                "the 2703s with 2741 lines have the 2741 Break feature (2741-break), as Hercules' \
                 2703 takes Break",
            );
        }
        if self
            .cpc
            .devices
            .values()
            .any(|d| d.features.contains(&"autocall"))
        {
            self.general(
                Kind::Choice,
                "the 2703s with switched BSC lines have the Autocall feature (autocall), as \
                 Hercules' DIAL=IN lines take Dial",
            );
        }
        if self.emptied {
            self.general(
                Kind::Changed,
                "print and punch files: Ferrite appends to them, Hercules empties them when it \
                 opens them (unless append)",
            );
        }
        let defaults: Vec<String> = Self::listeners(&self.cpc)
            .into_iter()
            .filter(|(b, _, _)| b == "127.0.0.1" || is_localhost(b))
            .map(|(_, _, w)| w)
            .collect();
        if !defaults.is_empty() {
            self.general(
                Kind::Choice,
                "Ferrite listens on localhost where the configuration names no address \
                 (Hercules on all of the host's): this host only, at 127.0.0.1 and, but for a \
                 ctce, ctct or tcpnje, at ::1. Wider: `[tn3270] bind` in \
                 cpc.toml for the TN3270 server, `bind` of the device's entry in emio.toml for \
                 a socket-reader, socket-punch, telnet-line, bsc-line, ctce, ctct or tcpnje",
            );
        }
        if self.options.try_ports {
            self.ports();
        } else {
            self.ports_of_the_import();
        }
    }

    /// A group name of one display is its LU name, of more a group.
    fn groups(&mut self) {
        let mut groups: BTreeMap<String, Vec<u16>> = BTreeMap::new();
        let mut consoles: BTreeMap<String, Vec<u16>> = BTreeMap::new();
        for d in self.cpc.devices.values() {
            match (d.class, &d.group) {
                (Class::Display, Some(g)) => groups.entry(g.clone()).or_default().push(d.number),
                (Class::Console, Some(g)) => consoles.entry(g.clone()).or_default().push(d.number),
                _ => {}
            }
        }
        for (g, numbers) in groups {
            let key = if numbers.len() == 1 && g != "MENU" {
                "lu"
            } else {
                "group"
            };
            for n in numbers {
                let d = self.cpc.devices.get_mut(&n).unwrap();
                d.backend = Some(vec![("backend", vs("tn3270")), (key, vs(g.clone()))]);
            }
        }
        // A telnet console's group (D163): its name if it is the only
        // one, which a client asks for by its terminal type's suffix.
        for (g, numbers) in consoles {
            let key = if numbers.len() == 1 { "lu" } else { "group" };
            for n in numbers {
                if let Some(backend) = self.cpc.devices.get_mut(&n).unwrap().backend.as_mut() {
                    backend.insert(1, (key, vs(g.clone())));
                }
            }
        }
    }

    /// Both addresses of a CTCT pair are ctct, or neither is attached.
    fn ctct_pairs(&mut self) {
        let ctct = |d: &Device| {
            d.backend
                .as_ref()
                .is_some_and(|t| t[0].1 == Value::Str("ctct".into()))
        };
        let lone: Vec<u16> = self
            .cpc
            .devices
            .values()
            .filter(|d| ctct(d))
            .filter(|d| !self.cpc.devices.get(&(d.number ^ 1)).is_some_and(ctct))
            .map(|d| d.number)
            .collect();
        for n in lone {
            let d = self.cpc.devices.get_mut(&n).unwrap();
            d.withheld = d.backend.take();
            let st = Statement {
                origin: d.origin.clone(),
                text: d.statement.clone(),
                words: Vec::new(),
            };
            self.note(
                Kind::NoHostSide,
                &st,
                format!(
                    "device {n:03X}: a CTCT pair is the even address and the odd one after it, \
                     both CTCT; {:03X} is not: not attached",
                    n ^ 1
                ),
            );
        }
    }

    /// The lines of a 2703 line set, an aligned group of eight addresses,
    /// have one terminal control: a line of another is left out.
    fn line_sets(&mut self) {
        let mut first: BTreeMap<(u8, u16), (u16, &'static str)> = BTreeMap::new();
        let mut out = Vec::new();
        for d in self.cpc.devices.values() {
            let Some(c) = d.control else { continue };
            let (n, other) = *first.entry((d.set, d.number & !7)).or_insert((d.number, c));
            if other != c {
                out.push((d.number, n, other, c));
            }
        }
        for (number, n, other, c) in out {
            let d = self.cpc.devices.remove(&number).unwrap();
            let st = Statement {
                origin: d.origin,
                text: d.statement,
                words: Vec::new(),
            };
            self.note(
                Kind::Changed,
                &st,
                format!(
                    "device {number:03X}: a {c} line in the line set of {n:03X}, a {other} line; \
                     the lines of a 2703 line set (eight addresses) have one terminal control: \
                     left out"
                ),
            );
        }
    }

    /// The load device: `--load`, else the run-command file's last IPL;
    /// the load at power-on with `--load-at-power-on` or that IPL (D153
    /// Q1, Q2).
    fn load(&mut self) {
        let ipl = self.ipl.clone();
        if let (Some(_), Some(st)) = (&self.options.load, &ipl) {
            self.note(
                Kind::Changed,
                st,
                "the device of --load is taken, with a load at power-on",
            );
        }
        let at_power_on = self.options.load_at_power_on || ipl.is_some();
        let (text, from) = match (&self.options.load, &ipl) {
            (Some(t), _) => (t.clone(), None),
            (None, Some(st)) => (st.words[1].clone(), Some(st.clone())),
            (None, None) => {
                if self.options.load_at_power_on {
                    self.general(
                        Kind::Changed,
                        "--load-at-power-on without a device to load from (--load, or an IPL \
                         in the run-command file of --rc): no load at power-on",
                    );
                }
                return self.general(
                    Kind::Choice,
                    "no --load: the configuration has no IPL address, so no load profile; \
                     `ferrite run` does not load (profiles/reset/default.toml: load = false)",
                );
            }
        };
        let label = match &from {
            Some(st) => st.words[0].to_ascii_uppercase(),
            None => "--load".to_string(),
        };
        let say = |m: &mut Self, kind: Kind, text: String| match &from {
            Some(st) => m.note(kind, st, text),
            None => m.general(kind, text),
        };
        let Some(n) = u16::from_str_radix(&text, 16).ok().filter(|n| *n <= 0xFFF) else {
            return say(
                self,
                Kind::NotMapped,
                format!("{label} {text}: not a device number of 000 to FFF; no load profile"),
            );
        };
        let why = match self.cpc.devices.get(&n) {
            None => Some("no such device in the configuration".to_string()),
            Some(d) if !matches!(d.class, Class::Dasd | Class::Tape | Class::Reader) => {
                Some(format!("a {}, not a disk, tape or card reader", d.unit))
            }
            Some(d) if d.backend.is_none() && d.class != Class::Reader => {
                Some("the device is not attached, so the load fails".into())
            }
            Some(d) if d.set != 0 => Some("the IPL device must be in channel set 0".into()),
            _ => None,
        };
        self.cpc.load_fails = why.is_some();
        if let Some(why) = why {
            say(self, Kind::Changed, format!("{label} {n:03X}: {why}"));
        }
        self.cpc.load = Some(n);
        self.cpc.load_clear = from.is_some_and(|st| st.words[0].eq_ignore_ascii_case("IPLC"));
        self.cpc.load_at_power_on = at_power_on;
        if !at_power_on {
            self.general(
                Kind::Choice,
                format!(
                    "{label} {n:03X}: profiles/load/default.toml; `ferrite run` waits for the \
                     operator's `load`, as Hercules waits for `ipl` (profiles/reset/default.toml: \
                     load = false; --load-at-power-on loads at power-on)"
                ),
            );
        }
    }

    /// The ports the CPC listens on: (address, port, what). The telnet lines
    /// are grouped as the CPC does it ([`listen::group_telnet_lines`]).
    fn listeners(cpc: &Cpc) -> Vec<(String, u16, String)> {
        let (p, b) = &cpc.tn3270;
        let mut out = vec![(
            b.clone().unwrap_or_else(|| LOCALHOST.into()),
            p.unwrap_or(3270),
            "the TN3270 server".to_string(),
        )];
        if let Some(port) = cpc.device_server {
            out.push(("127.0.0.1".into(), port, "the device server".to_string()));
        }
        for d in cpc.devices.values() {
            let Some(t) = &d.backend else { continue };
            let get = |k: &str| t.iter().find(|(x, _)| *x == k).map(|(_, v)| v.clone());
            let Some(Value::Str(backend)) = get("backend") else {
                continue;
            };
            let (key, default) = match backend.as_str() {
                "socket-reader" | "socket-punch" | "telnet-line" | "bsc-line" => {
                    ("port", LOCALHOST)
                }
                "ctce" | "ctct" | "tcpnje" => ("lport", "127.0.0.1"),
                _ => continue,
            };
            let Some(Value::Int(port)) = get(key) else {
                continue;
            };
            let bind = match get("bind") {
                Some(Value::Str(b)) => b,
                _ => default.into(),
            };
            let what = if backend == "telnet-line" {
                TELNET_LINES.to_string()
            } else {
                format!("device {:03X} ({backend})", d.number)
            };
            out.push((bind, port as u16, what));
        }
        listen::group_telnet_lines(
            out.iter_mut()
                .filter(|(_, _, what)| what == TELNET_LINES)
                .map(|(bind, port, _)| (bind, *port)),
        );
        out
    }

    /// Two listeners of the import on one port.
    fn ports_of_the_import(&mut self) -> Vec<(String, u16)> {
        let listeners = Self::listeners(&self.cpc);
        let mut seen: Vec<(String, u16, String)> = Vec::new();
        let mut distinct = Vec::new();
        for (bind, port, what) in listeners {
            let clash = seen.iter().find(|(b, p, w)| {
                *p == port
                    && overlap(b, &bind)
                    && !(w == TELNET_LINES && what == TELNET_LINES && *b == bind)
            });
            if let Some((_, _, other)) = clash {
                let text = format!("port {port}: {what} and {other} both listen on it");
                self.general(Kind::PortTaken, text);
            } else if !seen.iter().any(|(b, p, _)| *b == bind && *p == port) {
                distinct.push((bind.clone(), port));
            }
            seen.push((bind, port, what));
        }
        distinct
    }

    /// The ports, of the import and on this host.
    fn ports(&mut self) {
        for (bind, port) in self.ports_of_the_import() {
            if let Some(e) = ferrite_system::ports::refused(&bind, port, false) {
                // Many lines of one group are told of once, also with
                // another device between them.
                let mut what: Vec<String> = Vec::new();
                for (b, p, w) in Self::listeners(&self.cpc) {
                    if b == bind && p == port && !what.contains(&w) {
                        what.push(w);
                    }
                }
                let what = what.join(", ");
                self.general(
                    Kind::PortTaken,
                    format!(
                        "port {} of {what}: not free on this host ({e}); \
                         --port-offset <n> or --free-ports moves the ports",
                        listen::address(&bind, port)
                    ),
                );
            }
        }
    }
}

/// The shadow files of the name `sf` that exist, as Hercules numbers
/// them (D133): the character before the last `.` of the file name, or
/// its last one, is the shadow's number, 1 to 8; they are opened up to
/// the first that is missing.
fn shadow_files(base: &Path, sf: &str) -> Vec<PathBuf> {
    let cut = sf.rfind('/').map_or(0, |i| i + 1);
    let name = &sf[cut..];
    let at = match name.rfind('.') {
        Some(dot) if dot > 0 => dot - 1,
        _ => name.len().saturating_sub(1),
    };
    let Some(c) = name[at..].chars().next() else {
        return Vec::new();
    };
    (1..=8)
        .map(|n| {
            format!(
                "{}{}{n}{}",
                &sf[..cut],
                &name[..at],
                &name[at + c.len_utf8()..]
            )
        })
        .map_while(|n| hercules::resolve(&n, base, None))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// A configuration in a scratch directory: its files by name and
    /// text, the first the configuration. The directory goes with the
    /// guard.
    fn scratch(name: &str, files: &[(&str, &str)]) -> Scratch {
        let d = Scratch::new(&format!("map-{name}"));
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }

    fn map(dir: &Path, load: Option<&str>) -> Cpc {
        let options = Options {
            base: Some(dir.to_path_buf()),
            name: "TEST".into(),
            load: load.map(str::to_string),
            try_ports: false,
            ..Options::default()
        };
        import(&dir.join("hercules.cnf"), &options, &|_| None)
    }

    fn text(t: &Option<Table>) -> String {
        t.as_ref()
            .map(|t| {
                t.iter()
                    .map(|(k, v)| format!("{k}={v:?}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    }

    fn notes(c: &Cpc, kind: Kind) -> Vec<String> {
        c.notes
            .iter()
            .filter(|n| n.kind == kind)
            .map(|n| n.text.clone())
            .collect()
    }

    /// A volume: a compressed image of `cylinders` of the type, without
    /// records, small whatever its size.
    fn volume(path: &Path, ty: &str, cylinders: u16) {
        let t = crate::dasd::device_type(ty).unwrap();
        let header = ferrite_media::ckd::Header {
            heads: u32::from(t.geometry.heads),
            track_size: t.track_image,
            device_type: t.geometry.image_type,
            serial: *b"000000000001",
        };
        let f = std::fs::File::create(path).unwrap();
        let image = ferrite_media::ckd::CkdImage::create_compressed(
            f,
            header,
            u32::from(cylinders),
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::Zlib,
        )
        .unwrap();
        drop(image);
    }

    #[test]
    fn the_cpu_statements() {
        let d = scratch(
            "cpu",
            &[(
                "hercules.cnf",
                "ARCHMODE S/370\nCPUSERIAL 134001\nCPUMODEL 0148\nCPUVERID FF\nMAINSIZE 64\n\
                 NUMCPU 2\nMAXCPU 4\nXPNDSIZE 0\nECPSVM YES\nfacility enable HERC_370_EXTENSION\n\
                 facility enable 017_MSA\nFACILITY ENABLE HERC_TCPIP_EXTENSION\n\
                 FACILITY ENABLE HERC_TCPIP_PROB_STATE\nDIAG8CMD ENABLE ECHO\n\
                 SHCMDOPT ENABLE DIAG8\nCNSLPORT 3271\nHTTP PORT 8038\nOSTAILOR QUIET\n\
                 LOADPARM 0120....\nFACILITY ENABLE 044_PFPO\n000C 3505 *\n",
            )],
        );
        let c = map(&d, None);
        assert_eq!(c.cpu_id, "FF13400101480000");
        assert_eq!(c.model.as_deref(), Some("0148"));
        assert_eq!(c.storage, 64);
        assert_eq!(c.cpus, 2);
        assert_eq!(
            c.facilities,
            [
                "mvs-assists",
                "mvs-assists-3033x",
                "hercules-ipm-dxr",
                "vm-assist",
                "vm-timer-assist",
                "hercules-370-extension",
                "message-security-assist",
                "msa-dea",
                "tcpip",
                "diag8"
            ]
        );
        assert!(c.shell);
        assert_eq!(c.tn3270, (Some(3271), None));
        let changed = notes(&c, Kind::Changed).join("\n");
        assert!(!changed.contains("MiB"), "{changed}");
        assert!(!changed.contains("ECPS"), "{changed}");
        let choice = notes(&c, Kind::Choice).join("\n");
        assert!(
            choice.contains("for VM/370 \"cp-assist\", \"expanded-vm-assist\", or for a CP of")
                && choice.contains("(VM/SP, VM/ESA 370) \"cp-assist-vmsp\""),
            "{choice}"
        );
        let not = notes(&c, Kind::NotMapped).join("\n");
        assert!(not.contains("none to be configured later"), "{not}");
        assert!(not.contains("load parameter"), "{not}");
        assert!(not.contains("044_PFPO"), "{not}");
        assert_eq!(notes(&c, Kind::NoEffect).len(), 2);
        // A program's `script` runs Ferrite's scripts (D153 Q3).
        assert!(
            notes(&c, Kind::Choice)
                .iter()
                .any(|n| n.contains("DIAG8CMD ENABLE") && n.contains("not converted")),
        );
    }

    #[test]
    fn the_run_command_file() {
        // D153 Q2: facility and ipl of Hercules' run-command file, after
        // the configuration; the other commands told.
        let d = scratch(
            "rc",
            &[
                (
                    "hercules.cnf",
                    "DEFSYM RDR 00C\nDIAG8CMD ENABLE\n000C 3505 *\n000D 3505 *\n",
                ),
                (
                    "hercules.rc",
                    "* Starting\n  # a comment\nfacility enable herc_tcpip_extension\n\
                     FACILITY ENABLE herc_370_extension\nhao tgt IEA101A\npause ${P:=4}\n\
                     IPL $(RDR) LOADPARM 0120\n",
                ),
                ("scripts/shutdown", "hao tgt X\n"),
            ],
        );
        let with = |load: Option<&str>, at_power_on: bool, rc: Option<&str>| {
            let options = Options {
                base: Some(d.to_path_buf()),
                name: "TEST".into(),
                load: load.map(str::to_string),
                load_at_power_on: at_power_on,
                rc: rc.map(|f| d.join(f)),
                try_ports: false,
            };
            import(&d.join("hercules.cnf"), &options, &|_| None)
        };
        let c = with(None, false, Some("hercules.rc"));
        assert!(
            c.facilities.contains(&"tcpip".to_string())
                && c.facilities.contains(&"hercules-370-extension".to_string()),
            "{:?}",
            c.facilities
        );
        assert_eq!(
            (c.load, c.load_clear, c.load_at_power_on),
            (Some(0x00C), false, true)
        );
        let at = |kind: Kind| -> Vec<(usize, String)> {
            c.notes
                .iter()
                .filter(|n| n.kind == kind)
                .filter_map(|n| n.origin.as_ref().map(|o| (o, n)))
                .filter(|(o, _)| o.file.ends_with("hercules.rc"))
                .map(|(o, n)| (o.line, n.text.clone()))
                .collect()
        };
        let not = at(Kind::NotMapped);
        assert_eq!(not.len(), 2, "{not:?}");
        assert!(not[0].0 == 5 && not[0].1.contains("not run"), "{not:?}");
        assert!(
            not[1].0 == 7 && not[1].1.contains("load parameter"),
            "{not:?}"
        );
        assert_eq!(at(Kind::NoEffect).len(), 1);
        // The configuration's notes come first, the file's after them.
        let last = c.notes.iter().rposition(|n| {
            n.origin
                .as_ref()
                .is_some_and(|o| o.file.ends_with("hercules.cnf"))
        });
        let first = c.notes.iter().position(|n| {
            n.origin
                .as_ref()
                .is_some_and(|o| o.file.ends_with("hercules.rc"))
        });
        assert!(last.is_none_or(|l| first.is_some_and(|f| l < f)));
        // D153 Q3: the scripts beside the configuration are named.
        assert!(
            notes(&c, Kind::Choice)
                .iter()
                .any(|n| n.contains("DIAG8CMD") && n.contains("scripts")),
        );
        // IPLC: a clear load.
        std::fs::write(d.join("clear.rc"), "iplc 00D\n").unwrap();
        let c = with(None, false, Some("clear.rc"));
        assert_eq!(
            (c.load, c.load_clear, c.load_at_power_on),
            (Some(0x00D), true, true)
        );
        // --load wins over the file's IPL, which still loads at power-on.
        let c = with(Some("00D"), false, Some("hercules.rc"));
        assert_eq!((c.load, c.load_at_power_on), (Some(0x00D), true));
        assert!(
            notes(&c, Kind::Changed)
                .iter()
                .any(|n| n.contains("device of --load is taken"))
        );
        // D153 Q1: without the file, --load alone does not load at
        // power-on, unless asked.
        let c = with(Some("00C"), false, None);
        assert_eq!((c.load, c.load_at_power_on), (Some(0x00C), false));
        assert!(
            notes(&c, Kind::Choice)
                .iter()
                .any(|n| n.contains("waits for the operator's `load`"))
        );
        let c = with(Some("00C"), true, None);
        assert_eq!((c.load, c.load_at_power_on), (Some(0x00C), true));
        let c = with(None, true, None);
        assert_eq!((c.load, c.load_at_power_on), (None, false));
        assert!(
            notes(&c, Kind::Changed)
                .iter()
                .any(|n| n.contains("without a device to load from"))
        );
        // A file that cannot be read is told.
        let c = with(None, false, Some("none.rc"));
        assert!(
            notes(&c, Kind::NoFile)
                .iter()
                .any(|n| n.starts_with("--rc ") && n.contains("none.rc"))
        );
    }

    /// CPUVERID FD, Hercules' own, becomes 00 and is told; every other
    /// version is kept and not told (D208 Q1).
    #[test]
    fn the_version_code() {
        let version = |v: &str| {
            let d = scratch(
                "version",
                &[("hercules.cnf", &format!("CPUVERID {v}\n000C 3505 *\n"))],
            );
            let c = map(&d, None);
            let told: Vec<String> = notes(&c, Kind::Choice)
                .into_iter()
                .filter(|n| n.contains("CPUVERID"))
                .collect();
            (c.cpu_id[..2].to_string(), told)
        };
        assert_eq!(
            version("FD"),
            (
                "00".into(),
                vec!["CPUVERID FD -> 00: FD is Hercules' own; Ferrite is not Hercules".into()]
            )
        );
        assert_eq!(version("fd").0, "00");
        for kept in ["FF", "00", "12", "F"] {
            let (v, told) = version(kept);
            assert_eq!(v, format!("{kept:0>2}"));
            assert!(told.is_empty(), "{kept}: {told:?}");
        }
    }

    #[test]
    fn hercules_defaults() {
        let d = scratch("defaults", &[("hercules.cnf", "000C 3505 *\n")]);
        let c = map(&d, None);
        // Without CPUVERID, version 00 in place of Hercules' FD (D208).
        assert_eq!(c.cpu_id, "0000000105860000");
        assert!(notes(&c, Kind::Choice).iter().any(|n| n
            == "no CPUVERID -> 00 (Hercules' default would be FD): FD is Hercules' own; \
                Ferrite is not Hercules"));
        assert_eq!((c.storage, c.cpus), (2, 1));
        // An S/370 without the statement: Hercules' facilities of S/370
        // (D150 D).
        assert_eq!(
            c.facilities,
            ["mvs-assists", "mvs-assists-3033x", "hercules-ipm-dxr"]
        );
        assert!(
            notes(&c, Kind::Choice)
                .iter()
                .any(|n| n.contains("MVS assists and IPM/DXR without an option"))
        );
        assert!(
            notes(&c, Kind::Choice)
                .iter()
                .any(|n| n.contains("no --load"))
        );
    }

    /// VM/370 CE's consoles: the integrated 3215-C at 009 and the 1052 at
    /// 00A for telnet clients without a prompt; a second integrated
    /// console (a 1052-C) and a group of two 3215s for telnet clients,
    /// prompting (D162, D163).
    #[test]
    fn telnet_consoles() {
        let d = scratch(
            "telnet-consoles",
            &[(
                "hercules.cnf",
                "0009 3215-C /\n000A 1052 NOPROMPT\n000B 1052-C\n0020.2 3215 ops 10.0.0.1\n",
            )],
        );
        let c = map(&d, None);
        let dev = |n: u16| &c.devices[&n];
        assert_eq!(text(&dev(0x009).backend), "backend=Str(\"integrated\")");
        assert_eq!((dev(0x00A).unit.as_str(), dev(0x00A).cu), ("1052", "1052"));
        assert_eq!(
            text(&dev(0x00A).backend),
            "backend=Str(\"telnet\") prompt=Bool(false)"
        );
        assert_eq!(dev(0x00B).unit, "1052");
        assert_eq!(
            text(&dev(0x00B).backend),
            "backend=Str(\"telnet\") prompt=Bool(true)"
        );
        for n in [0x020, 0x021] {
            assert_eq!(
                text(&dev(n).backend),
                "backend=Str(\"telnet\") group=Str(\"OPS\") prompt=Bool(true)"
            );
        }
        assert!(notes(&c, Kind::NotModelled).is_empty());
        assert!(notes(&c, Kind::NoHostSide).is_empty());
        assert!(
            notes(&c, Kind::NotMapped)
                .iter()
                .any(|n| n.contains("telnet client from any address"))
        );
    }

    #[test]
    fn consoles_and_displays() {
        let d = scratch(
            "displays",
            &[(
                "hercules.cnf",
                "0009 3215-C / NOPROMPT\n001F 3215-C\n0010 3270 console\n0011 3215 CONS\n\
                 00C0.4 3270 TSO\n00C4 3270 * 10.0.0.1\n00C5 3287\n0400.2 3270\n\
                 0500 3270 menu\n",
            )],
        );
        let c = map(&d, None);
        let dev = |n: u16| &c.devices[&n];
        assert_eq!(text(&dev(0x009).backend), "backend=Str(\"integrated\")");
        // A second integrated console and a 3215: for telnet clients,
        // prompting as Hercules does (D163).
        assert_eq!(
            text(&dev(0x01F).backend),
            "backend=Str(\"telnet\") prompt=Bool(true)"
        );
        assert_eq!(dev(0x01F).unit, "3215");
        assert_eq!(
            text(&dev(0x010).backend),
            "backend=Str(\"tn3270\") lu=Str(\"CONSOLE\")"
        );
        assert_eq!(
            text(&dev(0x011).backend),
            "backend=Str(\"telnet\") lu=Str(\"CONS\") prompt=Bool(true)"
        );
        for n in 0xC0..0xC4 {
            assert_eq!(
                text(&dev(n).backend),
                "backend=Str(\"tn3270\") group=Str(\"TSO\")"
            );
            assert_eq!(
                (dev(n).unit.as_str(), dev(n).model.as_deref()),
                ("3278", Some("2"))
            );
        }
        assert!(dev(0x0C4).backend.is_none());
        assert_eq!(
            text(&dev(0x0C5).backend),
            "backend=Str(\"print-file\") path=Str(\"printers/prt0c5.txt\")"
        );
        assert_eq!(dev(0x0C5).cu, "3274");
        assert!(dev(0x400).backend.is_none());
        // The session menu's name stays a group.
        assert_eq!(
            text(&dev(0x500).backend),
            "backend=Str(\"tn3270\") group=Str(\"MENU\")"
        );
        assert!(notes(&c, Kind::NoHostSide).is_empty());
        let changed = notes(&c, Kind::Changed).join("\n");
        assert!(changed.contains("a second integrated console"), "{changed}");
        assert!(changed.contains("telnet clients"), "{changed}");
        assert_eq!(notes(&c, Kind::NoEffect).len(), 1);
        assert!(
            notes(&c, Kind::NotMapped)
                .iter()
                .any(|n| n.contains("client addresses"))
        );
    }

    /// Every 3274 a D unit, an ECPSVM statement or not (D150 B,
    /// amended); the note says when and how to set a B unit.
    #[test]
    fn every_3274_is_a_d_unit() {
        for ecpsvm in ["ECPSVM YES\n", "ECPSVM LEVEL 20\n", "ECPSVM NO\n", ""] {
            let text = format!("{ecpsvm}0009 3215-C /\n00C0.2 3270\n000C 3505 *\n");
            let d = scratch("ecpsvm", &[("hercules.cnf", text.as_str())]);
            let c = map(&d, None);
            let choice = notes(&c, Kind::Choice).join("\n");
            assert!(
                choice.contains("the 3274s are D units")
                    && choice.contains("model = \"21B\"")
                    && !choice.contains("are B units"),
                "{ecpsvm}: {choice}"
            );
            // The binding names its keys (D150 G).
            assert!(choice.contains("`[tn3270] bind`"), "{choice}");
        }
    }

    #[test]
    fn a_relative_base_gives_absolute_shadow_files() {
        let d = scratch(
            "relative-base",
            &[(
                "hercules.cnf",
                "0152 3330 dasd/h.152 ro sf=shadow/h_*.152\n",
            )],
        );
        std::fs::create_dir_all(d.join("dasd")).unwrap();
        std::fs::create_dir_all(d.join("shadow")).unwrap();
        volume(&d.join("dasd/h.152"), "3330", 2);
        // The scratch directory as a path relative to this test's own
        // directory, as a user's `ferrite import ... --base mvs` gives it.
        let here = std::env::current_dir().unwrap();
        let root = |p: &Path| p.ancestors().last().unwrap().to_path_buf();
        let below = match d.strip_prefix(root(&here)) {
            Ok(below) => below,
            // On another drive of Windows, to which no relative path leads.
            Err(_) if cfg!(windows) => return,
            Err(e) => panic!("{} and {}: {e}", here.display(), d.display()),
        };
        let mut rel = PathBuf::new();
        for _ in here.strip_prefix(root(&here)).unwrap().components() {
            rel.push("..");
        }
        rel.push(below);
        let options = Options {
            base: Some(rel.clone()),
            name: "TEST".into(),
            load: None,
            try_ports: false,
            ..Options::default()
        };
        let c = import(&rel.join("hercules.cnf"), &options, &|_| None);
        let b = text(&c.devices[&0x152].backend);
        let shadow = b
            .split("shadow=Str(\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or_default();
        assert!(
            Path::new(shadow).is_absolute() && shadow.ends_with("shadow/h_*.152"),
            "{b}"
        );
    }

    /// Hercules' names of S/370: VM/SP HPO 4.2's configuration
    /// has `ARCHMODE S/370` and then `archlvl 370`; each is S/370, with
    /// Hercules' facilities of S/370 and no note of another architecture.
    #[test]
    fn hercules_names_of_s370() {
        for (n, statements) in [
            "ARCHMODE S/370\narchlvl 370\n",
            "ARCHLVL 370\n",
            "archmode s370\n",
            "ARCHMODE s/370\n",
        ]
        .into_iter()
        .enumerate()
        {
            let d = scratch(
                &format!("s370-{n}"),
                &[("hercules.cnf", &format!("{statements}000C 3505 *\n"))],
            );
            let c = map(&d, None);
            assert_eq!(
                c.facilities,
                ["mvs-assists", "mvs-assists-3033x", "hercules-ipm-dxr"],
                "{statements}"
            );
            let changed = notes(&c, Kind::Changed).join("\n");
            assert!(
                !changed.contains("the CPC is one"),
                "{statements}: {changed}"
            );
        }
        // Another architecture after S/370: the last statement counts.
        let d = scratch(
            "s370-then-esa",
            &[("hercules.cnf", "ARCHMODE 370\nARCHLVL 390\n000C 3505 *\n")],
        );
        let c = map(&d, None);
        assert!(c.facilities.is_empty());
        assert!(
            notes(&c, Kind::Changed).join("\n").contains("not 390"),
            "{:?}",
            notes(&c, Kind::Changed)
        );
    }

    #[test]
    fn another_architecture_has_no_facilities_of_s370() {
        let d = scratch(
            "esa",
            &[("hercules.cnf", "ARCHMODE ESA/390\n000C 3505 *\n")],
        );
        let c = map(&d, None);
        assert!(c.facilities.is_empty());
    }

    /// `localhost` is 127.0.0.1 and ::1, so that a listener on the one is in
    /// the way of one on the other.
    #[test]
    fn listeners_on_one_port() {
        for (a, b, both) in [
            ("localhost", "LOCALHOST", true),
            ("localhost", "127.0.0.1", true),
            ("localhost", "::1", true),
            ("localhost", "0.0.0.0", true),
            ("localhost", "::", true),
            ("localhost", "192.0.2.1", false),
            ("127.0.0.1", "0.0.0.0", true),
            ("127.0.0.1", "::", true),
            ("127.0.0.1", "::1", false),
            ("::1", "0:0:0:0:0:0:0:1", true),
            ("::1", "0.0.0.0", false),
            ("::1", "::", true),
            ("0.0.0.0", "::", true),
            ("::", "::", true),
            ("192.0.2.1", "192.0.2.1", true),
            ("127.0.0.1", "::ffff:127.0.0.1", true),
            ("::ffff:127.0.0.1", "::ffff:7f00:1", true),
            ("localhost", "::ffff:127.0.0.1", true),
            ("0.0.0.0", "::ffff:127.0.0.1", true),
            ("127.0.0.1", "::ffff:0.0.0.0", true),
            ("::", "::ffff:127.0.0.1", true),
            ("::1", "::ffff:127.0.0.1", false),
            ("::1", "::ffff:0.0.0.0", false),
            ("192.0.2.1", "::ffff:127.0.0.1", false),
        ] {
            assert_eq!((overlap(a, b), overlap(b, a)), (both, both), "{a} {b}");
        }
    }

    #[test]
    fn each_3203_has_its_own_control_unit() {
        let d = scratch(
            "printers-3203",
            &[(
                "hercules.cnf",
                "000E 3203 prt/prt00e.txt\n000F 3203 prt/prt00f.txt\n\
                 0010 1403 prt/prt010.txt\n0011 1403 prt/prt011.txt\n",
            )],
        );
        let units = crate::import::iocp::control_units(&map(&d, None)).unwrap();
        // The devices of a control unit and its UNITADD.
        type Unit = (Vec<u16>, Vec<(u8, u16)>);
        let of = |unit: &str| -> Vec<Unit> {
            let units = units.iter().filter(|u| u.unit == unit);
            units
                .map(|u| (u.devices.clone(), u.ranges.clone()))
                .collect()
        };
        assert_eq!(
            of("3203"),
            [
                (vec![0x00E], vec![(0x0E, 1)]),
                (vec![0x00F], vec![(0x0F, 1)])
            ]
        );
        assert_eq!(of("2821"), [(vec![0x010, 0x011], vec![(0x10, 2)])]);
    }

    #[test]
    fn unit_record() {
        let d = scratch(
            "unit-record",
            &[
                (
                    "hercules.cnf",
                    "000C 3505 3505 sockdev ascii trunc eof\n\
                     001A 3505 localhost:3506 sockdev autopad trunc ebcdic\n\
                     010C 3505 jcl/dummy eof ascii trunc\n001C 3505 jcl/null.jcl\n\
                     001E 3505 jcl/none.jcl eof\n\
                     000D 3525 pch/pch00d.txt ascii\n001D 3525 pch/pch01d.txt\n\
                     000E 1403 prt/prt00e.txt crlf\n000F 3211 1403 sockdev\n\
                     002D 3525 3525 sockdev ascii\n003D 3525 127.0.0.1:3526 sockdev\n\
                     004D 3525 /tmp/punch sockdev\n\
                     0002 3211 prt/prt00e.txt fcb=legacy\n003E 3203 prt/x.txt\n",
                ),
                ("jcl/dummy", "//\n"),
                ("jcl/null.jcl", ""),
            ],
        );
        let c = map(&d, None);
        let b = |n: u16| text(&c.devices[&n].backend);
        assert_eq!(
            b(0x00C),
            "backend=Str(\"socket-reader\") port=Int(3505) eof=Bool(true)"
        );
        assert_eq!(
            b(0x01A),
            "backend=Str(\"socket-reader\") port=Int(3506) bind=Str(\"localhost\") \
             format=Str(\"binary\") eof=Bool(false)"
        );
        let dummy = ferrite_se::config::plain(&std::fs::canonicalize(d.join("jcl/dummy")).unwrap());
        assert_eq!(
            b(0x10C),
            format!(
                "backend=Str(\"card-reader\") path=Str({:?}) eof=Bool(true)",
                dummy.to_string_lossy()
            )
        );
        assert!(b(0x01C).contains("eof=Bool(false)"));
        assert_eq!(b(0x01E), "");
        assert_eq!(
            b(0x00D),
            "backend=Str(\"punch-file\") path=Str(\"punchcards/pch00d.txt\")"
        );
        assert_eq!(
            b(0x01D),
            "backend=Str(\"punch-file\") path=Str(\"punchcards/pch01d.txt\") format=Str(\"binary\")"
        );
        assert_eq!(b(0x02D), "backend=Str(\"socket-punch\") port=Int(3525)");
        assert_eq!(
            b(0x03D),
            "backend=Str(\"socket-punch\") port=Int(3526) bind=Str(\"127.0.0.1\") \
             format=Str(\"binary\")"
        );
        assert_eq!(b(0x04D), "");
        assert_eq!(
            b(0x00E),
            "backend=Str(\"print-file\") path=Str(\"printers/prt00e.txt\")"
        );
        assert_eq!(
            b(0x00F),
            "backend=Str(\"print-file\") path=Str(\"printers/prt00f.txt\")"
        );
        // Hercules' file of another printer: a name of its own here.
        assert_eq!(
            b(0x002),
            "backend=Str(\"print-file\") path=Str(\"printers/prt00e-002.txt\")"
        );
        assert_eq!(
            b(0x03E),
            "backend=Str(\"print-file\") path=Str(\"printers/x.txt\")"
        );
        assert_eq!(c.devices[&0x002].cu, "3811");
        assert_eq!(c.devices[&0x03E].cu, "3203");
        assert_eq!(c.devices[&0x00E].cu, "2821");
        // The 1403 with the UCS feature (D193 Q3); the 3211 has no such key.
        let h = |n: u16| text(&Some(c.devices[&n].hardware.clone()));
        assert_eq!(h(0x00E), "ucs=Bool(true)");
        assert_eq!(h(0x00F), "");
        assert_eq!(
            notes(&c, Kind::Choice)
                .iter()
                .filter(|n| n.contains("the 1403 with the UCS feature (ucs = true)"))
                .count(),
            1
        );
        assert_eq!(notes(&c, Kind::NoFile).len(), 1);
        assert_eq!(notes(&c, Kind::NotModelled).len(), 0);
        let not = notes(&c, Kind::NotMapped).join("\n");
        assert!(not.contains("crlf") && not.contains("fcb=legacy"), "{not}");
        assert!(
            notes(&c, Kind::Changed)
                .iter()
                .any(|n| n.contains("sockdev"))
        );
        assert!(
            notes(&c, Kind::Changed)
                .iter()
                .any(|n| n.contains("Ferrite appends"))
        );
        assert_eq!(
            c.output_directories().into_iter().collect::<Vec<_>>(),
            ["printers", "punchcards"]
        );
    }

    #[test]
    fn disks() {
        let d = scratch(
            "dasd",
            &[(
                "hercules.cnf",
                "0148 3350 dasd/mvsres.148\n0190 3390 dasd/w.190 cu=3880\n\
                 0380 3380 dasd/a.380 cu=3990\n0381 3380 dasd/b.381\n\
                 0152 3330 dasd/h.152 ro sf=shadow/h_*.152\n0153 3330 dasd/j.153 ro\n\
                 0158 3330 dasd/k.158 sf=shadow/k_1.158\n0159 3330 dasd/m.159 sf=nodir/m_*.159\n\
                 0160 3340 dasd/page00.160\n0161 3340 dasd/p35.161 cu=3880\n\
                 0170 3375 dasd/work.170\n0171 3375 dasd/big.171\n0154 3330 localhost:3990:0154\n\
                 0155 3330 dasd/none.155\n0156 3350 dasd/w.190\n0157 3330 dasd/big.157 cu=3880\n\
                 0390 3390 dasd/w.190 fulltrackio ser=000000000001\n\
                 0382 3380 dasd/e.382 cu=3880\n0383 3380 C:\\vol\\a.383\n",
            )],
        );
        std::fs::create_dir_all(d.join("dasd")).unwrap();
        std::fs::create_dir_all(d.join("shadow")).unwrap();
        volume(&d.join("dasd/mvsres.148"), "3350", 2);
        volume(&d.join("dasd/w.190"), "3390", 1200);
        volume(&d.join("dasd/a.380"), "3380", 2);
        volume(&d.join("dasd/b.381"), "3380", 2);
        volume(&d.join("dasd/h.152"), "3330", 2);
        volume(&d.join("dasd/j.153"), "3330", 2);
        volume(&d.join("dasd/k.158"), "3330", 2);
        volume(&d.join("dasd/m.159"), "3330", 2);
        volume(&d.join("dasd/page00.160"), "3340-70", 698);
        volume(&d.join("dasd/p35.161"), "3340-35", 349);
        volume(&d.join("dasd/work.170"), "3375", 960);
        volume(&d.join("dasd/big.171"), "3375", 963);
        volume(&d.join("dasd/big.157"), "3330-11", 500);
        volume(&d.join("dasd/e.382"), "3380", 1772);
        std::fs::write(d.join("shadow/h_1.152"), "x").unwrap();
        // Shadow files are opened up to the first that is missing.
        std::fs::write(d.join("shadow/h_3.152"), "x").unwrap();
        let c = map(&d, Some("148"));
        let dev = |n: u16| &c.devices[&n];
        let abs = |f: &str| {
            ferrite_se::config::plain(&std::fs::canonicalize(d.join(f)).unwrap())
                .to_string_lossy()
                .to_string()
        };
        assert_eq!(
            text(&dev(0x148).backend),
            format!(
                "backend=Str(\"ckd\") path=Str({:?})",
                abs("dasd/mvsres.148")
            )
        );
        assert_eq!((dev(0x148).cu, dev(0x190).cu), ("3880", "3990"));
        assert_eq!((dev(0x380).cu, dev(0x381).cu), ("3990", "3880"));
        // A 3380-E is on a 3990 (D131).
        assert_eq!(dev(0x382).cu, "3990");
        assert!(dev(0x382).backend.is_some());
        // sf= and ro as D133's shadow and readonly; ro alone the drive
        // read-only (D141).
        let b152 = text(&dev(0x152).backend);
        assert!(
            b152.contains("shadow=Str(")
                && b152.contains("shadow/h_*.152")
                && b152.ends_with("readonly=Bool(true)"),
            "{b152}"
        );
        let b158 = text(&dev(0x158).backend);
        assert!(
            b158.contains("shadow/k_1.158") && !b158.contains("readonly"),
            "{b158}"
        );
        let b153 = text(&dev(0x153).backend);
        assert!(
            dev(0x153).withheld.is_none()
                && b153.ends_with("readonly=Bool(true)")
                && !b153.contains("shadow"),
            "{b153}"
        );
        // The 3340 on a 3830, or a 3880 by cu=; the 3375 on a 3880.
        assert_eq!(
            (dev(0x160).cu, dev(0x161).cu, dev(0x170).cu),
            ("3830", "3880", "3880")
        );
        assert!(dev(0x160).backend.is_some() && dev(0x161).backend.is_some());
        assert!(dev(0x170).backend.is_some());
        assert_eq!(dev(0x160).model, None);
        // A drive of another CPC's device server: ckd-remote (D135), the
        // device number the same, so not written.
        assert_eq!(
            dev(0x154).backend,
            Some(vec![
                ("backend", vs("ckd-remote")),
                ("server", vs("localhost:3990"))
            ])
        );
        assert!(dev(0x155).backend.is_none());
        // A 3390 image is no 3350's.
        assert!(dev(0x156).backend.is_none());
        assert_eq!(dev(0x157).model.as_deref(), Some("11"));
        assert!(dev(0x157).backend.is_some());
        // The 3330 on a 3830, or a 3880 by cu= (D206).
        assert_eq!((dev(0x152).cu, dev(0x157).cu), ("3830", "3880"));
        assert_eq!(dev(0x160).unit, "3340");
        assert_eq!(c.load, Some(0x148));
        let choice = notes(&c, Kind::Choice).join("\n");
        assert!(
            choice.contains("sf=shadow/h_*.152")
                && choice.contains("1 shadow file(s) read")
                && choice.contains("the writes go to ")
                && choice.contains("h_1.152"),
            "{choice}"
        );
        assert!(
            choice.contains("sf=shadow/k_1.158")
                && choice.contains("the writes go to the base, as on Hercules"),
            "{choice}"
        );
        let host = notes(&c, Kind::NoHostSide).join("\n");
        assert!(!host.contains("ro without sf="), "{host}");
        assert!(
            choice.contains("ro without sf=: the drive is read-only"),
            "{choice}"
        );
        assert!(
            choice.contains("localhost:3990:0154: a drive of another Ferrite CPC's device server")
                && choice.contains("power on the CPC that serves it first"),
            "{choice}"
        );
        let changed = notes(&c, Kind::Changed).join("\n");
        assert!(
            changed.contains("cu=3880: Ferrite's 3390 is on a 3990"),
            "{changed}"
        );
        // A 3390 of 1200 cylinders is a model 3 by its size (D131): no
        // note.
        assert!(!changed.contains("1200 cylinders"), "{changed}");
        assert!(
            changed.contains("1772 cylinders, more than a 3380 model A"),
            "{changed}"
        );
        assert!(!changed.contains("cu=3990"), "{changed}");
        // Without cu=, a note where Hercules' default storage control is
        // not Ferrite's: the 3350s at 148 and 156 and the 3390 at 390,
        // not the 3330s, 3340, 3375s and 3380s (H222). A choice, not a
        // warning.
        assert!(
            choice
                .contains("no cu=: Ferrite's 3350 is on a 3880; Hercules' default would be a 3830")
                && choice.contains(
                    "no cu=: Ferrite's 3390 is on a 3990; Hercules' default would be a \
                 2107"
                ),
            "{choice}"
        );
        assert_eq!(
            (
                choice.matches("no cu=: Ferrite's 3350").count(),
                choice.matches("no cu=").count()
            ),
            (2, 3),
            "{choice}"
        );
        assert!(!changed.contains("no cu="), "{changed}");
        let file = notes(&c, Kind::NoFile).join("\n");
        assert!(
            file.contains("none.155") && file.contains("not a 3350 image"),
            "{file}"
        );
        assert!(
            file.contains("nodir") && file.contains("not there"),
            "{file}"
        );
        // A 3375 larger than its model (962) is not attached: power-on
        // would refuse it (D134).
        assert!(dev(0x171).backend.is_none());
        assert!(
            file.contains("big.171") && file.contains("larger than"),
            "{file}"
        );
        // A path of Windows is no shared device server's.
        assert!(file.contains("a.383: no such file"), "{file}");
        // The 3340 and the 3375 are modelled now.
        assert!(notes(&c, Kind::NotModelled).is_empty());
        assert_eq!(notes(&c, Kind::NoEffect).len(), 1);
    }

    #[test]
    fn tapes_and_channel_to_channel() {
        let d = scratch(
            "tape-ctc",
            &[
                (
                    "hercules.cnf",
                    "0480.2 3420 *\n0580 3420 tapes/a.het ro compress=0 maxsizeM=170\n\
                     0470 3480 *\n0500 CTCE 30882 127.0.0.1 30880\n\
                     attach 501 ctce 33500 localhost 34500\n\
                     0610 3088 CTCT 17610 127.0.0.1 18610 1024\n0611 CTCT 17611 127.0.0.1 18611\n\
                     0620 CTCT 17620 127.0.0.1 18620\n0E20.2 CTCI 192.168.200.1 192.168.200.2\n\
                     0E40 CTCE 0E40=192.168.1.200\n0E50 LCS -n /dev/net/tun 10.1.1.1\n",
                ),
                ("tapes/a.het", ""),
            ],
        );
        let c = map(&d, None);
        let b = |n: u16| text(&c.devices[&n].backend);
        assert_eq!(b(0x480), "");
        assert!(b(0x580).ends_with("readonly=Bool(true) compress=Bool(false)"));
        // The 3480 on its control unit, no cartridge (D136).
        assert_eq!(c.devices[&0x470].unit, "3480");
        assert_eq!(b(0x470), "");
        assert_eq!(
            b(0x500),
            "backend=Str(\"ctce\") lport=Int(30882) rhost=Str(\"127.0.0.1\") rport=Int(30880)"
        );
        assert_eq!(
            b(0x501),
            "backend=Str(\"ctce\") lport=Int(33500) rhost=Str(\"localhost\") rport=Int(34500)"
        );
        assert_eq!(
            b(0x610),
            "backend=Str(\"ctct\") lport=Int(17610) rhost=Str(\"127.0.0.1\") rport=Int(18610) \
             bufsize=Int(1024)"
        );
        assert!(b(0x611).starts_with("backend=Str(\"ctct\")"));
        // A CTCT alone.
        assert_eq!(b(0x620), "");
        assert!(c.devices[&0x620].withheld.is_some());
        assert_eq!(b(0xE20), "backend=Str(\"ctci\") network=Str(\"ctcie20\")");
        assert_eq!(b(0xE21), b(0xE20));
        assert_eq!(
            c.networks,
            [Network {
                name: "ctcie20".into(),
                guest: "192.168.200.1".into(),
                host: "192.168.200.2".into()
            }]
        );
        assert_eq!(b(0xE40), "");
        assert!(!c.devices.contains_key(&0xE50));
        assert!(
            notes(&c, Kind::NotMapped)
                .iter()
                .any(|n| n.contains("maxsizeM"))
        );
        // LCS, a device of Hercules' own.
        assert_eq!(notes(&c, Kind::NotModelled).len(), 1);
    }

    #[test]
    fn lines_of_the_2703() {
        let d = scratch(
            "lines",
            &[(
                "hercules.cnf",
                "0670 2703 dial=in lport=37801 lnctl=bsc\n\
                 0671 2703 lport=3780 rhost=localhost rport=3781 dial=no\n\
                 0680 2703 dial=in lport=33351 lnctl=tele2 uctrans=yes term=tty skip=88C9DF\n\
                 0688 2703 dial=IN lport=27411 lnctl=ibm1 term=2741 skip=5EDE code=corr\n\
                 0689 2703 dial=in lport=27412 lnctl=ibm1 term=2741 code=ebcd iskip=0A\n\
                 0684 2703 dial=in lport=33352 lnctl=ibm1 term=2741\n\
                 0602 TCPNJE 2703 LNODE=SYSA RNODE=sysb LPORT=1175 RPORT=1175 RHOST=10.10.10.10\n\
                 0660 3705 lport=37051 locncpnm=N07\n",
            )],
        );
        let c = map(&d, None);
        let b = |n: u16| text(&c.devices[&n].backend);
        let h = |n: u16| text(&Some(c.devices[&n].hardware.clone()));
        assert_eq!(b(0x670), "backend=Str(\"bsc-line\") port=Int(37801)");
        assert_eq!(h(0x670), "terminal_control=Str(\"bsc\")");
        assert_eq!(c.devices[&0x670].features, ["autocall"]);
        assert_eq!(
            b(0x671),
            "backend=Str(\"bsc-line\") port=Int(3780) connect=Str(\"localhost:3781\")"
        );
        assert_eq!(
            h(0x671),
            "terminal_control=Str(\"bsc\") switched=Bool(false)"
        );
        assert_eq!(
            b(0x680),
            "backend=Str(\"telnet-line\") port=Int(33351) skip=Strs([\"88\", \"C9\", \"DF\"])"
        );
        assert_eq!(h(0x680), "terminal_control=Str(\"twx\")");
        assert_eq!(
            b(0x688),
            "backend=Str(\"telnet-line\") port=Int(27411) code=Str(\"correspondence\")"
        );
        assert_eq!(c.devices[&0x688].features, ["2741-break"]);
        assert!(b(0x689).ends_with("code=Str(\"ebcd\")"));
        // A 2741 line in the line set of a TWX line.
        assert!(!c.devices.contains_key(&0x684));
        assert_eq!(
            b(0x602),
            "backend=Str(\"tcpnje\") lnode=Str(\"SYSA\") rnode=Str(\"SYSB\") lport=Int(1175) \
             rhost=Str(\"10.10.10.10\") rport=Int(1175)"
        );
        assert_eq!(
            h(0x602),
            "terminal_control=Str(\"bsc\") switched=Bool(false)"
        );
        assert_eq!(c.devices[&0x660].unit, "3705");
        let not = notes(&c, Kind::NotMapped).join("\n");
        assert!(
            not.contains("skip=: Ferrite's skip is a TWX line's"),
            "{not}"
        );
        assert!(not.contains("iskip="), "{not}");
        assert!(
            notes(&c, Kind::Changed)
                .iter()
                .any(|n| n.contains("line set of 680"))
        );
    }

    #[test]
    fn ports_taken_within_the_import() {
        let d = scratch(
            "ports",
            &[(
                "hercules.cnf",
                "CNSLPORT 3505\n000C 3505 3505 sockdev\n0680 2703 lport=4000 term=tty dial=in\n\
                 0681 2703 lport=4000 term=tty dial=in\n0670 2703 lport=4000 lnctl=bsc dial=in\n",
            )],
        );
        let c = map(&d, None);
        let taken = notes(&c, Kind::PortTaken);
        assert_eq!(taken.len(), 2, "{taken:?}");
        assert!(taken[0].contains("port 3505"));
        assert!(taken[1].contains("port 4000") && taken[1].contains("device 670"));
    }

    /// Telnet lines of one port on 127.0.0.1 and ::1, however it is
    /// written, are one group where one of the port is on `localhost`: they
    /// are not in each other's way, and no address of theirs is looked for
    /// that the host may not have. Without one on `localhost` they are
    /// listeners of their own.
    #[test]
    fn telnet_lines_on_localhost_are_one_group() {
        const LONG: &str = "0:0:0:0:0:0:0:1";
        for (binds, clashes) in [
            (&["127.0.0.1", "::1", LONG, "LOCALHOST"][..], 0),
            (&["127.0.0.1", "::1"], 0),
            (&["::1", "::1"], 0),
            (&["::1", LONG], 1),
            (&["localhost", "0.0.0.0"], 1),
        ] {
            let lines: String = binds
                .iter()
                .enumerate()
                .map(|(n, b)| format!("068{n} 2703 lport=4000 lhost={b} term=tty dial=in\n"))
                .collect();
            let d = scratch("telnet-group", &[("hercules.cnf", &lines)]);
            let taken = notes(&map(&d, None), Kind::PortTaken);
            assert_eq!(taken.len(), clashes, "{binds:?}: {taken:?}");
        }
        // The group's port is tried as `localhost`, which a host without
        // ::1 has too.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let lines = format!(
            "0680 2703 lport={port} term=tty dial=in\n\
             0681 2703 lport={port} lhost=::1 term=tty dial=in\n"
        );
        let d = scratch("telnet-group", &[("hercules.cnf", &lines)]);
        let options = Options {
            base: Some(d.to_path_buf()),
            name: "TEST".into(),
            try_ports: true,
            ..Options::default()
        };
        let c = import(&d.join("hercules.cnf"), &options, &|_| None);
        let taken = notes(&c, Kind::PortTaken);
        assert!(
            !taken.iter().any(|n| n.contains(&port.to_string())),
            "{taken:?}"
        );
        // On a host with ::1 the import would say nothing of a try of ::1
        // alone either: so this looks at the addresses themselves.
        let group = (LOCALHOST.to_string(), port, TELNET_LINES.to_string());
        let on_port: Vec<_> = Mapper::listeners(&c)
            .into_iter()
            .filter(|(_, p, _)| *p == port)
            .collect();
        assert_eq!(on_port, [group.clone(), group]);
    }

    /// The import takes the telnet lines to listen where the CPC has them
    /// listen after a power-on reset of what was imported. No port is
    /// opened, so that a host without ::1 compares them too.
    #[test]
    fn telnet_lines_listen_where_the_cpc_has_them() {
        // The IOCP asks for a card reader.
        let mut configuration = "000C 3505\n".to_string();
        let mut number = 0x680;
        for (port, binds) in [
            (4000, &["127.0.0.1", "::1", "0:0:0:0:0:0:0:1", ""][..]),
            (4001, &["LOCALHOST", "::1", "::ffff:127.0.0.1", "127.0.0.2"]),
            (4002, &["127.0.0.1", "::1", "127.0.0.1"]),
            (4003, &["0.0.0.0", "localhost", "127.0.0.1"]),
        ] {
            for bind in binds {
                let host = if bind.is_empty() { "" } else { "lhost=" };
                configuration +=
                    &format!("{number:04X} 2703 lport={port} {host}{bind} term=tty dial=in\n");
                number += 1;
            }
        }
        let d = scratch("telnet-cpc", &[("hercules.cnf", &configuration)]);
        let c = map(&d, None);
        let import: Vec<(String, u16)> = Mapper::listeners(&c)
            .into_iter()
            .filter(|(_, _, what)| what == TELNET_LINES)
            .map(|(bind, port, _)| (bind, port))
            .collect();

        let units = crate::import::iocp::control_units(&c).unwrap();
        let cpc = d.join("cpc");
        for (name, text) in crate::import::files(&c, &units, &d.join("hercules.cnf")) {
            let path = cpc.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let cpc = ferrite_se::config::CpcDirectory::open(&cpc).unwrap();
        let on = crate::power_on_reset(&cpc, "default", std::sync::mpsc::channel().0).unwrap();
        // By device number, as the import has them.
        let lines: BTreeMap<u16, (String, u16)> = on
            .telnet_lines
            .iter()
            .flat_map(|g| {
                g.lines
                    .iter()
                    .map(|(n, _, _)| (*n, (g.bind.clone(), g.port)))
            })
            .collect();
        assert_eq!(import, lines.into_values().collect::<Vec<_>>());

        // Both have the groups, and not both none.
        let one = |bind: &str, port| (bind.to_string(), port);
        assert_eq!(
            import,
            [
                one("localhost", 4000),
                one("localhost", 4000),
                one("localhost", 4000),
                one("localhost", 4000),
                one("localhost", 4001),
                one("localhost", 4001),
                one("::ffff:127.0.0.1", 4001),
                one("127.0.0.2", 4001),
                one("127.0.0.1", 4002),
                one("::1", 4002),
                one("127.0.0.1", 4002),
                one("0.0.0.0", 4003),
                one("localhost", 4003),
                one("localhost", 4003),
            ]
        );
    }

    /// Where a port is not free on this host, FE0607W names who wants it
    /// each once, in the order of their first device: here the telnet lines
    /// have a card reader between them.
    #[test]
    fn a_taken_port_names_each_listener_once() {
        let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        let d = scratch(
            "taken-once",
            &[(
                "hercules.cnf",
                &format!(
                    "0680 2703 lport={port} term=tty dial=in\n\
                     0681 3505 {port} sockdev\n\
                     0682 2703 lport={port} term=tty dial=in\n"
                ),
            )],
        );
        let options = Options {
            base: Some(d.to_path_buf()),
            name: "TEST".into(),
            try_ports: true,
            ..Options::default()
        };
        let c = import(&d.join("hercules.cnf"), &options, &|_| None);
        let taken = notes(&c, Kind::PortTaken);
        let told = format!(
            "port localhost:{port} of the telnet lines, device 681 (socket-reader): not free on"
        );
        assert_eq!(
            taken.iter().filter(|n| n.contains(&told)).count(),
            1,
            "{taken:?}"
        );
    }

    /// `SHRDPORT` is the device server (D135 Q7), and each storage control
    /// of a drive with an image gets a channel-switch feature, so that its
    /// drives are served (Q5): the 2314 and the 3830 two-channel-switch,
    /// the 3880 two-channel-switch-pair (a 3370's too, D213 Q6; not a
    /// 0671's), the 3990 none. A drive of another
    /// CPC's server, `host[:port[:devnum]]`, is ckd-remote, with the port
    /// 3990 and its own number unless given (an IPv4 address alone is a
    /// server's, a name alone a file's); a bad port or number is not
    /// attached.
    #[test]
    fn the_device_server_and_its_drives() {
        let d = scratch(
            "shrdport",
            &[(
                "hercules.cnf",
                "SHRDPORT 3991\n0148 3350 dasd/a.148\n0150 3330 dasd/b.150\n\
                 0390 3390 dasd/c.390\n0220 2314 dasd/d.220\n0250 3350 sysa:3990\n\
                 0251 3350 sysa:3992\n0252 3350 sysa:3990:0148 ro\n0253 3350 127.0.0.1\n\
                 0254 3350 sysa:99999:0148\n0255 3350 sysa:3990:1000\n0256 3350 sysa\n\
                 0280 3380 sysa:3990:0280\n0281 3380 sysa:3990:0281 cu=3880\n\
                 0170 3370 dasd/e.170\n0190 0671 dasd/f.190\n",
            )],
        );
        std::fs::create_dir_all(d.join("dasd")).unwrap();
        for f in ["dasd/e.170", "dasd/f.190"] {
            std::fs::write(d.join(f), vec![0u8; 1000 * 512]).unwrap();
        }
        volume(&d.join("dasd/a.148"), "3350", 2);
        volume(&d.join("dasd/b.150"), "3330", 2);
        volume(&d.join("dasd/c.390"), "3390", 2);
        volume(&d.join("dasd/d.220"), "2314", 2);
        let c = map(&d, None);
        let dev = |n: u16| &c.devices[&n];
        assert_eq!(c.device_server, Some(3991));
        assert_eq!(dev(0x148).features, ["two-channel-switch-pair"]);
        assert_eq!(dev(0x150).features, ["two-channel-switch"]);
        assert_eq!(dev(0x220).features, ["two-channel-switch"]);
        assert!(dev(0x390).features.is_empty());
        // The 3370's 3880 too (D213 Q6); the 0671 has one path.
        assert_eq!(dev(0x170).features, ["two-channel-switch-pair"]);
        assert!(dev(0x190).features.is_empty());
        let remote = |n: u16| dev(n).backend.clone().unwrap();
        assert_eq!(
            remote(0x250),
            vec![("backend", vs("ckd-remote")), ("server", vs("sysa:3990"))]
        );
        assert_eq!(remote(0x251)[1], ("server", vs("sysa:3992")));
        assert_eq!(
            remote(0x252),
            vec![
                ("backend", vs("ckd-remote")),
                ("server", vs("sysa:3990")),
                ("device", vs("148"))
            ]
        );
        assert_eq!(remote(0x253)[1], ("server", vs("127.0.0.1:3990")));
        // A 3380 served is on a 3990, which takes every model of the
        // server's image (D131), unless cu= names the 3880.
        assert_eq!((dev(0x280).cu, dev(0x281).cu), ("3990", "3880"));
        let changed = notes(&c, Kind::Changed).join("\n");
        assert!(
            changed.contains("sysa:3990:0280: on a 3990, which attaches every 3380 model")
                && !changed.contains("sysa:3990:0281"),
            "{changed}"
        );
        // A drive served elsewhere needs no feature here.
        assert!(dev(0x250).features.is_empty());
        assert!(dev(0x254).backend.is_none() && dev(0x255).backend.is_none());
        // A host's name alone is a file's name: only an address alone is a
        // server's.
        assert!(dev(0x256).backend.is_none());
        let host = notes(&c, Kind::NoHostSide).join("\n");
        assert!(
            host.contains("sysa:99999:0148: not host:port:devnum")
                && host.contains("sysa:3990:1000: not host:port:devnum"),
            "{host}"
        );
        let choice = notes(&c, Kind::Choice).join("\n");
        assert!(
            choice.contains("the device server on port 3991")
                && choice.contains("its 3370s with fba-remote")
                && choice.contains("channel-switch feature"),
            "{choice}"
        );
        let not = notes(&c, Kind::NotMapped).join("\n");
        assert!(not.contains("sf= and ro of a drive served"), "{not}");
        // The port is the device server's.
        assert!(
            c.notes
                .iter()
                .all(|n| !n.text.contains("both listen on it")),
            "{:?}",
            c.notes
        );
        // cpc.toml: the server, on this host only, and the features.
        let units = crate::import::iocp::control_units(&c).unwrap();
        let files = crate::import::files(&c, &units, &d.join("hercules.cnf"));
        let cpc = &files.iter().find(|(n, _)| n == "cpc.toml").unwrap().1;
        assert!(
            cpc.contains("\n[device-server]\nport = 3991\nbind = \"127.0.0.1\"\n"),
            "{cpc}"
        );
        assert!(cpc.contains("bind = \"localhost\"\n"), "{cpc}");
        assert!(
            cpc.contains("features = [\"two-channel-switch-pair\"]"),
            "{cpc}"
        );
        assert!(cpc.contains("features = [\"two-channel-switch\"]"), "{cpc}");
        let emio = &files.iter().find(|(n, _)| n == "emio.toml").unwrap().1;
        assert!(
            emio.contains("backend = \"ckd-remote\"\nserver = \"sysa:3990\"\ndevice = \"148\""),
            "{emio}"
        );
    }

    /// A 3370 of another CPC's device server, `host[:port[:devnum]]`, is
    /// fba-remote (D213) on a 3880 that needs no feature here, as a
    /// ckd-remote drive is; `host:port:devnum`, which Hercules refuses for
    /// an FBA device (HHC00501E), is taken and said; `sf=`, `ro`, `origin`
    /// and `numblks` are the server's; the other FBA drives are not
    /// served.
    #[test]
    fn the_3370s_of_a_device_server() {
        let d = scratch(
            "shrdfba",
            &[(
                "hercules.cnf",
                "0300 3370 sysa:3990\n0301 3370 sysa:3990:0300 ro\n0302 3370 10.0.0.1\n\
                 0303 3310 sysa:3990\n0304 3370 sysa:99999\n0305 3370 sysa:3991:0305 0 1000\n",
            )],
        );
        let c = map(&d, None);
        let dev = |n: u16| &c.devices[&n];
        let remote = |n: u16| dev(n).backend.clone().unwrap();
        assert_eq!(
            remote(0x300),
            vec![("backend", vs("fba-remote")), ("server", vs("sysa:3990"))]
        );
        assert_eq!(
            remote(0x301),
            vec![
                ("backend", vs("fba-remote")),
                ("server", vs("sysa:3990")),
                ("device", vs("300"))
            ]
        );
        assert_eq!(remote(0x302)[1], ("server", vs("10.0.0.1:3990")));
        assert_eq!(
            remote(0x305),
            vec![("backend", vs("fba-remote")), ("server", vs("sysa:3991"))]
        );
        assert_eq!((dev(0x300).unit.as_str(), dev(0x300).cu), ("3370", "3880"));
        assert!(dev(0x300).features.is_empty() && dev(0x300).model.is_none());
        assert!(dev(0x303).backend.is_none() && dev(0x304).backend.is_none());
        let choice = notes(&c, Kind::Choice).join("\n");
        assert!(
            choice
                .contains("sysa:3990: a drive of another Ferrite CPC's device server (fba-remote)")
                && choice.contains("type and blocks at its power-on reset"),
            "{choice}"
        );
        assert!(
            choice.contains("sysa:3990:0300: host:port:devnum, which Hercules refuses for an FBA device (HHC00501E)")
                && choice.contains("sysa:3991:0305: host:port:devnum"),
            "{choice}"
        );
        // ro of a drive served is the server's, not the read-only 3370 of
        // D141.
        assert!(!choice.contains("ro: Hercules refuses it"), "{choice}");
        let not = notes(&c, Kind::NotMapped).join("\n");
        assert!(
            not.contains("sf= and ro of a drive served")
                && not.contains("origin and numblks of a drive served"),
            "{not}"
        );
        assert!(
            notes(&c, Kind::NotModelled)
                .join("\n")
                .contains("sysa:3990: a drive of another CPC's device server: Ferrite serves the 3370 of the FBA drives only"),
            "{:?}",
            c.notes
        );
        assert!(
            notes(&c, Kind::NoHostSide)
                .join("\n")
                .contains("sysa:99999: not host:port:devnum"),
            "{:?}",
            c.notes
        );
    }

    #[test]
    fn statements_not_mapped_and_devices_twice() {
        let d = scratch(
            "statements",
            &[(
                "hercules.cnf",
                "ARCHLVL ESA/390\nSHRDPORT 3990\nTZOFFSET -0500\nTZOFFSET +0000\n\
                 SYSEPOCH 1900\nFOO BAR\n000C 3505 *\n\
                 000C 3505 *\n1000 3270\n2:0100 3270\n0100 QETH chpid F0\n0101 9999\n",
            )],
        );
        let c = map(&d, None);
        let changed = notes(&c, Kind::Changed).join("\n");
        assert!(changed.contains("not ESA/390"), "{changed}");
        let not = notes(&c, Kind::NotMapped).join("\n");
        // SHRDPORT is the device server now (D135).
        assert_eq!(c.device_server, Some(3990));
        for t in [
            "TOD clock",
            "no setting",
            "defined before",
            "000 to FFF",
            "channel sets",
        ] {
            assert!(not.contains(t), "{t}: {not}");
        }
        assert_eq!(notes(&c, Kind::NotModelled).len(), 2);
        assert_eq!(c.devices.len(), 1);
        // A zero offset and the epoch of 1900 change nothing.
        assert_eq!(notes(&c, Kind::NoEffect).len(), 2);
        // In the order of the statements.
        let lines: Vec<usize> = c
            .notes
            .iter()
            .filter_map(|n| n.origin.as_ref())
            .map(|o| o.line)
            .collect();
        assert!(lines.windows(2).all(|w| w[0] <= w[1]), "{lines:?}");
    }

    /// SYSEPOCH's second operand is a year offset, as YROFFSET's: told
    /// as not mapped unless it is zero (a VS1 6.0 starter
    /// configuration has `SYSEPOCH 1900 -28`).
    #[test]
    fn sysepoch_with_a_year_offset() {
        let cases = [
            ("SYSEPOCH 1900 -28", false),
            ("SYSEPOCH  1900 +28  # a comment", false),
            ("SYSEPOCH 1900 +0", true),
            ("SYSEPOCH 1900 -00", true),
            ("SYSEPOCH 1900", true),
            ("SYSEPOCH 1900 # the default", true),
            ("SYSEPOCH 1960", false),
            ("SYSEPOCH 1960 -28", false),
        ];
        for (line, no_effect) in cases {
            let d = scratch("sysepoch", &[("hercules.cnf", &format!("{line}\n"))]);
            let c = map(&d, None);
            let none = notes(&c, Kind::NoEffect);
            let not = notes(&c, Kind::NotMapped);
            if no_effect {
                assert_eq!(
                    none,
                    ["the epoch of 1900: Ferrite's TOD clock has it"],
                    "{line}"
                );
                assert!(not.is_empty(), "{line}: {not:?}");
            } else {
                assert!(none.is_empty(), "{line}: {none:?}");
                assert_eq!(
                    not,
                    ["Ferrite's TOD clock is the host's time, with no offset"],
                    "{line}"
                );
            }
        }
    }
}
