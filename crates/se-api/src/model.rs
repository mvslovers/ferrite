//! The schemas of openapi.yaml that the SE sends, and those that also
//! travel in requests (storage, compares, media, faults).

use serde::{Deserialize, Serialize};

use crate::check::{Check, FieldError, Pointer, check_members};
use crate::problem::Problem;
use crate::wire::{CpuAddress, DeviceNumber, Extra, Hex};

wire_enum! {
    /// A message's severity, the last letter of its identifier.
    pub enum Severity {
        /// Information.
        Info = "I",
        /// A warning.
        Warning = "W",
        /// An error.
        Error = "E",
        /// Fatal.
        Fatal = "F",
    }
}

wire_enum! {
    /// A CPC's state as the SE shows it.
    pub enum CpcStateName {
        /// No CPC process.
        NoPower = "no-power",
        /// No power-on reset yet.
        Powered = "powered",
        /// Reset, no CPU operating.
        NotOperating = "not-operating",
        /// A CPU operating.
        Operating = "operating",
        /// The SE has lost its CPC process.
        StatusCheck = "status-check",
        /// The CPC process speaks a version of the private protocol this
        /// SE does not know; power-off is the only operation offered.
        Incompatible = "incompatible",
    }
}

wire_enum! {
    /// An image's architecture mode.
    pub enum ImageMode {
        /// System/370.
        S370 = "s370",
    }
}

wire_enum! {
    /// An image's state.
    pub enum ImageStateName {
        /// Not activated.
        NotActivated = "not-activated",
        /// No CPU operating.
        NotOperating = "not-operating",
        /// A CPU operating.
        Operating = "operating",
        /// Stopped.
        Stopped = "stopped",
        /// Check-stopped.
        CheckStopped = "check-stopped",
        /// In a disabled wait.
        DisabledWait = "disabled-wait",
        /// Loading.
        Loading = "loading",
    }
}

wire_enum! {
    /// A CPU's state (GA22-7000-10, 4-1 to 4-3).
    pub enum CpuStateName {
        /// Stopped.
        Stopped = "stopped",
        /// Operating; `wait` is the PSW's wait bit within it.
        Operating = "operating",
        /// Load.
        Load = "load",
        /// Check-stop.
        CheckStop = "check-stop",
    }
}

wire_enum! {
    /// What stopped a CPU.
    pub enum StoppedBy {
        /// The operator.
        Operator = "operator",
        /// The program (SIGP stop).
        Program = "program",
        /// An address compare (D218).
        Compare = "compare",
        /// Instruction step.
        Step = "step",
        /// Load and stop (D179).
        Load = "load",
    }
}

wire_enum! {
    /// The rate control (D218 Q6).
    pub enum Rate {
        /// Process.
        Process = "process",
        /// Instruction step.
        Step = "step",
    }
}

wire_enum! {
    /// A set of registers.
    pub enum RegisterSetName {
        /// The PSW.
        Psw = "psw",
        /// The general registers.
        Gpr = "gpr",
        /// The control registers.
        Cr = "cr",
        /// The floating-point registers.
        Fpr = "fpr",
        /// The prefix.
        Prefix = "prefix",
        /// The CPU timer.
        Timer = "timer",
        /// The clock comparator.
        Ckc = "ckc",
    }
}

wire_enum! {
    /// A storage address's space for display and alter (D63).
    pub enum Space {
        /// Absolute.
        Absolute = "absolute",
        /// Real: the CPU's prefix.
        Real = "real",
        /// Virtual: the CPU's CR0 and CR1.
        Virtual = "virtual",
    }
}

wire_enum! {
    /// Why a dump was taken.
    pub enum DumpReason {
        /// The operator's.
        Operator = "operator",
        /// `dump_on_disabled_wait`.
        DisabledWait = "disabled-wait",
    }
}

wire_enum! {
    /// A part of a dump.
    pub enum DumpPart {
        /// FILE.
        Storage = "storage",
        /// FILE.keys.
        Keys = "keys",
        /// FILE.txt.
        Cpus = "cpus",
        /// FILE.trace.
        Trace = "trace",
    }
}

wire_enum! {
    /// What an address compare matches (D218).
    pub enum CompareKind {
        /// Instruction fetch.
        Instruction = "instruction",
        /// Stores.
        Store = "store",
        /// Operand fetches.
        Fetch = "fetch",
        /// Any reference.
        Any = "any",
        /// A channel's references.
        Io = "io",
    }
}

wire_enum! {
    /// A compare's address space (D218 Q7).
    pub enum CompareSpace {
        /// Logical.
        Logical = "logical",
        /// Real.
        Real = "real",
        /// Absolute.
        Absolute = "absolute",
    }
}

wire_enum! {
    /// What a compare does when it matches.
    pub enum CompareAction {
        /// Stop the CPU.
        Stop = "stop",
        /// Stop every CPU.
        StopAll = "stop-all",
        /// Trace.
        Trace = "trace",
    }
}

wire_enum! {
    /// The kind of storage reference a compare matched (D218).
    pub enum ReferenceKind {
        /// Instruction fetch.
        Instruction = "instruction",
        /// Operand fetch.
        Fetch = "fetch",
        /// Store.
        Store = "store",
        /// Implicit fetch.
        ImplicitFetch = "implicit-fetch",
        /// Implicit store.
        ImplicitStore = "implicit-store",
        /// A channel's read from storage.
        IoRead = "io-read",
        /// A channel's write into storage.
        IoWrite = "io-write",
        /// A CCW fetch.
        Ccw = "ccw",
        /// An IDAW fetch.
        Idaw = "idaw",
    }
}

wire_enum! {
    /// A console's backend.
    pub enum ConsoleBackend {
        /// The integrated console (D49).
        Integrated = "integrated",
        /// A telnet console (D163).
        Telnet = "telnet",
    }
}

wire_enum! {
    /// Who wrote a console line.
    pub enum LineSource {
        /// The system.
        System = "system",
        /// The operator.
        Operator = "operator",
    }
}

wire_enum! {
    /// The area a fault is in (D199; D242 Q7).
    pub enum FaultArea {
        /// A track's home address.
        HomeAddress = "ha",
        /// A record's count area.
        Count = "count",
        /// A record's key area.
        Key = "key",
        /// A record's data area, or a block's data field.
        Data = "data",
        /// A block's ID field (the 3370).
        Id = "id",
    }
}

wire_enum! {
    /// An error of the medium (D199).
    pub enum FaultKind {
        /// Correctable.
        Correctable = "correctable",
        /// Temporary.
        Temporary = "temporary",
        /// Permanent.
        Permanent = "permanent",
    }
}

wire_enum! {
    /// Where the file of a device's medium is ([`DeviceFile`]).
    pub enum Library {
        /// The CPC's media library.
        Cpc = "cpc",
        /// The shared one.
        Shared = "shared",
        /// The CPC's image's (D247 Q6).
        Image = "image",
        /// In none of them: a file of the SE's host.
        Host = "host",
    }
}

wire_enum! {
    /// One of the media libraries.
    pub enum MediaLibrary {
        /// The CPC's: the CPC directory, without its control entries.
        Cpc = "cpc",
        /// The shared one.
        Shared = "shared",
        /// The CPC's image's (D247 Q6).
        Image = "image",
    }
}

wire_enum! {
    /// A media file's kind.
    pub enum MediaKind {
        /// A DASD image.
        Dasd = "dasd",
        /// A shadow file (D133).
        Shadow = "shadow",
        /// A tape.
        Tape = "tape",
        /// A deck.
        Cards = "cards",
        /// A printer's output.
        Print = "print",
        /// Something else.
        Other = "other",
    }
}

wire_enum! {
    /// A DASD image's format.
    pub enum DasdFormat {
        /// CKD.
        Ckd = "ckd",
        /// Compressed CKD.
        Cckd = "cckd",
        /// Compressed CKD, 64-bit offsets.
        Cckd64 = "cckd64",
        /// FBA.
        Fba = "fba",
        /// Compressed FBA.
        Cfba = "cfba",
    }
}

wire_enum! {
    /// A compressed image's compression.
    pub enum Compression {
        /// zlib.
        Zlib = "zlib",
        /// bzip2.
        Bzip2 = "bzip2",
        /// None.
        Uncompressed = "none",
    }
}

wire_enum! {
    /// What a check's exit code means.
    pub enum CheckMeaning {
        /// 0.
        Clean = "clean",
        /// 4.
        Warnings = "warnings",
        /// 8.
        Errors = "errors",
        /// 12: locked by another process (D59, D60).
        Locked = "locked",
    }
}

wire_enum! {
    /// An activation profile's kind.
    pub enum ProfileKind {
        /// Reset.
        Reset = "reset",
        /// Load.
        Load = "load",
    }
}

wire_enum! {
    /// A job's state.
    pub enum JobState {
        /// Running.
        Running = "running",
        /// Being cancelled.
        Cancelling = "cancelling",
        /// Ended well.
        Succeeded = "succeeded",
        /// Failed.
        Failed = "failed",
        /// Cancelled.
        Cancelled = "cancelled",
    }
}

wire_enum! {
    /// A user's role (D220 Q7), from the least: each role may do what the
    /// roles below it may (`x-ferrite-role` names the least an operation
    /// needs). The hardware-error simulations are at the top.
    pub enum Role {
        /// The daily tasks.
        Operator = "operator",
        /// And start, stop, restart, interrupt, the CPC's settings.
        AdvancedOperator = "advanced-operator",
        /// And display and alter, configuration, media, DASD.
        SystemProgrammer = "system-programmer",
        /// And check-stop, offload and faults.
        ServiceRepresentative = "service-representative",
    }
}

impl Role {
    /// The role's place in the order; `None` for one this version does
    /// not know.
    pub fn rank(&self) -> Option<u8> {
        match self {
            Self::Operator => Some(0),
            Self::AdvancedOperator => Some(1),
            Self::SystemProgrammer => Some(2),
            Self::ServiceRepresentative => Some(3),
            Self::Unknown(_) => None,
        }
    }

    /// Whether this role may do what `least` may. An unknown role may do
    /// nothing, and nothing that needs an unknown role.
    pub fn allows(&self, least: &Role) -> bool {
        match (self.rank(), least.rank()) {
            (Some(mine), Some(needed)) => mine >= needed,
            _ => false,
        }
    }
}

/// The versions this SE serves, and its build (`/api/version`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Version {
    /// The API's major versions, `v1`.
    pub versions: Vec<String>,
    /// Ferrite's version.
    pub ferrite: String,
    /// The build's commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The versions of the private protocol to the CPC process (Q11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpc_protocols: Option<Vec<u32>>,
    /// This SE process's instance, opaque, compared for equality only:
    /// another means the SE restarted (draft.5).
    pub instance: String,
}

/// The host the SE runs on (`getHost`, D249 Q5): what the host tells,
/// each member absent where it does not; no path, user or environment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Host {
    /// The host's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its operating system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<HostOs>,
    /// Its processors' architecture: `x86_64`, `aarch64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Its processors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processors: Option<HostProcessors>,
    /// Its memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<HostMemory>,
    /// Its load averages; none on Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<HostLoad>,
    /// Percent of all its processors in use over the SE's last sample
    /// second, to one decimal; none in the SE's first second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_busy: Option<f64>,
    /// Seconds since it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uptime_s: Option<u64>,
    /// The file systems the SE's files are on: `cpc`, the CPC
    /// directory's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_systems: Option<Vec<HostFileSystem>>,
}

/// A host's operating system.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostOs {
    /// Its name: `Debian GNU/Linux`, `Darwin`, `Windows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its version: `13`, `15.1.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Its kernel's version: `6.12.48`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
}

/// A host's processors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostProcessors {
    /// The logical processors.
    pub logical: u64,
    /// The physical cores, where the host tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical: Option<u64>,
}

/// A host's memory, in bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostMemory {
    /// All of it.
    pub total: u64,
    /// What a program can still have without swapping.
    pub available: u64,
}

/// A host's load averages: the processes running or ready, on average.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostLoad {
    /// Over the last minute.
    pub one: f64,
    /// Over the last five minutes.
    pub five: f64,
    /// Over the last fifteen minutes.
    pub fifteen: f64,
}

/// A file system the SE's files are on, in bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostFileSystem {
    /// What is on it: `cpc`, the CPC directory.
    pub holds: String,
    /// Its size.
    pub total: u64,
    /// What of it a writer without privileges can still use, as `df`
    /// shows it (on Unix `statvfs`'s `f_bavail`).
    pub available: u64,
}

/// A CPC in a list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CpcSummary {
    /// Its name.
    pub name: String,
    /// Its state.
    pub state: CpcStateName,
    /// Whether it has an exception.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exceptions: Option<bool>,
    /// Its hardware messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_messages: Option<u64>,
}

/// A CPC with its images and CPUs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cpc {
    /// Its name.
    pub name: String,
    /// The SE's description of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its model (`3033`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its serial number: digits 3 to 8 of cpc.toml's `cpu_id`,
    /// `000001` by default (D249 Q1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    /// Its state.
    pub state: CpcStateName,
    /// The private protocol's version its process speaks (Q11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpc_protocol: Option<u32>,
    /// The disruptive job in progress (Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_job: Option<String>,
    /// Whether disruptive tasks are locked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockout_disruptive_tasks: Option<bool>,
    /// The reset profile `activate` uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_profile: Option<String>,
    /// The last power-on reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reset: Option<LastReset>,
    /// The CPC's TN3270 server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tn3270: Option<Tn3270Server>,
    /// Its images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<Image>>,
}

/// A CPC's last power-on reset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LastReset {
    /// The reset profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_profile: Option<String>,
    /// The IOCDS slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iocds: Option<String>,
    /// When (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

/// A CPC's TN3270 server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tn3270Server {
    /// Its address, `127.0.0.1:3270`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

wire_enum! {
    /// Where a system of the SE's catalogue was found (D247 Q7).
    pub enum SystemSource {
        /// Built into ferrite.
        BuiltIn = "built-in",
        /// `$FERRITE_HOME/systems/`.
        Home = "home",
        /// A release directory in the storage root `downloads` that
        /// carries its own `ferrite-system.toml`.
        Release = "release",
    }
}

/// A system of the SE's catalogue (D247 Q7, `listSystems`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct System {
    /// Its name, which `addImage` and `checkSystem` take.
    pub name: String,
    /// Its name as its publisher writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The release's version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Who publishes the release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// The publisher's page of the release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// The hardware template it was accepted on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The image's name it offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// What it needs of the CPC's hardware.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<SystemRequires>,
    /// Where it was found.
    pub source: SystemSource,
    /// Its bases are in the storage root `bases`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed: Option<bool>,
    /// `fetchRelease` downloads its release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetchable: Option<bool>,
    /// Why it cannot be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
}

/// What a system needs of a CPC's hardware.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemRequires {
    /// `S/370`.
    pub architecture: String,
    /// The CPUs.
    pub cpus: SystemCpus,
    /// The least main storage, in MiB.
    pub storage_mib: u32,
    /// The facilities it needs, by their names in cpc.toml.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facilities: Option<Vec<String>>,
    /// The processor models it depends on; none for any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
}

/// The CPUs a system takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCpus {
    /// The fewest.
    pub min: u16,
    /// The most it was accepted with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u16>,
}

/// A system checked against a CPC's hardware (D247 Q3, H3).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCheck {
    /// The system.
    pub system: String,
    /// Its release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The IOCDS slot whose IOCP source was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// The lines of severity E.
    pub errors: u32,
    /// The lines of severity W.
    pub warnings: u32,
    /// The lines.
    pub lines: Vec<CheckLine>,
}

/// A line of a system's check (H3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckLine {
    /// E or W.
    pub severity: Severity,
    /// What is checked, `storage`: an open set.
    pub code: String,
    /// What the line is about, `device 150`.
    pub subject: String,
    /// What the system needs and what the CPC has.
    pub text: String,
    /// The file and statement that would change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// An image: in basic mode a CPC has one (D247 Q6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    /// Its name.
    pub name: String,
    /// Its architecture mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ImageMode>,
    /// Its state.
    pub state: ImageStateName,
    /// The load profile of the last load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_from: Option<String>,
    /// Milliseconds of the host's monotonic clock since the power-on
    /// reset, read with its CPUs' `busy_ms` (D249 Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// Device starts since the power-on reset (D249 Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_starts: Option<u64>,
    /// Device starts a second, to one decimal, of the SE's last sample
    /// second (D249 Q4); none where the CPC's `Status` has not answered
    /// for three sample seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_rate: Option<f64>,
    /// The highest rates since the power-on reset (D277); none from a CPC
    /// process that does not keep them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highest_rates: Option<HighestRates>,
    /// The system put on the CPC as the image; none for the CPC's own
    /// image (D247 Q6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The system's release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Why the image's directory cannot be read (D247 Q6); none for an
    /// image that is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// Its CPUs.
    pub cpus: Vec<CpuState>,
}

/// The highest rates of an image since the power-on reset (`maxrates`,
/// D277), each over a second and with the time at its end; a rate and its
/// time are none until something was counted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HighestRates {
    /// Millions of instructions a second, of all CPUs together, to three
    /// places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mips: Option<f64>,
    /// When it was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mips_at: Option<String>,
    /// Device starts a second, to one decimal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_rate: Option<f64>,
    /// When it was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_rate_at: Option<String>,
}

/// A CPU's state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CpuState {
    /// Its address.
    pub address: CpuAddress,
    /// Its state.
    pub state: CpuStateName,
    /// The PSW's wait bit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<bool>,
    /// A disabled wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_wait: Option<bool>,
    /// The PSW.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psw: Option<Hex>,
    /// What stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
    /// The test indicator (D218 Q8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<bool>,
    /// An order to it is given and not yet performed (D220 A2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<bool>,
    /// Its rate control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Rate>,
    /// Instructions executed since the power-on reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<u64>,
    /// Percent of the SE's last sample second the CPU executed, not
    /// waiting, to one decimal (D249 Q4): busy time over the host's wall
    /// time, so a CPU thread the host does not schedule counts as busy,
    /// as the guest's own measures count it. None where the CPC's
    /// `Status` has not answered for three sample seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utilization: Option<f64>,
    /// Milliseconds it executed, not waiting, since the power-on reset
    /// (D249 Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_ms: Option<u64>,
    /// What it did in the instruction step that its last stop ended, the
    /// lines of FE0211I after the first (D263).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Vec<String>>,
}

/// All of a CPU (`display cpu`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CpuDisplay {
    /// Its state.
    #[serde(flatten)]
    pub cpu: CpuState,
    /// The general registers, 16.
    pub gpr: Vec<Hex>,
    /// The control registers, 16.
    pub cr: Vec<Hex>,
    /// The floating-point registers.
    pub fpr: Vec<Hex>,
    /// The prefix.
    pub prefix: Hex,
    /// The CPU timer.
    pub timer: Hex,
    /// The clock comparator.
    pub ckc: Hex,
    /// The channel set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_set: Option<u32>,
}

/// A set of registers, displayed or altered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterSet {
    /// Which.
    pub set: RegisterSetName,
    /// Their values.
    pub values: Vec<Hex>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(RegisterSet { set => "set", values => "values" });

/// Bytes of storage, displayed or altered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StorageBlock {
    /// The address's space.
    pub space: Space,
    /// The address.
    pub address: Hex,
    /// The CPU whose prefix or translation applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// The bytes.
    pub data: Hex,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(StorageBlock {
    space => "space",
    address => "address",
    cpu => "cpu",
    data => "data",
});

/// The storage keys of the 2K blocks, displayed or altered (`displayKeys`,
/// `alterKeys`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageKeys {
    /// The first block's address.
    pub address: Hex,
    /// The block's size, 2048.
    pub block_size: u32,
    /// A key a block.
    pub keys: Vec<Hex>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(StorageKeys {
    address => "address",
    block_size => "block_size",
    keys => "keys",
});

/// A dump the SE keeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dump {
    /// Its id.
    pub id: String,
    /// When.
    pub time: String,
    /// Why.
    pub reason: DumpReason,
    /// Its size in bytes.
    pub size: u64,
}

/// An address compare (D218), set or listed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Compare {
    /// Its number, 1 to 8; read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u8>,
    /// What it matches.
    pub kind: CompareKind,
    /// The address.
    pub address: Hex,
    /// The address's space; default logical, absolute for io.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<CompareSpace>,
    /// What it does; default stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<CompareAction>,
    /// The CPU whose references are compared, or for io the CPU that
    /// stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// Its hits; read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hits: Option<u64>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

impl Check for Compare {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        self.extra.check_at(at, errors);
        if self.number.is_some() {
            errors.push(FieldError::member(&at.child("number"), "read-only"));
        }
        self.kind.check_at(&at.child("kind"), errors);
        self.address.check_at(&at.child("address"), errors);
        self.space.check_at(&at.child("space"), errors);
        self.action.check_at(&at.child("action"), errors);
        self.cpu.check_at(&at.child("cpu"), errors);
        if self.hits.is_some() {
            errors.push(FieldError::member(&at.child("hits"), "read-only"));
        }
    }
}

/// An entry of the compare trace (D218 Q5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceEntry {
    /// Its sequence number.
    pub sequence: u64,
    /// The compare that matched, 1 to 8.
    pub compare: u8,
    /// The CPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// The device, for an io compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceNumber>,
    /// The reference.
    pub kind: ReferenceKind,
    /// The address's space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<CompareSpace>,
    /// The address.
    pub address: Hex,
    /// The PSW.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psw: Option<Hex>,
    /// The general registers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpr: Option<Vec<Hex>>,
}

/// A console of the CPC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Console {
    /// Its device.
    pub device: DeviceNumber,
    /// Its type, `3215`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its backend.
    pub backend: ConsoleBackend,
    /// A read waits: the PROCEED light (FE0501I).
    pub read_waiting: bool,
    /// Lines typed ahead, up to 16.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_ahead: Option<u32>,
    /// A telnet console's client is connected (D241 Q3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<bool>,
}

/// A line of a console.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsoleLine {
    /// Its event sequence number.
    pub sequence: u64,
    /// When.
    pub time: String,
    /// The console.
    pub device: DeviceNumber,
    /// Who wrote it.
    pub source: LineSource,
    /// A message that waits for the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<bool>,
    /// The text.
    pub text: String,
}

/// A device of the IOCDS in use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// Its number.
    pub number: DeviceNumber,
    /// Its type, `3350`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its control units (D198).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_units: Option<Vec<String>>,
    /// Its paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// Whether its backend is attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached: Option<bool>,
    /// Why the power-on reset did not attach it, as it said (D242 step
    /// 3-1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_attached: Option<String>,
    /// Its backend, `ckd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Whether it is ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    /// Its LU name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lu: Option<String>,
    /// The client connected to a display or a telnet console.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Its medium.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medium: Option<DeviceMedium>,
    /// Its starts since the power-on reset, by this CPC's CPUs and its
    /// load (D249 Q2, Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<u64>,
    /// The image whose system its entry of emio.toml belongs to (D247);
    /// none for the CPC's own devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// The medium a device has, as the SE shows it: a disk's image, a tape on
/// a drive, a deck in a reader's hopper, the file of a printer or a punch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceMedium {
    /// The file.
    pub file: DeviceFile,
    /// A binary deck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<bool>,
    /// End of file after the deck; false: noeof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eof: Option<bool>,
    /// A disk or a tape that is not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

/// The file of a device's medium: of a media library, which a
/// [`MediaRef`] can name, or another of the SE's host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFile {
    /// The library, or `host`.
    pub library: Library,
    /// The path, relative to the library; of `host`, relative to the CPC
    /// directory where it is in it, else absolute.
    pub path: String,
}

/// A medium to mount (`mount`): a deck in a reader's hopper, a tape on a
/// drive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Medium {
    /// The file.
    pub file: MediaRef,
    /// A binary deck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<bool>,
    /// End of file after the deck; false: noeof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eof: Option<bool>,
    /// A tape without write ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(Medium {
    file => "file",
    binary => "binary",
    eof => "eof",
    read_only => "read_only",
});

/// An error of a disk's medium (D199; D242 Q7): a request of setFault, an
/// element of listFaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    /// Where it is: a track or a block.
    pub place: FaultPlace,
    /// The area of the place it is in.
    pub area: FaultArea,
    /// The error.
    pub kind: FaultKind,
    /// The times it still acts; absent: until it is cleared. Not 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<u32>,
    /// A correctable fault's first byte in error, from the start of the
    /// area; default 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u32>,
    /// A correctable fault's bits in error from that byte on, whole bytes;
    /// default `80`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<Hex>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(Fault {
    place => "place",
    area => "area",
    kind => "kind",
    times => "times",
    at => "at",
    pattern => "pattern",
});

/// Where a fault is: a CKD drive's track or an FBA drive's block, one of
/// the two.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaultPlace {
    /// A track, of a CKD drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<FaultTrack>,
    /// A block, of an FBA drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<u64>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(FaultPlace {
    track => "track",
    block => "block",
});

/// A track a fault is on, with the record for a count, key or data area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaultTrack {
    /// The cylinder.
    pub cylinder: u32,
    /// The head.
    pub head: u32,
    /// The record; absent for the home address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<FaultRecord>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(FaultTrack {
    cylinder => "cylinder",
    head => "head",
    record => "record",
});

/// The record of a track a fault is in, one of the two: by its place on
/// the track (0 is R0), or each record whose count area has this record
/// number, the R of its CCHHR (D225).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaultRecord {
    /// Its place on the track, 0 for R0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
    /// Its record number, 0 to 255.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(FaultRecord {
    place => "place",
    id => "id",
});

/// A file of a media library, as a request names it (Q10).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    /// The library; default cpc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<MediaLibrary>,
    /// The path, relative to the library, `/` between directories.
    pub path: String,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

impl MediaRef {
    /// A file of a library.
    pub fn new(library: MediaLibrary, path: impl Into<String>) -> Self {
        Self {
            library: Some(library),
            path: path.into(),
            extra: Extra::default(),
        }
    }
}

check_members!(MediaRef { library => "library", path => "path" });

/// A file of a media library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaFile {
    /// The library.
    pub library: MediaLibrary,
    /// The path.
    pub path: String,
    /// Its kind.
    pub kind: MediaKind,
    /// A shadow file's base image (D133).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The library that `base` is a path of, given with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_library: Option<MediaLibrary>,
    /// Its size in bytes.
    pub size: u64,
    /// When modified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// Its media ETag.
    pub etag: String,
    /// This SE's CPC's devices that have it attached (D59, D60).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use_by: Option<Vec<InUse>>,
    /// Its lock is held by a process that is not this SE's CPC: another
    /// CPC on this host or another program, which the SE cannot name
    /// (D231 Q2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

/// A device of a CPC that has a volume attached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InUse {
    /// The CPC.
    pub cpc: String,
    /// The device.
    pub device: DeviceNumber,
}

/// The result of a check's job (`checkDasd`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DasdCheckResult {
    /// As the command's: 0, 4, 8 or 12.
    pub exit_code: u8,
    /// What it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<CheckMeaning>,
    /// Whether it repaired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired: Option<bool>,
}

/// What a write of a configuration file did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StoreResult {
    /// A JSON write dropped the file's comments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comments_dropped: Option<bool>,
    /// The replaced file's name, `<name>.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_as: Option<String>,
}

/// A configuration file as JSON (`TomlDocument`), by the keys of
/// docs/reference/configuration.md.
pub type TomlDocument = toml::Table;

/// A profile in a list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileSummary {
    /// Its name.
    pub name: String,
    /// Its kind.
    pub kind: ProfileKind,
    /// Its description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether it is in use.
    pub in_use: bool,
}

/// An IOCDS slot (D242 Q3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IocdsSlot {
    /// Its name: A0 to A3, or another slot's of the CPC directory.
    pub slot: String,
    /// From ID MSG1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The IOCDS of the last power-on reset.
    pub active: bool,
    /// Write-protected.
    pub write_protected: bool,
    /// When built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<String>,
    /// The source's checksum in the IOCDS's header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_checksum: Option<String>,
    /// Whether the source is the one the IOCDS was built from; absent
    /// without an IOCDS or without a source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<bool>,
    /// Why the slot's IOCDS cannot be used, where it cannot (FE0118E,
    /// FE0119E).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
}

/// A long operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Its id.
    pub id: String,
    /// The operation, `load`.
    pub operation: String,
    /// The object, as a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Its state.
    pub state: JobState,
    /// The user it acts for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_user: Option<String>,
    /// When created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// When ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// What it does now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// Its result, by operation ([`DasdCheckResult`] for a check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<toml::Table>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Problem>,
    /// Its messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<Message>>,
    /// The `Ferrite-Request-Id` of the request that made it (draft.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// An FE message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Its identifier, `FE0204I`.
    pub id: String,
    /// Its severity.
    pub severity: Severity,
    /// Its text.
    pub text: String,
    /// When.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// The CPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// The device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceNumber>,
    /// The user an operation acted for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_user: Option<String>,
    /// The `Ferrite-Request-Id` of the operation it tells of: the log's
    /// entry of an operation, FE0816I (D244 Q1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The line of the IOCP source that a build's message is about,
    /// counted from 1; none where it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// A message kept until deleted (D220 Q14): a hardware message, a W, E
/// or F message that tells of the CPC or of the SE itself (D244 Q2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HardwareMessage {
    /// The message.
    #[serde(flatten)]
    pub message: Message,
    /// Its number, by which it is deleted.
    pub number: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_ordered() {
        let op = Role::Operator;
        let sp = Role::SystemProgrammer;
        let sr = Role::ServiceRepresentative;
        assert!(sp.allows(&op));
        assert!(sr.allows(&sp));
        assert!(!op.allows(&Role::AdvancedOperator));
        assert!(!Role::Unknown("admin".into()).allows(&op));
        assert!(!sr.allows(&Role::Unknown("x".into())));
    }

    #[test]
    fn enums_take_unknown_values_and_check_refuses_them() {
        let s: CpcStateName = toml::Value::String("melted".into()).try_into().unwrap();
        assert_eq!(s, CpcStateName::Unknown("melted".into()));
        assert_eq!(s.name(), "melted");
        let e = s.check().unwrap_err();
        assert!(e[0].detail.contains("`melted`"), "{}", e[0].detail);
        assert!(CpcStateName::from_name("operating").check().is_ok());
    }

    #[test]
    fn a_request_names_its_unknown_members_with_pointers() {
        let m: Medium = toml::from_str(
            "binary = true\nspeed = 3\n[file]\npath = \"a\"\nlibrary = \"tape-vault\"\nzz = 1\n",
        )
        .unwrap();
        let errors = m.check().unwrap_err();
        let mut at: Vec<_> = errors.iter().map(|e| e.pointer.clone().unwrap()).collect();
        at.sort();
        assert_eq!(at, ["/file/library", "/file/zz", "/speed"]);
    }

    #[test]
    fn compare_refuses_read_only_members() {
        let c: Compare =
            toml::from_str("kind = \"store\"\naddress = \"1000\"\nnumber = 2\nhits = 0\n").unwrap();
        let at: Vec<_> = c
            .check()
            .unwrap_err()
            .into_iter()
            .map(|e| e.pointer.unwrap())
            .collect();
        assert_eq!(at, ["/number", "/hits"]);
    }
}
