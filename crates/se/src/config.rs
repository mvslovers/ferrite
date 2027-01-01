//! The configuration files of a CPC directory (D40), all TOML:
//!
//! ```text
//! <cpc>/cpc.toml                  the CPC: name, model, storage, TN3270 port,
//!                                 the hardware of the control units
//! <cpc>/iocds/A0.iocp             IOCP source per IOCDS slot
//! <cpc>/iocds/A0.iocds            the IOCDS built from it (D223), and A0.report
//! <cpc>/profiles/reset/<name>.toml  the IOCDS slot
//! <cpc>/profiles/load/<name>.toml   the load address
//! <cpc>/emio.toml                 device number -> host backend
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};

/// `cpc.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cpc {
    /// The CPC name.
    pub name: String,
    /// The processor model, such as `3033` (informational until the model
    /// catalog exists, except that a facility which every machine of the
    /// model had cannot be removed).
    #[serde(default)]
    pub model: String,
    /// Main storage in MiB.
    pub storage: u32,
    /// The number of CPUs, with the CPU addresses 0 to n-1 (D51).
    #[serde(default = "one_cpu")]
    pub cpus: u16,
    /// The CPU identification stored by STIDP, 16 hexadecimal digits.
    #[serde(default)]
    pub cpu_id: Option<String>,
    /// Changes to the standard facilities (D56): an id installs an
    /// optional facility of the catalogue, `-id` removes a standard one
    /// that the catalogue lets be removed, and that not every machine of
    /// `model` had. No model installs an optional facility by default.
    #[serde(default)]
    pub facilities: Vec<String>,
    /// The TN3270 server.
    #[serde(default)]
    pub tn3270: Tn3270,
    /// The hardware of the control units, by the CUNUMBR of the IOCP in
    /// hexadecimal (D47): what the IOCP does not say, such as the model.
    #[serde(default, rename = "control-unit")]
    pub control_units: BTreeMap<String, ControlUnitHardware>,
    /// The hardware of devices, by the device number in hexadecimal
    /// (D66): their settings and switches, such as a 3287's buffer size.
    #[serde(default, rename = "device")]
    pub devices: BTreeMap<String, DeviceHardware>,
    /// Diagnostics of the emulator (D63), not of the machine or an SE
    /// setting.
    #[serde(default)]
    pub diagnostics: Diagnostics,
    /// X'75', with the facility `tcpip`.
    #[serde(default)]
    pub tcpip: Tcpip,
    /// DIAGNOSE X'008', with the facility `diag8`.
    #[serde(default)]
    pub diag8: Diag8,
    /// The server of this CPC's drives for other CPCs (shared DASD,
    /// D135), if it has one.
    #[serde(default, rename = "device-server")]
    pub device_server: Option<DeviceServer>,
    /// The Support Element's API (D220, D227 (3)).
    #[serde(default)]
    pub se: Se,
}

/// `[se]` of `cpc.toml`: where the Support Element serves its API, by
/// which names, and which web pages may use it (D227 (3);
/// docs/se-api/openapi.yaml).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Se {
    /// The address and port, `127.0.0.1:9950` by default; port 0 takes a
    /// free one, written to `run/se.port`.
    #[serde(default = "default_se_listen")]
    pub listen: String,
    /// The `Origin`s whose requests are served: scheme, host and port,
    /// compared exactly; none by default.
    #[serde(default)]
    pub allow_origins: Vec<String>,
    /// More names a request's `Host` may give for the SE besides the
    /// loopback names and the host of `listen`, compared by name on any
    /// port: the host's own names, for an SE that listens on a wildcard
    /// address (D227 (3) (b)); none by default.
    #[serde(default)]
    pub host_names: Vec<String>,
    /// How long, in seconds, the power-off of the CPC process may take in
    /// all before the SE kills it, however often the process says that it
    /// goes on; 0 for no limit (D228 Q2, amended by D240 B3). 600 by
    /// default: closing a large compressed volume packs its tracks.
    #[serde(default = "default_power_off_limit")]
    pub power_off_limit: u64,
}

/// The SE API's address (D227 (3)).
fn default_se_listen() -> String {
    "127.0.0.1:9950".into()
}

/// The power-off's limit, in seconds (D240 B3).
fn default_power_off_limit() -> u64 {
    600
}

impl Default for Se {
    fn default() -> Self {
        Self {
            listen: default_se_listen(),
            allow_origins: Vec::new(),
            host_names: Vec::new(),
            power_off_limit: default_power_off_limit(),
        }
    }
}

/// `[device-server]` of `cpc.toml`: this CPC serves its drives to other
/// CPCs (D135), as Hercules' `SHRDPORT`. There is no authentication:
/// whoever reaches the port reads and writes the served volumes, so the
/// default address is the host's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceServer {
    /// The port.
    #[serde(default = "default_device_server_port")]
    pub port: u16,
    /// The address to bind to.
    #[serde(default = "default_bind")]
    pub bind: String,
    /// The device numbers of the only drives to serve, hexadecimal; absent,
    /// every drive that can be served (D274). Read by [`Self::drives`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<String>>,
}

impl DeviceServer {
    /// The device numbers that `devices` lists, `None` without the key. An
    /// empty list is not `None`: it serves no drive. An entry that is no
    /// device number is an error, and so is a number given twice, as `54`
    /// and `054`; the caller names the file and the key.
    pub fn drives(&self) -> Result<Option<BTreeSet<u16>>, String> {
        let Some(devices) = &self.devices else {
            return Ok(None);
        };
        let mut numbers = BTreeSet::new();
        for entry in devices {
            // from_str_radix takes a sign too.
            let digits = entry.bytes().all(|b| b.is_ascii_hexdigit());
            let n = device_number(entry)
                .filter(|_| digits)
                .ok_or_else(|| format!("{entry:?} is not 000 to FFF"))?;
            if !numbers.insert(n) {
                return Err(format!("device {n:03X} is given twice"));
            }
        }
        Ok(Some(numbers))
    }
}

/// Hercules' default port of its shared device server.
fn default_device_server_port() -> u16 {
    3990
}

/// One CPU, unless `cpc.toml` gives more.
fn one_cpu() -> u16 {
    1
}

/// `[tcpip]` of `cpc.toml`: X'75' with the facility `tcpip` (D68).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tcpip {
    /// The IPv4 address a guest's BIND to INADDR_ANY binds, such as
    /// 127.0.0.1 for this host only; all of the host's addresses without
    /// it.
    #[serde(default)]
    pub bind: Option<String>,
}

/// `[diag8]` of `cpc.toml`: DIAGNOSE X'008' with the facility `diag8`
/// (D71).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diag8 {
    /// The command `sh`, a host shell command, at the console, in scripts
    /// and through DIAGNOSE X'008'; off by default.
    #[serde(default)]
    pub shell: bool,
}

/// `[diagnostics]` of `cpc.toml` (D63).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostics {
    /// A directory, relative to the CPC directory: at each disabled wait
    /// `ferrite run` writes a dump there (`wait-NNN`, as `dump` does).
    #[serde(default)]
    pub dump_on_disabled_wait: Option<String>,
    /// The directory of the CPC's dumps that its SE takes, lists and
    /// reads back: relative to the CPC directory, or absolute as
    /// `ferrite cpc new` writes it under the storage root `dumps` of
    /// `ferrite.toml`; `dumps` where it is not set (D247 Q6). An empty
    /// one is refused: it would be the CPC directory itself.
    #[serde(default, deserialize_with = "dumps_dir")]
    pub dumps: Option<String>,
    /// `ferrite run` writes its log, `logs/run.log` of the CPC directory:
    /// its messages, what the integrated console prints and what is typed;
    /// on by default.
    #[serde(default = "default_run_log")]
    pub run_log: bool,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            dump_on_disabled_wait: None,
            dumps: None,
            run_log: default_run_log(),
        }
    }
}

fn default_run_log() -> bool {
    true
}

/// `[diagnostics] dumps`, which is not empty.
fn dumps_dir<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let dir = Option::<String>::deserialize(d)?;
    if dir.as_deref() == Some("") {
        return Err(serde::de::Error::custom(
            "dumps: empty; the directory of the CPC's dumps, relative to the CPC directory or \
             absolute, or no key for dumps/",
        ));
    }
    Ok(dir)
}

/// The hardware of a control unit (`[control-unit."040"]` in `cpc.toml`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlUnitHardware {
    /// The model, such as `41D` for a 3274 D unit or `1` for the 2314's
    /// storage control; the type is the UNIT of the IOCP.
    #[serde(default)]
    pub model: Option<String>,
    /// Special features, such as `two-channel-switch` (D64).
    #[serde(default)]
    pub features: Vec<String>,
}

/// The hardware of a device (`[device."0C7"]` in `cpc.toml`, D66): the
/// settings of a 3287 printer (GA23-0061-2 pp. 1-20, 2-20, 2-24, 2-51),
/// of a 2703 line (D69), of a 1403 printer (D193).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceHardware {
    /// A 2703 line: the terminal control of its line set (GA27-2703-2
    /// pp. 9, 35), the same for the lines of an aligned set of eight
    /// start/stop or four synchronous lines.
    #[serde(default)]
    pub terminal_control: Option<TerminalControl>,
    /// A 2703 line: its data set is on the switched network, with
    /// automatic answering (true, the default), or on a leased line.
    #[serde(default)]
    pub switched: Option<bool>,
    /// The buffer size, which sets the default and the alternate size
    /// of the 3274's table.
    #[serde(default)]
    pub buffer: Option<u16>,
    /// The maximum print line: the print positions of a line.
    #[serde(default)]
    pub print_line: Option<u16>,
    /// The lines of a form, from one skip stop to the next.
    #[serde(default)]
    pub form_lines: Option<u16>,
    /// The model of a 3340's data module (`35`, `70`, `70F`) or of a
    /// 3344 (`B2`, `B2F`), where IOCP's MODEL= of one or two characters
    /// cannot name the 70F and the B2F (D207 Q10).
    #[serde(default)]
    pub model: Option<String>,
    /// A 1403: the universal-character-set feature (GA24-3312-9 pp.
    /// 45-53), false by default.
    #[serde(default)]
    pub ucs: Option<bool>,
}

/// The terminal control of a 2703 line set (GA27-2703-2 pp. 9, 35).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalControl {
    /// Telegraph Terminal Control Type II: TWX stations (MVS ADAPTER=TELE2).
    Twx,
    /// IBM Terminal Control Type I: the 2741 (ADAPTER=IBM1).
    Ibm1,
    /// The Synchronous Terminal Control for EBCDIC: BSC (MVS's
    /// ADAPTER=BSCA).
    Bsc,
}

/// The code of a 2741.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Code2741 {
    /// Correspondence.
    Correspondence,
    /// PTTC/BCD.
    Bcd,
    /// PTTC/EBCD.
    Ebcd,
}

/// The print element of a correspondence 2741.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Element2741 {
    /// Courier 72.
    #[serde(rename = "courier-72")]
    Courier72,
    /// Manifold 72.
    #[serde(rename = "manifold-72")]
    Manifold72,
}

/// What Enter sends on the terminal of a 2703 line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineEnd {
    /// X-OFF.
    #[default]
    Xoff,
    /// Carriage return.
    Cr,
    /// Carriage return, then X-OFF.
    CrXoff,
}

/// The eighth bit of what the terminal of a 2703 line sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EighthBit {
    /// Always one.
    #[default]
    Mark,
    /// Always zero.
    Space,
    /// Even parity.
    Even,
    /// Odd parity.
    Odd,
}

impl Cpc {
    /// The CPC's serial number (D249 Q1): digits 3 to 8 of its `cpu_id`,
    /// else of [`DEFAULT_CPU_ID`], in capitals, as STIDP stores them and
    /// the connect screen's `CPUSERIAL` shows them; none for a `cpu_id`
    /// that is not 16 hexadecimal digits, which the CPC refuses.
    pub fn serial(&self) -> Option<String> {
        let id = self.cpu_id.as_deref().unwrap_or(DEFAULT_CPU_ID);
        (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| id[2..8].to_ascii_uppercase())
    }

    /// The hardware of the device with the number `number`.
    pub fn device(&self, number: u16) -> Result<Option<&DeviceHardware>, String> {
        for (k, v) in &self.devices {
            let n = u16::from_str_radix(k, 16)
                .ok()
                .filter(|n| *n <= 0xFFF)
                .ok_or_else(|| format!("cpc.toml: device {k:?} is not 000 to FFF"))?;
            if n == number {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    /// The hardware of the control unit with CUNUMBR `number`.
    pub fn control_unit(&self, number: u16) -> Result<Option<&ControlUnitHardware>, String> {
        for (k, v) in &self.control_units {
            let n = u16::from_str_radix(k, 16)
                .map_err(|_| format!("cpc.toml: control unit {k:?} is not hexadecimal"))?;
            if n == number {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }
}

/// The TN3270 server of a CPC (D43).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tn3270 {
    /// The port.
    #[serde(default = "default_port")]
    pub port: u16,
    /// The address to bind to; `localhost`, the default, is 127.0.0.1 and
    /// ::1.
    #[serde(default = "localhost")]
    pub bind: String,
    /// The connect screen: a file of the CPC directory, or `none`; by
    /// default `connect-screen.txt` if the directory has one, otherwise
    /// Ferrite's own.
    #[serde(default)]
    pub connect_screen: Option<String>,
    /// The LU name of the session menu, `MENU` by default; `none`, no
    /// menu.
    #[serde(default)]
    pub menu: Option<String>,
}

fn default_port() -> u16 {
    3270
}

fn end_of_file() -> bool {
    true
}

/// The default address of the listeners whose clients are not Ferrite's or
/// Hercules' own: both loopback addresses (D257).
fn localhost() -> String {
    "localhost".into()
}

/// The default address of the others.
fn default_bind() -> String {
    "127.0.0.1".into()
}

impl Default for Tn3270 {
    fn default() -> Self {
        Self {
            port: default_port(),
            bind: localhost(),
            connect_screen: None,
            menu: None,
        }
    }
}

/// A reset profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetProfile {
    /// What the profile is for, shown in the SE's list of profiles
    /// (D242 Q2); the power-on reset does not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The IOCDS slot used at power-on reset.
    #[serde(default = "default_slot")]
    pub iocds: String,
    /// Load during activation (D62): the load profile the
    /// activation loads with after the power-on reset, `true` for the
    /// default one, `false` for no load; absent, as `true`. On the SE in
    /// basic mode it is a check box of the reset profile's Load page
    /// (GC38-0607-01, pp. 3-3, 6-37 to 6-40).
    #[serde(default)]
    pub load: Option<Load>,
    /// The load during activation begins once a client is connected to
    /// this device, a TN3270 display or a 3215 or 1052 for telnet clients:
    /// its number, hexadecimal. None, the load begins at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_waits_for: Option<String>,
}

/// The reset profile's load during activation (D62).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Load {
    /// `true`: with the default load profile; `false`: no load.
    During(bool),
    /// With this load profile.
    Profile(String),
}

/// The load profile used where none is named.
pub const DEFAULT_LOAD: &str = "default";

/// The CPU identification STIDP stores where `cpc.toml` has no `cpu_id`,
/// 16 hexadecimal digits: version 00, serial 000001, model 0370 (the
/// CPU's `DEFAULT_CPU_ID`; a test of `ferrite` holds the two alike).
pub const DEFAULT_CPU_ID: &str = "0000000103700000";

fn default_slot() -> String {
    "A0".into()
}

/// Whether `name` can name an IOCDS slot: 1 to 8 letters and digits, as
/// A0 (D223).
pub fn slot_name(name: &str) -> bool {
    (1..=8).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Whether `name` can name a profile: letters, digits, `-`, `_` and `.`,
/// not `.` first, so that it is a file's name in `profiles/<kind>/` and
/// never a hidden file or a path.
pub fn profile_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Default for ResetProfile {
    fn default() -> Self {
        Self {
            description: None,
            iocds: default_slot(),
            load: None,
            load_waits_for: None,
        }
    }
}

impl ResetProfile {
    /// The load profile the activation loads with (D62): none with
    /// `--no-load`, the one `--load` names, else as the profile's `load`
    /// says.
    pub fn activation_load(&self, named: Option<&str>, no_load: bool) -> Option<String> {
        if no_load {
            return None;
        }
        if let Some(name) = named {
            return Some(name.to_string());
        }
        match &self.load {
            None | Some(Load::During(true)) => Some(DEFAULT_LOAD.to_string()),
            Some(Load::During(false)) => None,
            Some(Load::Profile(name)) => Some(name.clone()),
        }
    }

    /// The load profile of the operator's `load` without a name: the one
    /// `--load` names, else the one the profile's `load` names, else the
    /// default one.
    pub fn operator_load(&self, named: Option<&str>) -> String {
        match (named, &self.load) {
            (Some(name), _) => name.to_string(),
            (None, Some(Load::Profile(name))) => name.clone(),
            (None, _) => DEFAULT_LOAD.to_string(),
        }
    }

    /// The number of the device of `load_waits_for`, if the profile has
    /// one; an error if it is no device number.
    pub fn awaited(&self) -> Result<Option<u16>, String> {
        let Some(text) = &self.load_waits_for else {
            return Ok(None);
        };
        // `from_str_radix` takes a sign too.
        let digits = text.bytes().all(|b| b.is_ascii_hexdigit());
        let number = device_number(text).filter(|_| digits);
        number.map(Some).ok_or_else(|| {
            format!("load_waits_for = {text:?}: not a device number, 000 to FFF hexadecimal")
        })
    }

    /// [`Self::awaited`], checked against [`Emio::devices`]: an error
    /// for a device that no client connects to. A device without an entry
    /// may be a display, which needs none: the power-on reset tells.
    pub fn awaited_in(&self, backends: &BTreeMap<u16, Backend>) -> Result<Option<u16>, String> {
        let Some(n) = self.awaited()? else {
            return Ok(None);
        };
        let why = match backends.get(&n) {
            None | Some(Backend::Tn3270 { .. } | Backend::Telnet { .. }) => return Ok(Some(n)),
            Some(Backend::Integrated) => {
                "is the integrated console, which needs no client: leave load_waits_for out"
                    .to_string()
            }
            Some(other) => format!(
                "has the backend {}: the load can wait for a TN3270 display or a telnet console",
                other.name()
            ),
        };
        Err(format!("load_waits_for: device {n:03X} {why}"))
    }
}

/// A load profile: the device to load from, or a list-directed IPL
/// control file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadProfile {
    /// What the profile is for, shown in the SE's list of profiles
    /// (D242 Q2); the load does not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The device number to load from, hexadecimal.
    #[serde(default)]
    pub address: Option<String>,
    /// A list-directed IPL control file, relative to the CPC directory:
    /// its files are loaded and the PSW is taken from location 0.
    #[serde(default)]
    pub ldipl: Option<String>,
    /// The load type (D160): `true` is the load-clear key, a clear reset
    /// of the configuration before the load; `false`, the default, the
    /// load-normal key (GA22-7000-10, pp. 4-36, 12-3).
    #[serde(default)]
    pub clear: bool,
    /// Load and stop (D179): the load with the rate control at the
    /// instruction-step position, so that the CPU enters the stopped
    /// state after the new PSW is loaded (pp. 4-3, 4-36); `false`, the
    /// default, the process position, in which it enters the operating
    /// state.
    #[serde(default)]
    pub stop: bool,
    /// The load's script (D185): a file of script steps,
    /// relative to the CPC directory, that the service element runs once
    /// the load has been initiated, to answer the questions the system
    /// asks at its IPL; none by default.
    #[serde(default)]
    pub script: Option<String>,
}

/// The format of a card deck.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeckFormat {
    /// ASCII text, one card per line, translated to EBCDIC.
    #[default]
    Text,
    /// EBCDIC, 80 bytes per card.
    Binary,
}

/// When the file of a DASD image is synchronized with the host's disk
/// (`fsync` of the `ckd` backend, D81): `"always"`, `"never"`, or a number
/// of seconds from 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fsync {
    /// When the image is closed.
    #[default]
    Never,
    /// At most so many seconds after a write.
    Seconds(u32),
    /// At the end of every channel program that wrote, before its ending.
    Always,
}

impl Serialize for Fsync {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Never => s.serialize_str("never"),
            Self::Always => s.serialize_str("always"),
            Self::Seconds(n) => s.serialize_u32(*n),
        }
    }
}

impl<'de> Deserialize<'de> for Fsync {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{Error, Unexpected, Visitor};
        struct Setting;
        impl Visitor<'_> for Setting {
            type Value = Fsync;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("fsync = \"always\", \"never\" or a number of seconds from 1")
            }
            fn visit_str<E: Error>(self, v: &str) -> Result<Fsync, E> {
                match v {
                    "always" => Ok(Fsync::Always),
                    "never" => Ok(Fsync::Never),
                    _ => Err(E::invalid_value(Unexpected::Str(v), &self)),
                }
            }
            fn visit_i64<E: Error>(self, v: i64) -> Result<Fsync, E> {
                match u32::try_from(v) {
                    Ok(n) if n >= 1 => Ok(Fsync::Seconds(n)),
                    _ => Err(E::invalid_value(Unexpected::Signed(v), &self)),
                }
            }
            fn visit_u64<E: Error>(self, v: u64) -> Result<Fsync, E> {
                match u32::try_from(v) {
                    Ok(n) if n >= 1 => Ok(Fsync::Seconds(n)),
                    _ => Err(E::invalid_value(Unexpected::Unsigned(v), &self)),
                }
            }
        }
        d.deserialize_any(Setting)
    }
}

/// The host backend of a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Backend {
    /// A drive of another CPC, served by its device server (shared DASD,
    /// D135).
    CkdRemote {
        /// The server, `host:port`.
        server: String,
        /// The device number on the server, hexadecimal; by default the
        /// same as here.
        #[serde(default)]
        device: Option<String>,
    },
    /// A 3370 of another CPC, served by its device server (D213 Q6).
    FbaRemote {
        /// The server, `host:port`.
        server: String,
        /// The device number on the server, hexadecimal; by default the
        /// same as here.
        #[serde(default)]
        device: Option<String>,
    },
    /// A CKD DASD image.
    Ckd {
        /// The image file.
        path: String,
        /// When the file is synchronized with the host's disk.
        #[serde(default)]
        fsync: Fsync,
        /// The name of the shadow files, as Hercules' `sf=`: the character
        /// before the last `.` of the file name (or its last one) is the
        /// shadow's number, 1 to 8 (D133).
        #[serde(default)]
        shadow: Option<String>,
        /// The image is not written, as Hercules' `ro`: with `shadow`, a
        /// shadow file is (D133); without, the drive is read-only, its
        /// writes rejected (D141).
        #[serde(default)]
        readonly: bool,
    },
    /// An FBA DASD image (D140): plain, the device's blocks of 512 bytes
    /// from offset 0 with no header, or compressed (CFBA), as Hercules'
    /// FBA images; the file's header tells which.
    Fba {
        /// The image file.
        path: String,
        /// The block of a plain image's file that is the device's block
        /// 0, as Hercules' `origin` (default 0).
        #[serde(default)]
        origin: u32,
        /// The device's blocks of a plain image, as Hercules' `numblks`:
        /// by default those from `origin` to the end of the file.
        #[serde(default)]
        blocks: Option<u32>,
        /// The name of the shadow files of a CFBA image, as Hercules'
        /// `sf=` and as for a CKD image (D133).
        #[serde(default)]
        shadow: Option<String>,
        /// The image is not written, as Hercules' `ro`: with `shadow`, a
        /// shadow file is (D133); without, the drive is read-only, its
        /// writes rejected (D141).
        #[serde(default)]
        readonly: bool,
    },
    /// A tape image, AWS or HET (by the extension `.het`, or `format`).
    Tape {
        /// The image file.
        path: String,
        /// `aws` or `het`.
        #[serde(default)]
        format: Option<String>,
        /// Mounted without a write-enable ring.
        #[serde(default)]
        readonly: bool,
        /// HET: compress when writing (default on).
        #[serde(default)]
        compress: Option<bool>,
        /// HET: 1 zlib, 2 bzip2 (default 1).
        #[serde(default)]
        method: Option<u8>,
        /// HET: compression level 1 to 9 (default 4).
        #[serde(default)]
        level: Option<u32>,
        /// HET: the chunk size, 4096 to 65535 (default 65535).
        #[serde(default)]
        chunksize: Option<u16>,
    },
    /// The integrated console of `ferrite run`, for a 3215 or a 1052:
    /// lines typed with the prefix `/` go to the device, what it prints
    /// goes to standard output. One device at most.
    Integrated,
    /// A 3215 or a 1052 for a telnet client in line mode, on the TN3270
    /// port (D163).
    Telnet {
        /// The device's name, which a client gives as its terminal type's
        /// suffix (default: the device number).
        #[serde(default)]
        lu: Option<String>,
        /// The group of consoles.
        #[serde(default)]
        group: Option<String>,
        /// A line to the client when a read begins to wait (FE0501I).
        #[serde(default)]
        prompt: bool,
    },
    /// A display for TN3270 sessions.
    Tn3270 {
        /// The LU name (default: the device number).
        #[serde(default)]
        lu: Option<String>,
        /// The group of displays.
        #[serde(default)]
        group: Option<String>,
    },
    /// A card deck in a reader, placed in its hopper at the power-on
    /// reset.
    CardReader {
        /// The deck file.
        path: String,
        /// Text or binary.
        #[serde(default)]
        format: DeckFormat,
        /// End of File is pressed after the deck, as `mount` and the
        /// socket reader do (default); `false` leaves the reader not ready
        /// after the last card, for more decks to follow.
        #[serde(default = "end_of_file")]
        eof: bool,
    },
    /// A card reader that takes its decks from a TCP socket: each
    /// connection sends one deck, which is placed in the hopper when the
    /// connection closes, and End of File is pressed.
    SocketReader {
        /// The port.
        port: u16,
        /// The address to bind to (default `localhost`: 127.0.0.1 and ::1).
        #[serde(default = "localhost")]
        bind: String,
        /// Text or binary.
        #[serde(default)]
        format: DeckFormat,
        /// End of File is pressed at the power-on reset, with the hopper
        /// empty, so that a read gets unit exception as after a deck
        /// (default); `false` leaves the reader not ready until its first
        /// deck.
        #[serde(default = "end_of_file")]
        eof: bool,
    },
    /// A card punch that sends its cards over TCP, a connection for each
    /// deck (D270): to `connect`, or to the client of `port`. Exactly one
    /// of the two.
    SocketPunch {
        /// The address (`host:port`) the punch connects to, such as a
        /// socket reader's.
        #[serde(default)]
        connect: Option<String>,
        /// The port that a client which takes the cards connects to.
        #[serde(default)]
        port: Option<u16>,
        /// The address `port` is bound on (default `localhost`: 127.0.0.1
        /// and ::1).
        #[serde(default = "localhost")]
        bind: String,
        /// Text or binary, as a punch file.
        #[serde(default)]
        format: DeckFormat,
        /// A deck ends after so many seconds without a card, 1 to
        /// [`LONGEST_PAUSE`].
        #[serde(default = "pause")]
        pause: u32,
    },
    /// A print file.
    PrintFile {
        /// The output file, appended to.
        path: String,
    },
    /// One side of a channel-to-channel adapter (D67): the
    /// other side is the device `peer` of this CPC, or another Ferrite that
    /// connects to the port `listen` (on `bind`) or that this side connects
    /// to at `connect` (`host:port`). Exactly one of the three.
    Ctca {
        /// The other side's device number in this CPC.
        #[serde(default)]
        peer: Option<String>,
        /// The port another Ferrite connects to.
        #[serde(default)]
        listen: Option<u16>,
        /// The address to listen on (default 127.0.0.1).
        #[serde(default = "default_bind")]
        bind: String,
        /// The address of another Ferrite to connect to.
        #[serde(default)]
        connect: Option<String>,
    },
    /// The terminal of a 2703 start/stop line over telnet (D69): the lines
    /// with the same `port` and `bind` form a group, and a
    /// connection is a call on the first of them that answers.
    TelnetLine {
        /// The port.
        port: u16,
        /// The address to bind to (default `localhost`: 127.0.0.1 and ::1).
        #[serde(default = "localhost")]
        bind: String,
        /// A TWX line: what the client's Enter sends, `xoff` (default),
        /// `cr`, `cr-xoff`.
        #[serde(default)]
        eol: Option<LineEnd>,
        /// A TWX line: the eighth bit of the keyboard's characters,
        /// `mark` (default), `space`, `even`, `odd`.
        #[serde(default)]
        parity: Option<EighthBit>,
        /// A TWX line: the answer-back, sent when the line sends WRU.
        #[serde(default)]
        answerback: Option<String>,
        /// A TWX line: the line's characters, two hexadecimal digits each
        /// as the program writes them, that the printer is not given (a
        /// program's idles, as TCAM's X'DF' on TK5).
        #[serde(default)]
        skip: Option<Vec<String>>,
        /// A key of the client that is the BREAK key (a 2741's ATTN), as
        /// `^C`.
        #[serde(default)]
        break_key: Option<String>,
        /// A 2741 line: the terminal's code, `correspondence` (default),
        /// `bcd`, `ebcd`.
        #[serde(default)]
        code: Option<Code2741>,
        /// A 2741 line of correspondence code: the print element,
        /// `courier-72` (default) or `manifold-72`.
        #[serde(default)]
        element: Option<Element2741>,
        /// A 2741 line: ATTN works while the terminal receives (default
        /// true).
        #[serde(default)]
        receive_interrupt: Option<bool>,
        /// A 2741 line: the 2703's Break locks the keyboard (default
        /// false).
        #[serde(default)]
        transmit_interrupt: Option<bool>,
        /// A 2741 line: bypass stops printing (default true).
        #[serde(default)]
        print_inhibit: Option<bool>,
        /// A 2741 line: characters the client may type for a character of
        /// the print element, besides the code's own aliases.
        #[serde(default)]
        aliases: Option<BTreeMap<String, String>>,
    },
    /// The other end of a 2703 BSC line over TCP: the line takes calls on
    /// `port` (on `bind`); a leased line calls `connect` (`host:port`)
    /// while it has no call. A switched line with the Autocall feature
    /// makes its Dials' calls.
    BscLine {
        /// The port the line takes calls on.
        #[serde(default)]
        port: Option<u16>,
        /// The address to bind to (default `localhost`: 127.0.0.1 and ::1).
        #[serde(default = "localhost")]
        bind: String,
        /// A leased line: the other end it calls.
        #[serde(default)]
        connect: Option<String>,
    },
    /// One address of a CTCI pair (D73): the devices that name
    /// the same network share one interface, whose host side is that
    /// network of `emio.toml`.
    Ctci {
        /// The network: a key of `[network]`.
        network: String,
    },
    /// One address of a CTCT pair (D76), as Hercules' `CTCT`:
    /// both addresses of the pair, the even one that reads and the odd one
    /// that writes, are `ctct`. Each connects from `lport` to
    /// `rhost:rport`; if that fails, and after a lost connection, it
    /// listens on `lport` for `rhost:rport` and connects again about
    /// every second.
    Ctct {
        /// The local port: the source port of the connect, and the port
        /// listened on.
        lport: u16,
        /// The partner's host.
        rhost: String,
        /// The partner's port.
        rport: u16,
        /// The bytes of the stream a Read on the even address takes
        /// (default 1024).
        #[serde(default)]
        bufsize: Option<u32>,
        /// The address `lport` is bound on (default 127.0.0.1).
        #[serde(default = "default_bind")]
        bind: String,
    },
    /// One side of a channel-to-channel adapter whose other side is a
    /// Hercules `CTCE` (D77), as Hercules' `CTCE lport rhost rport`: the
    /// device is the adapter of `ctca`; the side listens on `lport` and
    /// connects to `rhost:rport`.
    Ctce {
        /// The port listened on, which the partner's `rport` names.
        lport: u16,
        /// The partner's host.
        rhost: String,
        /// The partner's port, its `lport`.
        rport: u16,
        /// The address `lport` is bound on (default 127.0.0.1).
        #[serde(default = "default_bind")]
        bind: String,
    },
    /// The far station of a leased 2703 BSC line whose other end is NJE
    /// over TCP (D78), as Hercules' `TCPNJE`: the device is the 2703
    /// line; the station listens on `lport` and connects to
    /// `rhost:rport` when the program begins the link.
    Tcpnje {
        /// This side's node (1 to 8 letters, digits, `@`, `#`, `$`).
        lnode: String,
        /// The partner's node.
        rnode: String,
        /// The port listened on, which the partner's `rport` names.
        lport: u16,
        /// The partner's host.
        rhost: String,
        /// The partner's port, its `lport`.
        rport: u16,
        /// The address `lport` is bound on (default 127.0.0.1).
        #[serde(default = "default_bind")]
        bind: String,
    },
    /// A punch file.
    PunchFile {
        /// The output file, appended to.
        path: String,
        /// Text (a line per card, translated to ASCII, trailing blanks
        /// removed) or binary (80 bytes of EBCDIC per card).
        #[serde(default)]
        format: DeckFormat,
    },
}

/// The longest `pause` of a `socket-punch`, in seconds.
pub const LONGEST_PAUSE: u32 = 3600;

/// The host and the port of `host:port`, the `connect` of a `socket-punch`:
/// an IPv6 address without its brackets, as a name service takes it. The
/// port is what follows the last colon, so `fe80::1:2` is port 2 of `fe80::1`.
pub fn host_and_port(address: &str) -> Option<(&str, u16)> {
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse().ok().filter(|p| *p > 0)?;
    if !is_host(host) {
        return None;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .filter(|h| h.contains(':'));
    Some((bare.unwrap_or(host), port))
}

/// Whether `host` can be the host of `host:port`: a name, or an address. One
/// with a colon is an IPv6 address, in brackets or without, or else what is
/// left of one that was given without its port.
fn is_host(host: &str) -> bool {
    if !host.contains(':') {
        return !host.is_empty();
    }
    let address = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    // `%` and the interface follow a link-local address.
    let address = address.split_once('%').map_or(address, |(a, _)| a);
    address.parse::<std::net::Ipv6Addr>().is_ok()
}

/// The `pause` of a `socket-punch` that gives none, in seconds: longer than
/// a spool takes between two cards of a job, as a job cut in two is worse
/// than one that waits (D270).
fn pause() -> u32 {
    10
}

impl Backend {
    /// What the types of the keys do not say.
    fn check(&self) -> Result<(), String> {
        let Self::SocketPunch {
            connect,
            port,
            pause,
            ..
        } = self
        else {
            return Ok(());
        };
        if connect.is_some() == port.is_some() {
            return Err("a socket-punch has exactly one of connect and port".into());
        }
        if let Some(address) = connect
            && host_and_port(address).is_none()
        {
            return Err(format!("connect {address:?} is not host:port"));
        }
        if !(1..=LONGEST_PAUSE).contains(pause) {
            return Err(format!("pause is 1 to {LONGEST_PAUSE} seconds"));
        }
        Ok(())
    }

    /// The backend's name, as `backend` gives it in `emio.toml`: `ckd`,
    /// `tape`, `tn3270` (the API's Device, D242 Q5).
    pub fn name(&self) -> String {
        toml::Value::try_from(self)
            .ok()
            .and_then(|v| v.get("backend")?.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

/// A network of `emio.toml` (D73): the host side of CTCI
/// devices, a NAT built into Ferrite between the guest's address and the
/// host's sockets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// The guest's IPv4 address.
    pub guest: String,
    /// The host's address as the guest sees it: its gateway and name
    /// server.
    pub host: String,
    /// The host's ports forwarded to the guest: `tcp:PORT:GUEST-PORT`,
    /// `udp:ADDRESS:PORT:GUEST-PORT`.
    #[serde(default)]
    pub forward: Vec<String>,
    /// Where the guest's queries to the host's address go (`address` or
    /// `address:port`); default the first IPv4 name server of
    /// `/etc/resolv.conf`.
    #[serde(default)]
    pub dns: Option<String>,
    /// The longest IP packet the guest is given (default 1500).
    #[serde(default)]
    pub mtu: Option<u16>,
}

/// The image name `name` as an image has it (D247 Q5, H4): 1 to 8
/// letters A to Z and digits, the first a letter, the rule of a logical
/// partition's name, so that it carries over to LPAR unchanged. Lower case
/// is folded to upper case: `mvs1` is `MVS1`. The one parse of an image's
/// name, for `emio.toml`'s `image` key and the commands alike.
pub fn image_name(name: &str) -> Result<String, String> {
    let up = name.to_ascii_uppercase();
    let ok = (1..=8).contains(&up.len())
        && up.starts_with(|c: char| c.is_ascii_uppercase())
        && up
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if ok {
        Ok(up)
    } else {
        Err(format!(
            "{name:?}: an image's name is 1 to 8 letters A to Z and digits, the first a letter"
        ))
    }
}

/// `emio.toml`: the backends by device number.
///
/// An entry may carry `image`, the image whose system wrote it (D247 Q4):
/// `ferrite image remove` takes exactly those entries; an entry without
/// it belongs to the CPC. The key is the entry's, beside
/// `backend`, and read apart from the backend's own keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Emio {
    /// The devices, keyed by the device number in hexadecimal.
    pub device: BTreeMap<String, Backend>,
    /// The networks of CTCI devices, by name.
    pub network: BTreeMap<String, Network>,
    /// The image of each entry that names one, keyed as `device`, the name
    /// folded to upper case ([`image_name`]).
    pub image: BTreeMap<String, String>,
}

/// `emio.toml` as written: each entry its backend and its `image`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmioFile {
    #[serde(default)]
    device: BTreeMap<String, Entry>,
    #[serde(default)]
    network: BTreeMap<String, Network>,
}

/// An entry of `emio.toml`: its backend, and the image it belongs to.
struct Entry {
    image: Option<String>,
    backend: Backend,
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut table = toml::Table::deserialize(d)?;
        let image = match table.remove("image") {
            None => None,
            Some(toml::Value::String(s)) => Some(image_name(&s).map_err(D::Error::custom)?),
            Some(_) => return Err(D::Error::custom("`image` is an image's name, a string")),
        };
        // The message alone: toml's own display of an error ends in a new
        // line, which the error of the whole file then carried inside it
        // (D247 step 2).
        let backend = Backend::deserialize(toml::Value::Table(table))
            .map_err(|e| D::Error::custom(e.message()))?;
        backend.check().map_err(D::Error::custom)?;
        Ok(Self { image, backend })
    }
}

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let mut table = match toml::Value::try_from(&self.backend).map_err(S::Error::custom)? {
            toml::Value::Table(t) => t,
            _ => return Err(S::Error::custom("a backend is a table")),
        };
        if let Some(image) = &self.image {
            table.insert("image".into(), toml::Value::String(image.clone()));
        }
        table.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Emio {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let file = EmioFile::deserialize(d)?;
        let mut emio = Emio {
            network: file.network,
            ..Emio::default()
        };
        for (number, entry) in file.device {
            if let Some(image) = entry.image {
                emio.image.insert(number.clone(), image);
            }
            emio.device.insert(number, entry.backend);
        }
        Ok(emio)
    }
}

impl Serialize for Emio {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        EmioFile {
            device: self
                .device
                .iter()
                .map(|(number, backend)| {
                    let entry = Entry {
                        image: self.image.get(number).cloned(),
                        backend: backend.clone(),
                    };
                    (number.clone(), entry)
                })
                .collect(),
            network: self.network.clone(),
        }
        .serialize(s)
    }
}

/// The device number a key of `emio.toml` gives, 000 to FFF.
fn device_number(key: &str) -> Option<u16> {
    u16::from_str_radix(key, 16).ok().filter(|n| *n <= 0xFFF)
}

impl Emio {
    /// The device numbers of the entries of the image `image`, folded to
    /// upper case first.
    pub fn devices_of(&self, image: &str) -> Vec<String> {
        let image = image.to_ascii_uppercase();
        self.image
            .iter()
            .filter(|(_, i)| **i == image)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// The backends by device number. Two entries for one device, as `00E`
    /// and `E`, are an error: which of them is meant, nobody can tell.
    pub fn devices(&self) -> Result<BTreeMap<u16, Backend>, String> {
        let mut devices = BTreeMap::new();
        let mut keys: BTreeMap<u16, &str> = BTreeMap::new();
        for (k, v) in &self.device {
            let n = device_number(k)
                .ok_or_else(|| format!("emio.toml: device number {k:?} is not 000 to FFF"))?;
            if let Some(first) = keys.insert(n, k) {
                return Err(format!(
                    "emio.toml: two entries for device {n:03X}, [device.{first:?}] and \
                     [device.{k:?}]: remove one of them"
                ));
            }
            devices.insert(n, v.clone());
        }
        Ok(devices)
    }

    /// Every entry with a device number, also where [`Self::devices`]
    /// refuses the file: for who asks which files are named.
    pub fn entries(&self) -> impl Iterator<Item = (u16, &Backend)> {
        self.device
            .iter()
            .filter_map(|(k, v)| Some((device_number(k)?, v)))
    }
}

/// A CPC directory with its configuration read.
#[derive(Clone, Debug)]
pub struct CpcDirectory {
    /// The directory.
    pub path: PathBuf,
    /// `cpc.toml`.
    pub cpc: Cpc,
    /// `emio.toml` (empty if absent).
    pub emio: Emio,
}

/// Whether `c` does not show as itself on a terminal: a control character,
/// or one that turns or joins the text around it.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// Reads the TOML text `text`. The error quotes the line it is in, so in
/// it a character that is [`hidden`] is written as its number, but for the
/// newline: a file from someone else writes nothing of its own on the
/// terminal.
pub fn from_toml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    toml::from_str(text).map_err(|e| {
        let mut out = String::new();
        for c in e.to_string().trim_end().chars() {
            if hidden(c) && c != '\n' {
                out.push_str(&format!("U+{:04X}", u32::from(c)));
            } else {
                out.push(c);
            }
        }
        out
    })
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    from_toml(&text).map_err(|e| format!("{}: {e}", path.display()))
}

impl CpcDirectory {
    /// Reads `cpc.toml` and `emio.toml` of the directory.
    pub fn open(path: &Path) -> Result<Self, String> {
        let cpc = read(&path.join("cpc.toml"))?;
        let emio_path = path.join("emio.toml");
        let emio = if emio_path.exists() {
            read(&emio_path)?
        } else {
            Emio::default()
        };
        Ok(Self {
            path: path.to_path_buf(),
            cpc,
            emio,
        })
    }

    /// A reset profile; the default one if the file does not exist.
    pub fn reset_profile(&self, name: &str) -> Result<ResetProfile, String> {
        let p = self
            .path
            .join("profiles/reset")
            .join(format!("{name}.toml"));
        if !p.exists() && name == "default" {
            return Ok(ResetProfile::default());
        }
        read(&p)
    }

    /// The file of the load profile `name`.
    pub fn load_profile_file(&self, name: &str) -> PathBuf {
        self.path.join("profiles/load").join(format!("{name}.toml"))
    }

    /// A load profile.
    pub fn load_profile(&self, name: &str) -> Result<LoadProfile, String> {
        let file = self.load_profile_file(name);
        if !file.exists() {
            return Err(format!(
                "the CPC has no load profile {name}: {} is not there",
                file.display()
            ));
        }
        read(&file)
    }

    /// A file of an IOCDS slot: `iocds/<slot>.<kind>`, `kind` `iocp`
    /// (the source), `iocds` or `report`.
    pub fn slot_file(&self, slot: &str, kind: &str) -> PathBuf {
        self.path.join("iocds").join(format!("{slot}.{kind}"))
    }

    /// The IOCP source of an IOCDS slot.
    pub fn iocp_source(&self, slot: &str) -> Result<String, String> {
        let p = self.slot_file(slot, "iocp");
        std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A file of a slot, `None` if there is none.
    pub fn read_slot_file(&self, slot: &str, kind: &str) -> Result<Option<String>, String> {
        let p = self.slot_file(slot, kind);
        match std::fs::read_to_string(&p) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Writes a file of a slot as a new file, renamed into place, so that
    /// a file half written cannot be (D223 Q4, IOCP's ICP403I). The new
    /// file's name is the process's and a count's, so that two writers do
    /// not share it; it is removed if the write fails.
    pub fn write_slot_file(&self, slot: &str, kind: &str, text: &str) -> Result<(), String> {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = self.slot_file(slot, kind);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let new = self
            .path
            .join("iocds")
            .join(format!(".{slot}.{kind}.{}.{n}.new", std::process::id()));
        let written = std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &p));
        written.map_err(|e| {
            let _ = std::fs::remove_file(&new);
            format!("{}: {e}", p.display())
        })
    }

    /// A path of the configuration, relative to the directory.
    pub fn resolve(&self, path: &str) -> PathBuf {
        self.path.join(path)
    }

    /// The directory of the CPC's dumps (D247 Q6): cpc.toml's
    /// `[diagnostics] dumps`, relative to the CPC directory or absolute,
    /// else the CPC directory's `dumps/` ([`DUMPS`]). The SE takes its
    /// dumps there and lists and reads them back from there.
    pub fn dumps(&self) -> PathBuf {
        self.resolve(self.cpc.diagnostics.dumps.as_deref().unwrap_or(DUMPS))
    }

    /// A dump's path as cpc.toml names it (`[diagnostics]
    /// dump_on_disabled_wait`), resolved: one in `dumps/`, or `dumps`
    /// itself, lies in [`dumps`](Self::dumps), so that all of a CPC's
    /// dumps are in one place where `[diagnostics] dumps` names another
    /// (D247 Q6); any other path as [`resolve`](Self::resolve) gives it.
    /// `dumps` is matched as the SE's check of the path matches it, in
    /// any case, after a leading `./`. A path that climbs out of `dumps/`
    /// again (`dumps/../x`), as only a cpc.toml edited by hand can name,
    /// is not moved: it stays in the CPC directory, never beside the
    /// dumps directory, where other CPCs' dumps may be.
    pub fn resolve_dump(&self, path: &str) -> PathBuf {
        let mut parts = Path::new(path)
            .components()
            .skip_while(|c| *c == Component::CurDir);
        match parts.next() {
            Some(Component::Normal(first))
                if self.cpc.diagnostics.dumps.is_some() && first.eq_ignore_ascii_case(DUMPS) =>
            {
                let rest: Vec<Component> = parts.collect();
                if rest.contains(&Component::ParentDir) {
                    self.resolve(path)
                } else {
                    rest.iter().fold(self.dumps(), |at, part| at.join(part))
                }
            }
            _ => self.resolve(path),
        }
    }

    /// The directory of the image `image` (D247 Q6): `images/<IMAGE>/`,
    /// its `image.toml`, its README and the shadow files of its volumes.
    pub fn image_dir(&self, image: &str) -> PathBuf {
        self.path.join(IMAGES).join(image)
    }

    /// The entries of `images/` (D247), by name: its directories, whose
    /// names are image names ([`image_name`]), and those that cannot be
    /// one now; none where `images/` is empty, as in a CPC of a template
    /// alone. A CPC directory without `images/`, as D234's `ferrite cpc
    /// new` and the import wrote them, is one image of the CPC's own name,
    /// its devices the CPC's (Q9): no image to remove, and no room for
    /// another. A name that starts with a dot is skipped, a directory
    /// being written, and so is a file that is not a directory, a README
    /// or what a desktop leaves (`desktop.ini`, `Thumbs.db`). A link is
    /// followed, so that an image's directory may be on other storage.
    /// [`ImageEntry::Unavailable`] is a link that leads nowhere, as one to
    /// storage that is not there, and a directory whose name is not an
    /// image's name as folded to upper case: the images beside it are
    /// listed all the same, so that the SE answers for the CPC (step 5).
    /// An error is `images/` itself not read, as one that is a link to
    /// storage that is not there.
    pub fn image_entries(&self) -> Result<ImageEntries, String> {
        let dir = self.path.join(IMAGES);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Not there, or a link to storage that is not there: that
                // CPC has images, and must not look as one without
                // `images/`.
                return match std::fs::read_link(&dir) {
                    Ok(target) => Err(format!(
                        "{}: a link to {}: {e}",
                        dir.display(),
                        plain(&target).display()
                    )),
                    Err(_) => Ok(ImageEntries::Own(self.cpc.name.clone())),
                };
            }
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        let mut listed = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            // The metadata of what a link leads to, not of the link.
            let why = match std::fs::metadata(&path) {
                Ok(m) if !m.is_dir() => continue,
                // The name as written: an image's directory has the name
                // folded to upper case, which a host without case could
                // not tell from another.
                Ok(_) if image_name(&name).ok().as_deref() == Some(name.as_str()) => None,
                Ok(_) => Some(
                    "not an image's directory; an image's directory in images/ has its name, \
                     1 to 8 letters A to Z and digits, the first a letter"
                        .to_string(),
                ),
                // The link's target, so that the operator sees which
                // storage is missing.
                Err(e) => Some(match std::fs::read_link(&path) {
                    Ok(target) => format!("a link to {}: {e}", plain(&target).display()),
                    Err(_) => e.to_string(),
                }),
            };
            listed.push(match why {
                None => ImageEntry::Image(name),
                Some(why) => ImageEntry::Unavailable { name, why },
            });
        }
        listed.sort_by(|a, b| a.name().cmp(b.name()));
        Ok(ImageEntries::Listed(listed))
    }

    /// The CPC's images (D247), by name: [`image_entries`] where each is
    /// one, else the first that is unavailable as the error. The commands
    /// that change a CPC, and its power-on reset, go by this one: they
    /// refuse a CPC of whose images one cannot be read.
    ///
    /// [`image_entries`]: Self::image_entries
    pub fn images(&self) -> Result<Images, String> {
        let entries = match self.image_entries()? {
            ImageEntries::Own(name) => return Ok(Images::Own(name)),
            ImageEntries::Listed(entries) => entries,
        };
        let names = entries.into_iter().map(|entry| match entry {
            ImageEntry::Image(name) => Ok(name),
            ImageEntry::Unavailable { name, why } => {
                Err(format!("{}: {why}", self.image_dir(&name).display()))
            }
        });
        names.collect::<Result<_, _>>().map(Images::Listed)
    }
}

/// The path `p` as a person writes it: on Windows without the `\\?\`
/// that a canonical path and a junction's target begin with (D247 step
/// 3a), as the SE's host does; elsewhere `p`.
pub fn plain(p: &Path) -> PathBuf {
    let mut parts = p.components();
    let root = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(drive) => format!("{}:\\", char::from(drive)),
            Prefix::VerbatimUNC(server, share) => format!(
                "\\\\{}\\{}\\",
                server.to_string_lossy(),
                share.to_string_lossy()
            ),
            _ => return p.to_path_buf(),
        },
        _ => return p.to_path_buf(),
    };
    let mut plain = PathBuf::from(root);
    plain.extend(parts.filter(|c| matches!(c, Component::Normal(_))));
    plain
}

/// The directory of a CPC's images in its CPC directory (D247 Q6).
pub const IMAGES: &str = "images";

/// The directory of a CPC's dumps in its CPC directory, where cpc.toml's
/// `[diagnostics] dumps` names none ([`CpcDirectory::dumps`]).
pub const DUMPS: &str = "dumps";

/// The entries of a CPC's `images/` ([`CpcDirectory::image_entries`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageEntries {
    /// As [`Images::Own`]: no `images/`, one image of the CPC's own name.
    Own(String),
    /// The entries of `images/`, by name.
    Listed(Vec<ImageEntry>),
}

/// An entry of a CPC's `images/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageEntry {
    /// An image's directory, by the image's name.
    Image(String),
    /// An entry that is no image now.
    Unavailable {
        /// Its name in `images/`.
        name: String,
        /// Why, without the entry's path; a link's target is named.
        why: String,
    },
}

impl ImageEntry {
    /// The entry's name in `images/`.
    pub fn name(&self) -> &str {
        match self {
            Self::Image(name) | Self::Unavailable { name, .. } => name,
        }
    }
}

/// A CPC's images ([`CpcDirectory::images`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Images {
    /// A CPC directory without `images/` (D234's, the import's): one
    /// image of the CPC's own name, whose devices are the CPC's.
    Own(String),
    /// The images of `images/`, by name: none, or on S/370 one. An empty
    /// `images/`, as `ferrite cpc new --template` writes it, is no image,
    /// not the CPC's own.
    Listed(Vec<String>),
}

impl Images {
    /// The names of the images.
    pub fn names(&self) -> Vec<String> {
        match self {
            Self::Own(name) => vec![name.clone()],
            Self::Listed(names) => names.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The serial is digits 3 to 8 of `cpu_id`, its default's 000001
    /// (D249 Q1); a `cpu_id` the CPC refuses has none.
    #[test]
    fn the_serial_of_the_cpu_id() {
        let mut cpc: Cpc = toml::from_str("name = \"X\"\nstorage = 16\n").unwrap();
        assert_eq!(cpc.serial().as_deref(), Some("000001"));
        cpc.cpu_id = Some("FF0a1b2c30330000".into());
        assert_eq!(cpc.serial().as_deref(), Some("0A1B2C"));
        for bad in ["", "0123", "000000010370000G", "00000001037000000"] {
            cpc.cpu_id = Some(bad.into());
            assert_eq!(cpc.serial(), None, "{bad:?}");
        }
    }

    /// A slot's file is written whole or not at all: no new file is left
    /// when the rename fails, and writers in parallel leave one of their
    /// texts (D223 Q4).
    #[test]
    fn slot_files_by_rename() {
        let path = std::env::temp_dir().join(format!("ferrite-slot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("iocds")).unwrap();
        let dir = CpcDirectory {
            path: path.clone(),
            cpc: toml::from_str("name = \"S\"\nstorage = 1\n").unwrap(),
            emio: Emio::default(),
        };
        assert_eq!(dir.read_slot_file("A0", "iocds").unwrap(), None);
        let texts: Vec<String> = (0..8).map(|n| format!("text {n}\n").repeat(1000)).collect();
        std::thread::scope(|s| {
            for t in &texts {
                let dir = &dir;
                s.spawn(move || dir.write_slot_file("A0", "iocds", t).unwrap());
            }
        });
        let read = dir.read_slot_file("A0", "iocds").unwrap().unwrap();
        assert!(texts.contains(&read));
        std::fs::create_dir(path.join("iocds/A0.report")).unwrap();
        let e = dir.write_slot_file("A0", "report", "r").unwrap_err();
        assert!(e.contains("A0.report"), "{e}");
        let left: Vec<_> = std::fs::read_dir(path.join("iocds"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        std::fs::remove_dir_all(&path).unwrap();
    }

    /// A socket punch has one other end, an address or a port, and a pause
    /// within its limits.
    #[test]
    fn a_socket_punch() {
        let read = |keys: &str| {
            toml::from_str::<Emio>(&format!(
                "[device.\"00D\"]\nbackend = \"socket-punch\"\n{keys}\n"
            ))
            .map_err(|e| e.message().to_string())
        };
        assert_eq!(
            read("port = 3525").unwrap().device["00D"],
            Backend::SocketPunch {
                connect: None,
                port: Some(3525),
                bind: "localhost".into(),
                format: DeckFormat::Text,
                pause: 10,
            }
        );
        for good in [
            "localhost:3505",
            "[::1]:3505",
            "::1:3505",
            "[fe80::1%2]:3505",
            "10.0.0.1:1",
        ] {
            read(&format!("connect = \"{good}\"\npause = 3600")).unwrap();
        }
        for (keys, why) in [
            ("", "exactly one of connect and port"),
            (
                "port = 1\nconnect = \"a:1\"",
                "exactly one of connect and port",
            ),
            ("connect = \"localhost\"", "is not host:port"),
            ("connect = \":3505\"", "is not host:port"),
            ("connect = \"a:0\"", "is not host:port"),
            ("connect = \"::1\"", "is not host:port"),
            ("connect = \"fe80::1\"", "is not host:port"),
            ("connect = \"[::1]\"", "is not host:port"),
            ("port = 1\npause = 0", "pause is 1 to 3600 seconds"),
            ("port = 1\npause = 3601", "pause is 1 to 3600 seconds"),
        ] {
            let e = read(keys).unwrap_err();
            assert!(e.contains(why), "{keys}: {e}");
        }
    }

    #[test]
    fn the_host_and_the_port_of_an_address() {
        for (address, host, port) in [
            ("localhost:3505", "localhost", 3505),
            ("10.0.0.1:1", "10.0.0.1", 1),
            ("[::1]:3505", "::1", 3505),
            ("[fe80::1%eth0]:3505", "fe80::1%eth0", 3505),
            ("fe80::1%eth0:3505", "fe80::1%eth0", 3505),
            ("fe80::1:2", "fe80::1", 2),
        ] {
            assert_eq!(host_and_port(address), Some((host, port)), "{address}");
        }
        assert_eq!(host_and_port("[::1]"), None);
    }

    /// One device has one entry, however its number is written.
    #[test]
    fn two_entries_for_one_device() {
        let read = |keys: [&str; 2]| {
            let entry = |k| format!("[device.\"{k}\"]\nbackend = \"print-file\"\npath = \"{k}\"\n");
            toml::from_str::<Emio>(&keys.map(entry).concat()).unwrap()
        };
        for (keys, why) in [
            (
                ["E", "00E"],
                "emio.toml: two entries for device 00E, [device.\"00E\"] and [device.\"E\"]: \
                 remove one of them",
            ),
            (
                ["0c7", "0C7"],
                "emio.toml: two entries for device 0C7, [device.\"0C7\"] and [device.\"0c7\"]: \
                 remove one of them",
            ),
        ] {
            let emio = read(keys);
            assert_eq!(emio.devices().unwrap_err(), why);
            assert_eq!(emio.entries().count(), 2);
        }
        assert_eq!(read(["E", "00F"]).devices().unwrap().len(), 2);
    }

    #[test]
    fn parses_the_files() {
        let cpc: Cpc = toml::from_str(
            "name = \"DEMO\"\nmodel = \"3033\"\nstorage = 16\n[tn3270]\nport = 3271\n",
        )
        .unwrap();
        assert_eq!(
            (cpc.storage, cpc.tn3270.port, cpc.tn3270.bind.as_str()),
            (16, 3271, "localhost")
        );
        let emio: Emio = toml::from_str(
            r#"
[device."230"]
backend = "ckd"
path = "media/work.3330"

[device."250"]
backend = "tape"
path = "media/tape.het"
method = 2

[device."0C0"]
backend = "tn3270"
group = "TSO"

[device."00C"]
backend = "card-reader"
path = "decks/job.txt"

[device."01C"]
backend = "card-reader"
path = "decks/more.txt"
eof = false

[device."00D"]
backend = "punch-file"
path = "punch.bin"
format = "binary"

[device."01A"]
backend = "socket-reader"
port = 3505
"#,
        )
        .unwrap();
        let d = emio.devices().unwrap();
        assert_eq!(
            d[&0x230],
            Backend::Ckd {
                path: "media/work.3330".into(),
                fsync: Fsync::Never,
                shadow: None,
                readonly: false,
            }
        );
        // When an image's file is synchronized: a word or seconds.
        let fsync = |value: &str| {
            let text =
                format!("[device.\"230\"]\nbackend = \"ckd\"\npath = \"a\"\nfsync = {value}\n");
            let emio: Result<Emio, _> = toml::from_str(&text);
            match emio.map(|e| e.devices().unwrap().remove(&0x230)) {
                Ok(Some(Backend::Ckd { fsync, .. })) => Ok(fsync),
                Ok(other) => panic!("{other:?}"),
                Err(e) => Err(e.to_string()),
            }
        };
        assert_eq!(fsync("\"always\""), Ok(Fsync::Always));
        assert_eq!(fsync("\"never\""), Ok(Fsync::Never));
        assert_eq!(fsync("1"), Ok(Fsync::Seconds(1)));
        assert_eq!(fsync("60"), Ok(Fsync::Seconds(60)));
        for wrong in ["0", "-5", "\"often\"", "true", "1.5", "4294967296"] {
            let e = fsync(wrong).expect_err(wrong);
            assert!(e.contains("fsync"), "{wrong}: {e}");
        }
        assert!(matches!(
            &d[&0x250],
            Backend::Tape {
                method: Some(2),
                ..
            }
        ));
        assert!(matches!(&d[&0x0C0], Backend::Tn3270 { group: Some(g), .. } if g == "TSO"));
        assert!(matches!(
            &d[&0x00C],
            Backend::CardReader {
                format: DeckFormat::Text,
                eof: true,
                ..
            }
        ));
        assert!(matches!(&d[&0x01C], Backend::CardReader { eof: false, .. }));
        assert!(matches!(
            &d[&0x00D],
            Backend::PunchFile {
                format: DeckFormat::Binary,
                ..
            }
        ));
        assert_eq!(
            d[&0x01A],
            Backend::SocketReader {
                port: 3505,
                bind: "localhost".into(),
                format: DeckFormat::Text,
                eof: true
            }
        );
        let cpc: Cpc =
            toml::from_str("name = \"X\"\nstorage = 1\n[control-unit.\"040\"]\nmodel = \"41D\"\n")
                .unwrap();
        assert_eq!(
            cpc.control_unit(0x40).unwrap().unwrap().model.as_deref(),
            Some("41D")
        );
        assert_eq!(cpc.control_unit(0x41).unwrap(), None);
        // Unknown fields are errors.
        assert!(toml::from_str::<Cpc>("name = \"X\"\nstorage = 1\nbogus = 1\n").is_err());
        let bad: Emio =
            toml::from_str("[device.\"XYZ\"]\nbackend = \"ckd\"\npath = \"a\"\n").unwrap();
        assert!(bad.devices().is_err());
        // Shared DASD (D135): the server, by default on the host's own
        // address and Hercules' port; a drive of another CPC.
        let cpc: Cpc = toml::from_str("name = \"X\"\nstorage = 1\n[device-server]\n").unwrap();
        assert_eq!(
            cpc.device_server,
            Some(DeviceServer {
                port: 3990,
                bind: "127.0.0.1".into(),
                devices: None,
            })
        );
        assert_eq!(cpc.device_server.unwrap().drives(), Ok(None));
        // The drives to serve (D274): an empty list is not a missing one.
        let drives = |list: &str| {
            toml::from_str::<DeviceServer>(&format!("devices = {list}"))
                .map_err(|e| e.to_string())
                .and_then(|s| s.drives())
        };
        assert_eq!(drives("[]"), Ok(Some(BTreeSet::new())));
        assert_eq!(
            drives("[\"154\", \"0c7\", \"E\"]"),
            Ok(Some(BTreeSet::from([0x00E, 0x0C7, 0x154])))
        );
        for (list, text) in [
            ("[\"0C7\", \"0c7\"]", "device 0C7 is given twice"),
            ("[\"54\", \"054\"]", "device 054 is given twice"),
            ("[\"1540\"]", "\"1540\" is not 000 to FFF"),
            ("[\"+154\"]", "\"+154\" is not 000 to FFF"),
            ("[\"USER00\"]", "\"USER00\" is not 000 to FFF"),
            ("[154]", "expected a string"),
        ] {
            let e = drives(list).unwrap_err();
            assert!(e.contains(text), "{e}");
            // The callers name the place.
            assert!(
                !e.contains("cpc.toml") && !e.contains("device-server"),
                "{e}"
            );
        }
        let cpc: Cpc = toml::from_str("name = \"X\"\nstorage = 1\n").unwrap();
        assert_eq!(cpc.device_server, None);
        // The SE's names besides the loopback names (D227 (3) (b)).
        assert!(cpc.se.host_names.is_empty());
        let cpc: Cpc = toml::from_str(
            "name = \"X\"\nstorage = 1\n[se]\nlisten = \"0.0.0.0:9950\"\n\
             host_names = [\"myhost\", \"myhost.lan\"]\n",
        )
        .unwrap();
        assert_eq!(cpc.se.listen, "0.0.0.0:9950");
        assert_eq!(cpc.se.host_names, ["myhost", "myhost.lan"]);
        let emio: Emio =
            toml::from_str("[device.\"148\"]\nbackend = \"ckd-remote\"\nserver = \"sysa:3990\"\n")
                .unwrap();
        assert_eq!(
            emio.devices().unwrap()[&0x148],
            Backend::CkdRemote {
                server: "sysa:3990".into(),
                device: None
            }
        );
        assert!(toml::from_str::<Emio>("[device.\"148\"]\nbackend = \"ckd-remote\"\n").is_err());
        // A 3370 of another CPC (D213 Q6).
        let emio: Emio = toml::from_str(
            "[device.\"240\"]\nbackend = \"fba-remote\"\nserver = \"sysa:3990\"\ndevice = \"241\"\n",
        )
        .unwrap();
        assert_eq!(
            emio.devices().unwrap()[&0x240],
            Backend::FbaRemote {
                server: "sysa:3990".into(),
                device: Some("241".into())
            }
        );
        assert!(
            toml::from_str::<Emio>(
                "[device.\"240\"]\nbackend = \"fba-remote\"\nserver = \"s:1\"\npath = \"x\"\n"
            )
            .is_err()
        );
    }

    /// A backend's name is the word `backend` gives it in `emio.toml`
    /// (the API's Device, D242 Q5).
    #[test]
    fn a_backend_is_named_as_emio_names_it() {
        let emio: Emio = toml::from_str(
            "[device.\"148\"]\nbackend = \"ckd-remote\"\nserver = \"sysa:3990\"\n\
             [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n\
             [device.\"240\"]\nbackend = \"tn3270\"\n",
        )
        .unwrap();
        let names: Vec<String> = emio
            .devices()
            .unwrap()
            .values()
            .map(Backend::name)
            .collect();
        assert_eq!(names, ["print-file", "ckd-remote", "tn3270"]);
    }

    /// The reset profile's load during activation (D62): a name, true,
    /// false or absent; the command line before it.
    #[test]
    fn load_during_activation() {
        let profile = |text: &str| -> ResetProfile { toml::from_str(text).unwrap() };
        let absent = profile("iocds = \"A1\"\n");
        let yes = profile("load = true\n");
        let no = profile("load = false\n");
        let named = profile("load = \"vm\"\n");
        assert_eq!(absent.iocds, "A1");
        assert_eq!(no.iocds, "A0");
        // The activation.
        assert_eq!(
            absent.activation_load(None, false).as_deref(),
            Some("default")
        );
        assert_eq!(yes.activation_load(None, false).as_deref(), Some("default"));
        assert_eq!(no.activation_load(None, false), None);
        assert_eq!(named.activation_load(None, false).as_deref(), Some("vm"));
        // --load before the profile, --no-load before both.
        assert_eq!(no.activation_load(Some("x"), false).as_deref(), Some("x"));
        assert_eq!(
            named.activation_load(Some("x"), false).as_deref(),
            Some("x")
        );
        assert_eq!(absent.activation_load(None, true), None);
        assert_eq!(named.activation_load(None, true), None);
        // The operator's load without a name.
        assert_eq!(absent.operator_load(None), "default");
        assert_eq!(no.operator_load(None), "default");
        assert_eq!(yes.operator_load(None), "default");
        assert_eq!(named.operator_load(None), "vm");
        assert_eq!(named.operator_load(Some("x")), "x");
        // Anything else is an error.
        assert!(toml::from_str::<ResetProfile>("load = 3\n").is_err());
        assert!(toml::from_str::<ResetProfile>("lod = false\n").is_err());
    }

    /// `load_waits_for` takes the number of a device to which a client
    /// connects; a device without an entry is the power-on reset's to look
    /// at, and what is no number is refused before.
    #[test]
    fn the_device_a_load_waits_for() {
        let emio: Emio = toml::from_str(
            "[device.\"009\"]\nbackend = \"integrated\"\n\
             [device.\"01F\"]\nbackend = \"telnet\"\n\
             [device.\"010\"]\nbackend = \"tn3270\"\n\
             [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
        )
        .unwrap();
        let awaited = |text: &str| {
            let p: ResetProfile = toml::from_str(text).unwrap();
            p.awaited_in(&emio.devices().unwrap())
        };
        assert_eq!(awaited(""), Ok(None));
        for (text, n) in [("10", 0x010), ("01f", 0x01F), ("0C0", 0x0C0)] {
            assert_eq!(
                awaited(&format!("load_waits_for = \"{text}\"")),
                Ok(Some(n))
            );
        }
        for (text, why) in [
            (
                "009",
                "device 009 is the integrated console, which needs no client",
            ),
            ("00E", "device 00E has the backend print-file"),
            ("1000", "not a device number"),
            ("+10", "not a device number"),
            ("CONS", "not a device number"),
            ("", "not a device number"),
        ] {
            let e = awaited(&format!("load_waits_for = \"{text}\"")).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
        assert!(toml::from_str::<ResetProfile>("load_waits_for = 10").is_err());
    }

    /// An entry's `image` (D247 Q4): read apart from its backend, folded
    /// to upper case, written back beside it; a name that is not an
    /// image's refused, as is a value that is not a string.
    #[test]
    fn an_entry_names_its_image() {
        let text = "[device.\"150\"]\nbackend = \"ckd\"\npath = \"b/a.3350\"\nreadonly = true\n\
                    shadow = \"images/MVS1/dasd/a_*.3350\"\nimage = \"mvs1\"\n\
                    [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n\
                    [device.\"151\"]\nimage = \"MVS1\"\nbackend = \"ckd\"\npath = \"b.3350\"\n";
        let emio: Emio = toml::from_str(text).unwrap();
        assert_eq!(emio.device.len(), 3);
        assert_eq!(
            emio.image.iter().collect::<Vec<_>>(),
            [
                (&"150".to_string(), &"MVS1".to_string()),
                (&"151".to_string(), &"MVS1".to_string())
            ]
        );
        assert_eq!(emio.devices_of("mvs1"), ["150", "151"]);
        assert!(emio.devices_of("OTHER").is_empty());
        assert!(matches!(
            emio.device["150"],
            Backend::Ckd { readonly: true, .. }
        ));
        // Written and read again: the same, the image beside the backend.
        let again: Emio = toml::from_str(&toml::to_string(&emio).unwrap()).unwrap();
        assert_eq!(again, emio);
        let written = toml::to_string(&emio).unwrap();
        assert!(written.contains("image = \"MVS1\""), "{written}");
        assert_eq!(written.matches("image =").count(), 2, "{written}");
        // Refused: a name that is not an image's, a value not a string,
        // and a key the backend does not know, as before.
        for (bad, why) in [
            ("image = \"1MVS\"", "an image's name is"),
            ("image = \"MVS-1\"", "an image's name is"),
            ("image = 1", "`image` is an image's name, a string"),
            ("imag = \"MVS1\"", "unknown field `imag`"),
        ] {
            let text = format!("[device.\"150\"]\nbackend = \"ckd\"\npath = \"a\"\n{bad}\n");
            let e = toml::from_str::<Emio>(&text).unwrap_err();
            // The backend's message without toml's new line (N1).
            assert!(!e.message().ends_with('\n'), "{bad}: {:?}", e.message());
            let e = e.to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
        // The networks are read and written as before.
        let emio: Emio = toml::from_str(
            "[network.lan]\nguest = \"10.0.0.2\"\nhost = \"10.0.0.1\"\n\
             [device.\"610\"]\nbackend = \"ctci\"\nnetwork = \"lan\"\n",
        )
        .unwrap();
        assert!(emio.image.is_empty());
        assert_eq!(emio.network["lan"].host, "10.0.0.1");
        let again: Emio = toml::from_str(&toml::to_string(&emio).unwrap()).unwrap();
        assert_eq!(again, emio);
    }

    /// The images of a CPC directory (D247 Q6, Q9): none in an empty
    /// `images/`, its directories by name, the CPC's own name without
    /// `images/`; a directory being written skipped, another name refused.
    #[test]
    fn the_images_of_a_cpc() {
        let d = std::env::temp_dir().join(format!("ferrite-se-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("cpc.toml"),
            "name = \"mvsce-1\"\nmodel = \"3033\"\nstorage = 16\n",
        )
        .unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        assert_eq!(dir.images().unwrap(), Images::Own("mvsce-1".into()));
        assert_eq!(dir.images().unwrap().names(), ["mvsce-1"]);
        std::fs::create_dir(d.join(IMAGES)).unwrap();
        assert_eq!(dir.images().unwrap(), Images::Listed(Vec::new()));
        std::fs::create_dir(dir.image_dir("MVS1")).unwrap();
        std::fs::create_dir(d.join("images/.MVS2.new")).unwrap();
        assert_eq!(dir.images().unwrap().names(), ["MVS1"]);
        for bad in ["mvs2", "NOT-ONE"] {
            std::fs::create_dir(d.join("images").join(bad)).unwrap();
            let e = dir.images().unwrap_err();
            assert!(e.contains("not an image's directory"), "{bad}: {e}");
            std::fs::remove_dir(d.join("images").join(bad)).unwrap();
        }
        // Files beside the images are no images (N2 to step 2).
        for file in ["README", "desktop.ini", "Thumbs.db", ".DS_Store"] {
            std::fs::write(d.join("images").join(file), "").unwrap();
        }
        assert_eq!(dir.images().unwrap().names(), ["MVS1"]);
        // A link is followed: an image's directory on other storage (N3);
        // a link that leads nowhere is refused.
        #[cfg(unix)]
        {
            let elsewhere = d.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, d.join("images/MVS2")).unwrap();
            assert_eq!(dir.images().unwrap().names(), ["MVS1", "MVS2"]);
            std::os::unix::fs::symlink(d.join("nowhere"), d.join("images/MVS3")).unwrap();
            let e = dir.images().unwrap_err();
            let at = dir.image_dir("MVS3").display().to_string();
            let target = d.join("nowhere").display().to_string();
            assert!(e.starts_with(&format!("{at}: a link to {target}: ")), "{e}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The entries of `images/` with one that is no image now: the images
    /// beside it are listed, and it is, by name, with why; `images()`
    /// refuses with the first (D247 step 5, for the SE's listImages).
    #[test]
    fn an_unavailable_image_beside_others() {
        let d = std::env::temp_dir().join(format!("ferrite-se-entries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("cpc.toml"), "name = \"mvsce-1\"\nstorage = 16\n").unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        assert_eq!(
            dir.image_entries().unwrap(),
            ImageEntries::Own("mvsce-1".into())
        );
        std::fs::create_dir(d.join(IMAGES)).unwrap();
        assert_eq!(
            dir.image_entries().unwrap(),
            ImageEntries::Listed(Vec::new())
        );
        for name in ["MVS1", "MVS5", ".MVS6.new", "not-one"] {
            std::fs::create_dir(dir.image_dir(name)).unwrap();
        }
        std::fs::write(d.join("images/README"), "").unwrap();
        let listed = || match dir.image_entries().unwrap() {
            ImageEntries::Listed(entries) => entries,
            own => panic!("{own:?}"),
        };
        let why = |entry: &ImageEntry| match entry {
            ImageEntry::Unavailable { why, .. } => why.clone(),
            image => panic!("{image:?}"),
        };
        let entries = listed();
        let names: Vec<&str> = entries.iter().map(ImageEntry::name).collect();
        assert_eq!(names, ["MVS1", "MVS5", "not-one"]);
        assert_eq!(entries[0], ImageEntry::Image("MVS1".into()));
        assert!(why(&entries[2]).starts_with("not an image's directory;"));
        // Links that cannot be followed: to storage that is not there, by
        // the target as the link has it, and one to itself.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("../gone/MVS2", dir.image_dir("MVS2")).unwrap();
            symlink("MVS3", dir.image_dir("MVS3")).unwrap();
            let entries = listed();
            let names: Vec<&str> = entries.iter().map(ImageEntry::name).collect();
            assert_eq!(names, ["MVS1", "MVS2", "MVS3", "MVS5", "not-one"]);
            assert_eq!(entries[3], ImageEntry::Image("MVS5".into()));
            let gone = why(&entries[1]);
            assert!(gone.starts_with("a link to ../gone/MVS2: "), "{gone}");
            let itself = why(&entries[2]);
            assert!(itself.starts_with("a link to MVS3: "), "{itself}");
            let e = dir.images().unwrap_err();
            let at = dir.image_dir("MVS2").display().to_string();
            assert_eq!(e, format!("{at}: {gone}"));
        }
        // images/ itself not read: an error, not an entry.
        std::fs::remove_dir_all(d.join(IMAGES)).unwrap();
        std::fs::write(d.join(IMAGES), "").unwrap();
        assert!(dir.image_entries().is_err());
        // images/ a link that leads nowhere: not a CPC of its own image.
        #[cfg(unix)]
        {
            std::fs::remove_file(d.join(IMAGES)).unwrap();
            std::os::unix::fs::symlink("gone", d.join(IMAGES)).unwrap();
            let e = dir.image_entries().unwrap_err();
            assert!(e.contains("images: a link to gone: "), "{e}");
            assert_eq!(dir.images().unwrap_err(), e);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn slot_names() {
        for good in ["A0", "LVL1", "B2", "ABCDEFG8"] {
            assert!(slot_name(good), "{good}");
        }
        for bad in ["", "ABCDEFGH9", "../A1", "A 1", "A-1", "a.b", "\u{e9}"] {
            assert!(!slot_name(bad), "{bad}");
        }
    }

    #[test]
    fn profile_names() {
        for good in ["default", "MVS-1", "a.b_c"] {
            assert!(profile_name(good), "{good}");
        }
        for bad in ["", ".x", "../x", "a/b", "a b", "a\\b"] {
            assert!(!profile_name(bad), "{bad}");
        }
    }

    /// The dumps' directory (D247 Q6): `dumps/` unless `[diagnostics]
    /// dumps` names another, relative or absolute; a dump's path in
    /// `dumps/` follows it, any other stays where it is.
    #[test]
    fn the_dumps_of_a_cpc() {
        let d = std::env::temp_dir().join(format!("ferrite-se-dumps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("cpc.toml"),
            "name = \"mvsce-1\"\nmodel = \"3033\"\nstorage = 16\n",
        )
        .unwrap();
        let mut dir = CpcDirectory::open(&d).unwrap();
        assert_eq!(dir.dumps(), d.join("dumps"));
        assert_eq!(dir.resolve_dump("dumps/x"), d.join("dumps/x"));
        assert_eq!(dir.resolve_dump("waits"), d.join("waits"));
        let elsewhere = std::env::temp_dir().join("ferrite-dumps").join("MVSCE-1");
        dir.cpc.diagnostics.dumps = Some(elsewhere.to_str().unwrap().to_string());
        assert_eq!(dir.dumps(), elsewhere);
        for (path, there) in [
            ("dumps", elsewhere.clone()),
            ("dumps/", elsewhere.clone()),
            ("dumps/x", elsewhere.join("x")),
            ("Dumps/x/y", elsewhere.join("x").join("y")),
            ("./dumps/x", elsewhere.join("x")),
            ("waits", d.join("waits")),
            ("dumpsx", d.join("dumpsx")),
            ("x/dumps", d.join("x/dumps")),
            ("dumps/../x", d.join("dumps/../x")),
            ("dumps/x/../../y", d.join("dumps/x/../../y")),
        ] {
            assert_eq!(dir.resolve_dump(path), there, "{path}");
        }
        dir.cpc.diagnostics.dumps = Some("mine".into());
        assert_eq!(dir.dumps(), d.join("mine"));
        assert_eq!(dir.resolve_dump("dumps/x"), d.join("mine").join("x"));
        // An empty one would be the CPC directory itself: refused.
        let diagnostics = toml::from_str::<Diagnostics>;
        assert_eq!(
            diagnostics("dumps = \"mine\"\n").unwrap().dumps.as_deref(),
            Some("mine")
        );
        assert_eq!(diagnostics("").unwrap().dumps, None);
        // The log of the run, unless it is switched off.
        assert!(diagnostics("").unwrap().run_log);
        assert!(Diagnostics::default().run_log);
        assert!(!diagnostics("run_log = false\n").unwrap().run_log);
        let e = diagnostics("dumps = \"\"\n").unwrap_err().to_string();
        assert!(e.contains("dumps: empty"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
