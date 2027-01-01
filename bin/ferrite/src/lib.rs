//! The power-on reset and load of a CPC from its directory (D41): the
//! all-in-one stage before the HMC and SE. The IOCP source of the reset
//! profile's IOCDS slot is compiled; each device of the IOCDS is attached
//! at its S/370 address in its channel set (D55) with the backend of the
//! EMIO map; the TN3270 displays are registered for the server, and a
//! 3215 with the backend `integrated` is the console of `ferrite run`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use ferrite_arch_s370::{ChannelType, Configuration, Cpu, Psw, RateControl, Reset, RunState};
use ferrite_arch_s370::{FacilityState, NotInstalled};
use ferrite_ccw::{DataTransfer, Device, Due, Effect, Failure, Flushed, Interface, PATHS, Paths};
use ferrite_cpc::{ConnectScreen, Connecting, Fate, Input, Machine, Request, host_tod};
use ferrite_devices::console::{Entered, Ibm3215};
use ferrite_devices::ctca::{self, Ctca};
use ferrite_devices::ctci::{self, Ctci};
use ferrite_devices::ctct::{self, Ctct};
use ferrite_devices::dasd::chart;
use ferrite_devices::dasd::faults as medium_faults;
use ferrite_devices::dasd::medium;
use ferrite_devices::dasd::{
    Attachment3380, Channel, Dasd, Director, Geometry, IBM_2314, IBM_2314_MODEL_1, IBM_3330,
    IBM_3330_11, IBM_3344, IBM_3350, MODELS_3340, MODELS_3344, MODELS_3375, MODELS_3380,
    MODELS_3390, PathGroupIds, Places, Route, Standing, StorageControl, UsageCounts, Writes,
    ibm_3344_address, model_of, on_3830_model_2, on_3880, on_3880_3380, with_speed_matching_buffer,
};
use ferrite_devices::display::ControlUnit as DisplayUnit;
use ferrite_devices::ds3270::{Model, usable_size};
use ferrite_devices::fba::{self, FbaDrive};
use ferrite_devices::ibm2703::{self, Ibm2703, Line, Pace};
use ferrite_devices::ibm3480::Ibm3480;
use ferrite_devices::printer::ibm3287::{self, Ibm3287};
use ferrite_devices::printer::{
    Output, Printer,
    ibm3211::{self, Ibm3211},
};
use ferrite_devices::punch::{CardPunch, Model as PunchModel};
use ferrite_devices::reader::{Card, CardReader};
use ferrite_devices::shared::{self, Alternate, Link, Remote, Served};
use ferrite_devices::tape::{Tape, Unloads};
use ferrite_host::bsc;
use ferrite_host::ibm2741;
use ferrite_host::linecon::{self, LineConsole};
use ferrite_host::listen::{self, Door};
use ferrite_host::nat::{self, Nat};
use ferrite_host::outbox::UNREAD;
use ferrite_host::room::{self, Room};
use ferrite_host::server::{Client, QUERY_TIME, Registry, Reply, Unattributed, Why};
use ferrite_host::teletype::{self, Station, Terminal};
use ferrite_media::ckd::{CkdImage, Fsync, SyncFile};
use ferrite_media::fba::FbaImage;
use ferrite_media::shared::Positioned;
use ferrite_media::tape::{Method, Options, TapeImage};
use ferrite_mem::MainStorage;
use ferrite_se::config::{
    Backend, Code2741, ControlUnitHardware, Cpc, CpcDirectory, DeckFormat, DeviceHardware,
    EighthBit, Element2741, Emio, LineEnd, LoadProfile, Network, TerminalControl,
};
use ferrite_system::stamp;

pub mod api;
pub mod compare;
pub use ferrite_command::console;
pub mod cpc;
pub mod descriptors;
pub use ferrite_dasd as dasd;
pub mod ending;
pub mod entries;
pub mod hardware;
pub mod images;
pub mod import;
pub mod inprocess;
pub mod inspect;
pub use ferrite_command::message;

use crate::socket_punch::{Endpoint, Limits, SocketPunch};
pub mod orders;
pub mod run_log;
pub mod screen;
pub mod script;
pub mod se;
pub mod service;
pub mod socket_punch;
pub mod socket_reader;
pub mod systems;
pub mod transcript;
pub mod version;

/// The unit tests' scratch directories, the integration tests' guard.
#[cfg(test)]
#[path = "../tests/common/scratch.rs"]
pub(crate) mod scratch;

/// The ports of the unit tests, given out once.
#[cfg(test)]
#[path = "../../../crates/host/src/free_port.rs"]
mod free_port;

#[cfg(test)]
mod scratch_tests {
    use super::scratch::Scratch;

    /// The guard removes its directory when it goes, and when the test
    /// that holds it panics (/tmp once filled with what panicking
    /// tests had left).
    #[test]
    fn a_scratch_directory_goes_with_its_guard_also_on_a_panic() {
        let d = Scratch::new("scratch-dropped");
        let path = d.to_path_buf();
        std::fs::write(d.join("file"), b"data").unwrap();
        assert!(path.is_dir());
        drop(d);
        assert!(!path.exists());
        if std::env::var_os("FERRITE_KEEP_SCRATCH").is_some() {
            return;
        }
        let path =
            std::env::temp_dir().join(format!("ferrite-scratch-panicked-{}", std::process::id()));
        let panicked = std::thread::spawn(|| {
            let d = Scratch::new("scratch-panicked");
            std::fs::write(d.join("file"), b"data").unwrap();
            panic!("the test panics");
        })
        .join();
        assert!(panicked.is_err());
        assert!(!path.exists());
    }
}
use ferrite_se::iocds::{self as slot_iocds, Slot, Source};
use ferrite_se::iocp::{self, ChannelType as IocpType, Iocds, Severity};
use message::{Message, number};

/// A CPC after power-on reset.
pub struct PoweredOn {
    /// The machine.
    pub machine: Machine,
    /// The IOCDS in use.
    pub iocds: Iocds,
    /// The displays for TN3270 sessions and the consoles for telnet
    /// clients, as the power-on reset made them (D242 step 3-1): their
    /// devices and names, and the consoles' state, which they share.
    /// Whether a display is in use, and by whom, is
    /// not kept here but in [`PoweredOn::sessions`].
    pub registry: Registry,
    /// The displays the TN3270 server assigns from, shared with it: which
    /// session has a display, and its client's address (D242 Q5). A copy
    /// of [`PoweredOn::registry`] at the power-on reset.
    pub sessions: Arc<Mutex<Registry>>,
    /// The devices of the IOCDS the power-on reset did not attach, with
    /// why, as their notes say it (D242 Q5, note N2).
    pub unattached: BTreeMap<u16, String>,
    /// The media the operator gave the tape drives and the card readers,
    /// by device number, as the CPC opened them (D242 Q5, note N4): a
    /// tape's, shown while it is mounted; a reader's last deck, shown
    /// while cards are left.
    pub mounted: BTreeMap<u16, ferrite_control::MediumState>,
    /// What the reset reported: IOCP warnings, devices not attached.
    pub notes: Vec<Message>,
    /// The devices whose media the operator changes, by device number.
    pub media: BTreeMap<u16, Medium>,
    /// The card readers that take decks from sockets.
    pub socket_readers: Vec<SocketReader>,
    /// The card punches that send their cards over TCP.
    pub socket_punches: Vec<SocketPunch>,
    /// The 2703 lines whose terminals connect by telnet, by port.
    pub telnet_lines: Vec<TelnetLines>,
    /// The other ends of the 2703's BSC lines.
    pub bsc_lines: Vec<BscLine>,
    /// The TCPNJE links, by device number, with what the end of the run has
    /// to tell of them.
    pub nje_links: NjeLinks,
    /// The integrated console, if a 3215 or a 1052 has it.
    pub console: Option<IntegratedConsole>,
    /// The networks of CTCI devices, running while this lives.
    pub networks: Vec<NetworkUp>,
    /// Who stopped each CPU, by CPU address, while it is held: the
    /// operator, a compare, the instruction step or a load and stop
    /// (D218); `start` without an address starts these again. None for a
    /// CPU not held.
    pub stopped_by: Vec<Option<ferrite_control::StoppedBy>>,
    /// The disks whose image files the run writes, by I/O address, with
    /// the file written: what the end of the run closes, named while it
    /// has not (D183).
    pub written: BTreeMap<u16, PathBuf>,
    /// The disks for `offload` and FE0231W (D197), by the addresses of
    /// their paths and by their device numbers.
    pub offloads: ByDevice<Offloadable>,
    /// The disks for `fault` (D199 Q4), by the addresses of their paths
    /// and by their device numbers: a drive's faults, or why it has none.
    pub faults: ByDevice<Faultable>,
    /// The last load failed after it had reset the system; a load refused
    /// before leaves this as it is.
    pub load_failed: bool,
    /// The address the TN3270 server listens on, as bound, once it
    /// listens (D241 Q4).
    pub tn3270: Option<String>,
}

/// Disks as the operator's commands and the service element's orders find
/// them (D197, D199 Q4): by device number and by the address of each of
/// their paths. The operator names either, the address of a path first;
/// the service element a device number only (D242 step 3-1), so that a
/// path whose address is another device's number does not stand for that
/// device.
#[derive(Debug)]
pub struct ByDevice<T> {
    numbers: BTreeMap<u16, T>,
    addresses: BTreeMap<u16, T>,
}

impl<T> Default for ByDevice<T> {
    fn default() -> Self {
        Self {
            numbers: BTreeMap::new(),
            addresses: BTreeMap::new(),
        }
    }
}

impl<T> ByDevice<T> {
    /// The operator's: the disk with a path at `n`, else the one numbered
    /// `n`.
    pub fn at(&self, n: u16) -> Option<&T> {
        self.addresses.get(&n).or_else(|| self.numbers.get(&n))
    }

    /// The service element's: the disk numbered `n`.
    pub fn numbered(&self, n: u16) -> Option<&T> {
        self.numbers.get(&n)
    }

    /// Each entry: by the address of a path, then by device number.
    fn iter(&self) -> impl Iterator<Item = (&u16, &T)> {
        self.addresses.iter().chain(&self.numbers)
    }

    /// The disk numbered `n`, unless one is already.
    fn number(&mut self, n: u16, entry: T) {
        self.numbers.entry(n).or_insert(entry);
    }

    /// The disk with a path at `address`.
    fn address(&mut self, address: u16, entry: T) {
        self.addresses.insert(address, entry);
    }
}

#[cfg(test)]
mod by_device_tests {
    use super::ByDevice;

    /// A path whose address is another disk's device number (D242 step
    /// 3-1): the operator's `at` finds the disk of that path, the
    /// service element's `numbered` the disk of that
    /// number; a number that is no path's address is found by both.
    #[test]
    fn a_number_is_not_taken_by_another_disks_path() {
        let mut disks = ByDevice::default();
        // Disk A, number 190, at 190 and on an alternate path at 290.
        disks.number(0x190, "A");
        disks.address(0x190, "A");
        disks.address(0x290, "A");
        // Disk B, number 290, at 390.
        disks.number(0x290, "B");
        disks.address(0x390, "B");
        assert_eq!(disks.at(0x290), Some(&"A"));
        assert_eq!(disks.numbered(0x290), Some(&"B"));
        assert_eq!(disks.numbered(0x390), None);
        assert_eq!(
            (disks.at(0x190), disks.numbered(0x190)),
            (Some(&"A"), Some(&"A"))
        );
        // A number is the first disk's.
        disks.number(0x190, "C");
        assert_eq!(disks.numbered(0x190), Some(&"A"));
        assert_eq!(disks.iter().count(), 5);
    }
}

/// A disk as `fault` finds it (D199 Q4).
#[derive(Clone, Debug)]
pub enum Faultable {
    /// A drive whose medium the operator may give faults.
    Faults {
        /// Its faults.
        faults: medium_faults::Faults,
        /// The drive's device number.
        number: u16,
    },
    /// A disk whose medium is not this CPC's to fault: why.
    Refused(String),
}

/// `fault <device> ...` (D199 Q4): set a fault on the medium of the disk
/// at `n`, an address of one of its paths or its device number (FE0232I),
/// list its faults (FE0233I) or clear them (FE0234I); refused for a disk
/// whose faults are not modelled, another CPC's drive, anything not a
/// disk and operands beyond the drive (FE0235W).
pub fn fault(on: &PoweredOn, n: u16, words: &[&str]) -> Message {
    fault_of(on.faults.at(n), n, words)
}

/// `fault` as the service element orders it: `n` is a device number only
/// (D242 step 3-1).
pub fn fault_numbered(on: &PoweredOn, n: u16, words: &[&str]) -> Message {
    fault_of(on.faults.numbered(n), n, words)
}

/// `fault` of the disk found at `n`.
fn fault_of(found: Option<&Faultable>, n: u16, words: &[&str]) -> Message {
    let refused =
        |why: String| Message::warning(number::FAULT_REFUSED, format!("fault {n:03X}: {why}"));
    let (faults, number) = match found {
        Some(Faultable::Faults { faults, number }) => (faults, *number),
        Some(Faultable::Refused(why)) => return refused(why.clone()),
        None => return refused(format!("no disk at {n:03X}")),
    };
    match medium_faults::parse(words) {
        Err(why) => refused(why),
        Ok(medium_faults::Order::List) => {
            let listed = faults.list();
            let text = if listed.is_empty() {
                "none".to_string()
            } else {
                listed
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            Message::info(
                number::FAULTS_LISTED,
                format!("device {number:03X}: faults: {text}"),
            )
        }
        Ok(medium_faults::Order::Clear(selector)) => {
            let n = faults.clear(selector);
            let place = selector.map_or_else(String::new, |s| format!(" at {s}"));
            Message::info(
                number::FAULTS_CLEARED,
                format!("device {number:03X}: {n} fault(s) cleared{place}"),
            )
        }
        Ok(medium_faults::Order::Set(fault)) => {
            let text = fault.to_string();
            match faults.set(fault) {
                Ok(replaced) => Message::info(
                    number::FAULT_SET,
                    format!(
                        "device {number:03X}: fault {text}{}",
                        if replaced {
                            ", in place of the one there"
                        } else {
                            ""
                        }
                    ),
                ),
                Err(why) => refused(why),
            }
        }
    }
}

/// A disk as `offload` finds it (D197 Q3).
#[derive(Clone, Debug)]
pub enum Offloadable {
    /// A drive with usage counts, through one of its paths.
    Counts {
        /// Its counts.
        usage: UsageCounts,
        /// The interface of that path: the drive's own, or an alternate
        /// path's (D211).
        interface: ferrite_ccw::Interface,
        /// The drive's device number.
        number: u16,
    },
    /// A disk without counts the operator may make owe an offload: why.
    Refused(String),
}

/// `offload`: the drive at `n`, an address of one of its paths or its
/// device number, owes an offload on that path, as if a count had reached
/// its width (D197 Q3; FE0229I); refused for a disk without usage counts,
/// another CPC's drive and anything not a disk (FE0230W).
pub fn offload(on: &PoweredOn, n: u16) -> Message {
    offload_of(on.offloads.at(n), n)
}

/// `offload` as the service element orders it: `n` is a device number
/// only (D242 step 3-1).
pub fn offload_numbered(on: &PoweredOn, n: u16) -> Message {
    offload_of(on.offloads.numbered(n), n)
}

/// `offload` of the disk found at `n`.
fn offload_of(found: Option<&Offloadable>, n: u16) -> Message {
    match found {
        Some(Offloadable::Counts {
            usage,
            interface,
            number,
        }) => {
            usage.offload(*interface);
            let path = if *number == n {
                String::new()
            } else {
                format!(" on its path at {n:03X}")
            };
            Message::info(
                number::OFFLOAD,
                format!(
                    "device {number:03X} owes an offload{path}: the next Start I/O there presents \
                     unit check with its usage counts (a width reached, simulated)"
                ),
            )
        }
        Some(Offloadable::Refused(why)) => {
            Message::warning(number::OFFLOAD_REFUSED, format!("offload {n:03X}: {why}"))
        }
        None => Message::warning(
            number::OFFLOAD_REFUSED,
            format!("offload {n:03X}: no disk with usage counts at {n:03X}"),
        ),
    }
}

/// FE0231W after a system reset, which keeps the usage counts (D197 Q2):
/// each drive whose counts on a path of this CPC owe an offload or come
/// within reach of their width, once per drive, its paths by address.
pub fn usage_standing(on: &PoweredOn) -> Vec<Message> {
    let mut drives: BTreeMap<u16, (&UsageCounts, BTreeMap<ferrite_ccw::Interface, u16>)> =
        BTreeMap::new();
    for (&at, entry) in on.offloads.iter() {
        if let Offloadable::Counts {
            usage,
            interface,
            number,
        } = entry
        {
            // A path's address; a device number that is not one stands for
            // the drive's own path only where no address names it.
            let paths = &mut drives.entry(*number).or_insert((usage, BTreeMap::new())).1;
            let own = paths.entry(*interface).or_insert(at);
            if at != *number && *own == *number {
                *own = at;
            }
        }
    }
    let mut warnings = Vec::new();
    for (number, (usage, paths)) in drives {
        let items: Vec<String> = usage
            .standing()
            .into_iter()
            .map(|(interface, standing)| {
                let at = paths.get(&interface).copied().unwrap_or(number);
                match standing {
                    Standing::Owed => format!("an offload owed at {at:03X}"),
                    Standing::Near {
                        counter,
                        count,
                        width,
                    } => format!("{counter} {count} of {width} at {at:03X}"),
                }
            })
            .collect();
        if !items.is_empty() {
            warnings.push(Message::warning(
                number::USAGE_KEPT,
                format!(
                    "device {number:03X}: usage counts kept over the system reset: {}",
                    items.join("; ")
                ),
            ));
        }
    }
    warnings
}

/// What the integrated console shows its operator: part of the CPC's
/// control interface (D224 Q4).
pub use ferrite_control::ConsoleOutput;
pub use ferrite_media::name::shadow_name;

/// Where the output of the integrated console goes.
pub type Sink = Box<dyn FnMut(ConsoleOutput) + Send>;

/// The integrated console of `ferrite run`: a 3215 whose operator types
/// at the prompt of `ferrite run`, lines that begin with `/`.
#[derive(Clone)]
pub struct IntegratedConsole {
    /// The device number.
    pub device: u16,
    /// The console printer-keyboard.
    pub unit: Arc<Mutex<Ibm3215>>,
    sink: Arc<Mutex<Sink>>,
    /// The count typed ahead the sink was told last.
    told: Arc<AtomicUsize>,
}

impl IntegratedConsole {
    /// The output goes to `sink` from now on; until then, the printed text
    /// goes to standard output.
    pub fn set_sink(&self, sink: Sink) {
        *self.sink.lock().unwrap() = sink;
    }

    /// Tells the sink the count typed ahead, if it changed.
    fn tell_typed_ahead(&self) {
        tell_typed_ahead(&self.unit, &self.sink, &self.told);
    }
}

/// Tells `sink` the count of lines and CANCELs typed ahead at `unit`
/// (version 5, draft.9), if it is not the count told last (`told`). It is
/// told under the unit's lock, so that the counts of the operator's
/// thread and of the channel's go out in the order of their changes; the
/// integrated console's sinks take no unit's lock.
fn tell_typed_ahead(unit: &Mutex<Ibm3215>, sink: &Mutex<Sink>, told: &AtomicUsize) {
    let unit = unit.lock().unwrap();
    let now = unit.typed_ahead();
    if told.swap(now, Ordering::SeqCst) != now {
        let mut sink = sink.lock().unwrap();
        sink(ConsoleOutput::TypedAhead(
            u16::try_from(now).unwrap_or(u16::MAX),
        ));
    }
    drop(unit);
}

/// What a telnet console's client is given of the device's output: not
/// the count typed ahead, which its client is not told.
fn line_output(o: ConsoleOutput) -> Option<linecon::Output> {
    match o {
        ConsoleOutput::Printed { text, typed } => Some(linecon::Output::Printed { text, typed }),
        ConsoleOutput::Proceed(p) => Some(linecon::Output::Proceed(p)),
        ConsoleOutput::Alarm => Some(linecon::Output::Alarm),
        ConsoleOutput::TypedAhead(_) => None,
    }
}

/// The text printed on standard output.
fn print_on_stdout(output: ConsoleOutput) {
    if let ConsoleOutput::Printed { text, .. } = output {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
}

/// The 3215 of a console: after each operation, what it printed, its
/// alarm, and the PROCEED light go to the sink; of the integrated console
/// (`told`), the count typed ahead too.
struct ConsoleUnit {
    unit: Arc<Mutex<Ibm3215>>,
    sink: Arc<Mutex<Sink>>,
    proceed: bool,
    /// The integrated console's count typed ahead told last; `None` for
    /// a telnet console.
    told: Option<Arc<AtomicUsize>>,
}

impl ConsoleUnit {
    fn emit(&mut self) {
        let (printed, alarms, proceed) = {
            let mut u = self.unit.lock().unwrap();
            (u.take_output(), u.take_alarms(), u.proceed())
        };
        {
            let mut sink = self.sink.lock().unwrap();
            for p in printed {
                sink(ConsoleOutput::Printed {
                    text: p.text,
                    typed: p.typed,
                });
            }
            for _ in 0..alarms {
                sink(ConsoleOutput::Alarm);
            }
            if proceed != self.proceed {
                self.proceed = proceed;
                sink(ConsoleOutput::Proceed(proceed));
            }
        }
        if let Some(told) = &self.told {
            tell_typed_ahead(&self.unit, &self.sink, told);
        }
    }
}

impl Device for ConsoleUnit {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let status = self.unit.lock().unwrap().execute(command, data);
        self.emit();
        status
    }

    fn status_due(&mut self, now: u64) -> Option<u64> {
        self.unit.lock().unwrap().status_due(now)
    }

    fn status(&mut self) -> Option<u8> {
        self.unit.lock().unwrap().status()
    }

    fn waiting(&mut self) -> bool {
        self.unit.lock().unwrap().waiting()
    }

    fn halt(&mut self) -> u8 {
        let status = self.unit.lock().unwrap().halt();
        self.emit();
        status
    }

    fn reset(&mut self) {
        self.unit.lock().unwrap().reset();
        self.emit();
    }
}

/// The operator types a line at the integrated console and presses END:
/// the input of the read that waits, or else REQUEST is pressed; behind a
/// line not yet read it waits, and REQUEST is pressed again (D117); the
/// message for the operator, if any.
pub fn type_at_console(on: &mut PoweredOn, text: &str) -> Result<Option<Message>, String> {
    let Some(c) = &on.console else {
        return Err(
            "no integrated console: a 3215 or 1052 with backend = \"integrated\" in emio.toml"
                .into(),
        );
    };
    let device = c.device;
    let entered = c
        .unit
        .lock()
        .unwrap()
        .type_line(ferrite_media::ebcdic::encode(text))
        .map_err(|e| format!("{device:03X}: {e}"))?;
    c.tell_typed_ahead();
    on.machine.io().signal();
    Ok(entered_message(device, entered, "the line"))
}

/// The operator presses CANCEL at the integrated console (N73): the read
/// that waits, or the next read, ends with unit exception;
/// with a line held for the next read, CANCEL takes its place (D117); the
/// message for the operator, if any.
pub fn cancel_at_console(on: &mut PoweredOn) -> Result<Option<Message>, String> {
    let Some(c) = &on.console else {
        return Err(
            "no integrated console: a 3215 or 1052 with backend = \"integrated\" in emio.toml"
                .into(),
        );
    };
    let device = c.device;
    let entered = c
        .unit
        .lock()
        .unwrap()
        .cancel()
        .map_err(|e| format!("{device:03X}: {e}"))?;
    c.tell_typed_ahead();
    on.machine.io().signal();
    Ok(entered_message(device, entered, "CANCEL"))
}

/// What the operator is told of a line or CANCEL (`what`) typed at the
/// integrated console: nothing when a read waited for it, FE0502I when it
/// pressed REQUEST, FE0510I when it pressed REQUEST again (D117), with the
/// line a CANCEL dropped.
fn entered_message(device: u16, entered: Entered, what: &str) -> Option<Message> {
    let again = |text: String| {
        Some(Message::info(
            number::REQUEST_AGAIN,
            format!("{device:03X}: REQUEST pressed again, {text}"),
        ))
    };
    match entered {
        Entered::Read => None,
        Entered::Request => Some(Message::info(
            number::REQUEST,
            format!("{device:03X}: REQUEST pressed, {what} goes to the next read"),
        )),
        Entered::Queued { waiting } => again(format!("{what} is queued ({waiting} waiting)")),
        Entered::Replaced {
            line: Some(line),
            waiting,
        } => again(format!(
            "CANCEL replaces the line held for the next read, \"{}\" ({waiting} waiting)",
            ferrite_media::ebcdic::decode(&line)
        )),
        Entered::Replaced {
            line: None,
            waiting,
        } => again(format!(
            "CANCEL replaces the CANCEL held for the next read ({waiting} waiting)"
        )),
    }
}

/// A card reader that takes decks from a TCP socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketReader {
    /// The device number.
    pub device: u16,
    /// The address to bind to.
    pub bind: String,
    /// The port.
    pub port: u16,
    /// Text or binary.
    pub format: DeckFormat,
}

/// The 2703 lines of one port and address (`telnet-line` in `emio.toml`,
/// D69): a connection is a call on the first that answers. Lines of one
/// port on `localhost` and on 127.0.0.1 or ::1 are together, on
/// `localhost`: these are parts of it (D257).
pub struct TelnetLines {
    /// The address to bind to.
    pub bind: String,
    /// The port.
    pub port: u16,
    /// The lines, by device number, with their terminals.
    pub lines: Vec<(u16, Arc<Line>, Station)>,
}

impl TelnetLines {
    /// Serves the lines on `listener`; `tell` gets the text when the port can
    /// take no connection.
    pub fn serve(&self, listener: TcpListener, tell: impl Fn(String) + Send + 'static) {
        let lines = self
            .lines
            .iter()
            .map(|(_, line, terminal)| (Arc::clone(line), terminal.clone()))
            .collect();
        teletype::serve(listener, lines, tell);
    }
}

/// The other end of a 2703 BSC line (`bsc-line` in `emio.toml`).
pub struct BscLine {
    /// The device number.
    pub device: u16,
    /// The line.
    pub line: Arc<Line>,
    /// The address and the port it takes calls on.
    pub listen: Option<(String, u16)>,
    /// A leased line's other end, `host:port`.
    pub connect: Option<String>,
    /// It makes the calls of its Dials (a switched line with the Autocall
    /// feature).
    pub dial: bool,
}

impl BscLine {
    /// Serves the line, taking calls on `listeners`; `tell` gets the text when
    /// a port can take no connection.
    pub fn serve(
        &self,
        listeners: Vec<TcpListener>,
        tell: impl Fn(String) + Clone + Send + 'static,
    ) {
        bsc::serve(
            Arc::clone(&self.line),
            bsc::Endpoints {
                listen: listeners,
                connect: self.connect.clone(),
                dial: self.dial,
            },
            tell,
        );
    }
}

/// A tape's medium as the CPC opened it (D242 Q5): the file, and
/// `readonly` without the write ring.
pub fn tape_medium(file: &Path, readonly: bool) -> ferrite_control::MediumState {
    ferrite_control::MediumState {
        file: file.display().to_string(),
        binary: None,
        eof: None,
        read_only: Some(readonly),
    }
}

/// A deck's medium as the CPC read it (D242 Q5): the file, `binary` for
/// EBCDIC cards, `eof` with the End of File key after it.
pub fn deck_medium(file: &Path, binary: bool, eof: bool) -> ferrite_control::MediumState {
    ferrite_control::MediumState {
        file: file.display().to_string(),
        binary: Some(binary),
        eof: Some(eof),
        read_only: None,
    }
}

/// Places a deck in the hopper of a card reader and, with `eof`, presses
/// End of File; a message for the operator.
pub fn place_deck(
    on: &mut PoweredOn,
    device: u16,
    cards: Vec<Card>,
    eof: bool,
) -> Result<String, String> {
    let Some(Medium::Reader(r)) = on.media.get(&device) else {
        return Err(format!("device {device:03X} is not a card reader"));
    };
    let count = cards.len();
    let mut reader = r.lock().unwrap();
    reader.load(cards);
    reader.end_of_file = eof;
    drop(reader);
    on.machine.io().signal();
    let key = if eof { ", End of File" } else { "" };
    Ok(format!("{count} cards in the hopper of {device:03X}{key}"))
}

/// The operator's message when a TN3270 client connected that is smaller
/// than the IOCP's model of its display, or a dynamic one whose size the
/// display could not take (FE0504W; D167 Q5): the display takes the
/// client's size, or for such a dynamic client the IOCP's model's.
pub fn client_size(device: u16, client: Client, display: Model) -> Message {
    let n = display.number();
    let (rows, columns) = display.alternate();
    let text = match client {
        Client::Dynamic(Some(size)) if usable_size(size) => smaller(
            device,
            &format!("{}x{} (IBM-DYNAMIC)", size.0, size.1),
            display,
        ),
        Client::Dynamic(Some((r, c))) => {
            let why = if r < 24 || c < 80 {
                "fewer than 24x80"
            } else {
                "more than 16384 positions"
            };
            format!(
                "{device:03X}: the client IBM-DYNAMIC is {r}x{c}, {why}: the display takes the \
                 IOCP's model {n}, {rows}x{columns}"
            )
        }
        Client::Dynamic(None) => format!(
            "{device:03X}: the client IBM-DYNAMIC gave no size within {} seconds: the display \
             takes the IOCP's model {n}, {rows}x{columns}",
            QUERY_TIME.as_secs()
        ),
        Client::Model(m) => {
            let model = Model::from_number(m).unwrap_or(Model::M2);
            let (r, c) = model.alternate();
            smaller(
                device,
                &format!("{r}x{c} (a 3278 model {})", model.number()),
                display,
            )
        }
    };
    Message::warning(number::CLIENT_SIZE, text)
}

/// The operator's message when the session of a display's or a telnet
/// console's client was ended because the client does not read (FE0512W,
/// D267).
pub fn unread(device: u16, client: Option<&str>) -> Message {
    let at = client.map_or_else(String::new, |c| format!(" at {c}"));
    Message::warning(
        number::CLIENT_UNREAD,
        format!(
            "{device:03X}: the client{at} does not read, or too slowly, and {} MiB of output wait for it: its \
             session is ended",
            UNREAD >> 20
        ),
    )
}

/// How many codes of a query reply FE0511I names: a client may send any
/// number of them.
const CODES: usize = 16;

/// The operator's message when a TN3270 client's display has no extended
/// attributes, its query reply came late, or it went when it was asked
/// (FE0511I, D256, D280): the client, and what came back. It names the two
/// attributes that an operator sees; a client has the others with them.
pub fn unattributed(device: Option<u16>, client: &Unattributed) -> Message {
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02X}")).collect() };
    let codes = |reply: &Reply| {
        if reply.codes.is_empty() {
            return format!("{} bytes, not understood", reply.length);
        }
        let shown = reply.codes.iter().take(CODES);
        let mut text = shown
            .map(|c| format!("X'{c:02X}'"))
            .collect::<Vec<_>>()
            .join(" ");
        if reply.codes.len() > CODES {
            text += &format!(" and {} more", reply.codes.len() - CODES);
        }
        if reply.rest > 0 {
            text += &format!(", then {} bytes not understood", reply.rest);
        }
        text
    };
    let kind = if client.extended { "TN3270E" } else { "TN3270" };
    let name = format!("the client {} ({kind})", client.terminal_type);
    let without = |what: String| format!("the display has no color or highlighting: {name} {what}");
    let text = match &client.why {
        Why::NotAsked => without("is of a terminal type that is not asked what it can show".into()),
        Why::Silent {
            time,
            received,
            part,
        } => {
            let mut came: Vec<String> = Vec::new();
            for r in received {
                came.push(format!("a record X'{}'", hex(r)));
            }
            if *part > 0 {
                came.push(format!("{part} bytes of a record without its end"));
            }
            let came = if came.is_empty() {
                "nothing".into()
            } else {
                came.join(", ")
            };
            let time = time.as_secs();
            without(format!(
                "did not answer the query within {time} seconds (received: {came})"
            ))
        }
        Why::Unnamed(reply) => without(format!(
            "names neither in its query reply ({})",
            codes(reply)
        )),
        Why::Late {
            after,
            named,
            reply,
        } => {
            let what = if !named {
                "the display still has no color or highlighting: neither is in the late query reply"
            } else if client.terminal_type == "IBM-DYNAMIC" {
                "the display has color and highlighting from now on, and keeps its size: a late \
                 query reply"
            } else {
                "the display has color and highlighting from now on: a late query reply"
            };
            format!(
                "{what} of {name}, {:.1} seconds after the query ({})",
                after.as_secs_f64(),
                codes(reply)
            )
        }
        Why::Closed => format!("{name} closed the connection after the server's query"),
        Why::Ended(error) => {
            format!("the connection of {name} ended after the server's query: {error}")
        }
    };
    let text = match device {
        Some(device) => format!("{device:03X}: {text}"),
        None => text,
    };
    Message::info(number::NO_ATTRIBUTES, text)
}

/// FE0504W's text for a client smaller than the IOCP's model: `client`
/// names its size and kind.
fn smaller(device: u16, client: &str, display: Model) -> String {
    let (rows, columns) = display.alternate();
    format!(
        "{device:03X}: the client is {client}, the IOCP's model {} {rows}x{columns}: the display \
         takes the client's size; a program that writes {rows}x{columns} screens gets operation \
         check",
        display.number()
    )
}

/// The operator's message when writes to a device's medium began to fail
/// (FE0505E: the host's error; until a write works a DASD's commands end
/// with equipment check, a printer or a punch is not ready) or work again
/// (FE0506I).
pub fn medium(device: u16, failure: Option<&Failure>) -> Message {
    match failure {
        Some(Failure { error, effect }) => {
            let effect = match effect {
                Effect::EquipmentCheck => {
                    "the changes stay in storage, its commands end with equipment check until a \
                     write works"
                }
                Effect::InterventionRequired => {
                    "the output stays in storage, the device is not ready (intervention required) \
                     until a write works"
                }
            };
            Message::error(
                number::MEDIUM_FAILED,
                format!("{device:03X}: writing to its medium failed: {error}; {effect}"),
            )
        }
        None => Message::info(
            number::MEDIUM_WORKS,
            format!("{device:03X}: writing to its medium works again"),
        ),
    }
}

/// The operator's message about a deck of a card punch that sends its cards
/// over TCP (D270): taken (FE0406I), waiting (FE0514W), or not sent
/// (FE0505E).
fn punched(device: u16, text: &str, fate: Fate) -> Message {
    let text = format!("{device:03X}: {text}");
    match fate {
        Fate::Taken => Message::info(number::DECK_SENT, text),
        Fate::Waiting => Message::warning(number::DECK_WAITS, text),
        Fate::NotSent => Message::error(number::MEDIUM_FAILED, text),
    }
}

/// The operator's message when packing the tracks of a device's image
/// began to fail (FE0507W): the image file has the tracks,
/// unpacked, so nothing is lost and the device works on; the file stays
/// larger until packing works again.
pub fn packing(device: u16, failure: &str) -> Message {
    Message::warning(
        number::PACKING_FAILED,
        format!(
            "{device:03X}: packing its image's tracks failed: {failure}; they stay in the file \
             unpacked and are tried again"
        ),
    )
}

/// The image of a volume for a run, from its file opened to be written.
/// What a run that was killed wrote through and did not pack any more is
/// noted, to be packed in this one as what it writes itself (D81).
pub fn open_image(file: File, path: &Path) -> Result<CkdImage<File>, String> {
    let mut image = CkdImage::open(file).map_err(|e| format!("{}: {e}", path.display()))?;
    if image.not_closed() {
        image
            .pack_unpacked()
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(image)
}

/// Opens a CKD image, with its shadow files if it has a template
/// (D133), as [`chain_files`] has them. With the file written, none
/// for an image read only (D141).
pub fn open_chain(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
) -> Result<(CkdImage<File>, Option<PathBuf>), String> {
    let (image, written) = open_chain_synced(base, template, readonly)?;
    Ok((image, written.map(|(path, _)| path)))
}

/// The file written of an image and what synchronizes it with the
/// host's disk ([`syncer`]).
pub type Written = (PathBuf, SyncFile);

/// A CKD image opened ([`open_chain_synced`]), with the file written and
/// what synchronizes it.
pub type OpenedChain = (CkdImage<File>, Option<Written>);

/// [`open_chain`], with the file written and what synchronizes it.
pub fn open_chain_synced(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
) -> Result<OpenedChain, String> {
    let opened = open_chain_checked(base, template, readonly, &mut |_| None)?;
    Ok(opened.expect("no check refuses"))
}

/// [`open_chain_synced`], the base that the chain reads checked by
/// `check` ([`chain_files_checked`]): none where it is refused.
pub fn open_chain_checked(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
    check: &mut BaseCheck<'_>,
) -> Result<Option<OpenedChain>, String> {
    let Some((files, written)) = chain_files_checked(base, template, readonly, check)? else {
        return Ok(None);
    };
    let written = match (written, files.written()) {
        (Some(path), Some(file)) => {
            let sync = syncer(file, &path)?;
            Some((path, sync))
        }
        _ => None,
    };
    let image = match files {
        ChainFiles::One(file) => open_image(file, base)?,
        // Read only: nothing is written, nor packed (D141).
        ChainFiles::ReadOnly(file) => {
            CkdImage::open(file).map_err(|e| format!("{}: {e}", base.display()))?
        }
        ChainFiles::Shadows {
            base: b,
            shadows,
            new,
        } => CkdImage::open_with_shadows(b, shadows, new)
            .map_err(|e| format!("{}: {e}", base.display()))?,
    };
    Ok(Some((image, written)))
}

/// The files of a DASD image (D133): one, or a base and shadow files.
pub enum ChainFiles<F = File> {
    /// The image's one file, written.
    One(F),
    /// The image's one file, read only, locked shared (D141).
    ReadOnly(F),
    /// A base and its shadow files from the lowest on, read; the highest
    /// is written unless `new` is given, a new shadow file above them
    /// that is written instead.
    Shadows {
        /// The base.
        base: F,
        /// The shadow files.
        shadows: Vec<F>,
        /// The new shadow file.
        new: Option<F>,
    },
}

impl<F> ChainFiles<F> {
    /// The file written: the one file, the new shadow file, or else the
    /// highest shadow file; none for an image read only.
    pub fn written(&self) -> Option<&F> {
        match self {
            Self::One(file) => Some(file),
            Self::ReadOnly(_) => None,
            Self::Shadows { new: Some(new), .. } => Some(new),
            Self::Shadows { shadows, .. } => shadows.last(),
        }
    }

    /// The same files, each as `f` makes it.
    fn map<G>(self, f: impl Fn(F) -> G) -> ChainFiles<G> {
        match self {
            Self::One(file) => ChainFiles::One(f(file)),
            Self::ReadOnly(file) => ChainFiles::ReadOnly(f(file)),
            Self::Shadows { base, shadows, new } => ChainFiles::Shadows {
                base: f(base),
                shadows: shadows.into_iter().map(&f).collect(),
                new: new.map(&f),
            },
        }
    }
}

/// What synchronizes `file`, an image's file written at `path`, with the
/// host's disk (D81): `File::sync_data` on a second handle of the same
/// open file, which shares its access and its lock. A handle opened anew
/// would not do on Windows: one opened to read cannot synchronize
/// (FlushFileBuffers needs write access), and one opened to write would
/// meet the image's lock, which Windows enforces.
pub fn syncer(file: &File, path: &Path) -> Result<SyncFile, String> {
    let handle = file
        .try_clone()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Arc::new(move || handle.sync_data()))
}
/// The files of an image with a template of shadow files, if it has one
/// (D133), as [`chain_files`] opens them, none opened: the base
/// and the shadows from 1 on up to the first that is missing (model
/// choice) are read; the highest is written, unless it is read-only (its
/// file's permissions, or the base with `readonly`): then a new shadow
/// file above it is. With `readonly` and no template the base is read and
/// nothing is written (D141). The import asks this too, so that it finds
/// the drives whose files `ferrite run` could not open together (N57).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainPlan {
    /// The files read, the base first; none when the base is written.
    pub read: Vec<PathBuf>,
    /// The file written; none for an image read only (D141).
    pub written: Option<PathBuf>,
    /// Whether the file written is a new shadow file, to be created.
    pub created: bool,
}

/// The [`ChainPlan`] of `base` with the shadow files of `template`.
pub fn chain_plan(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
) -> Result<ChainPlan, String> {
    let read_only = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.permissions().readonly())
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let alone = ChainPlan {
        read: Vec::new(),
        written: Some(base.to_path_buf()),
        created: false,
    };
    let Some(template) = template else {
        // `readonly` without shadow files: the drive's Write Inhibit
        // switch in the read-only position, the base only read (D141).
        if readonly {
            return Ok(ChainPlan {
                read: vec![base.to_path_buf()],
                written: None,
                created: false,
            });
        }
        return Ok(alone);
    };
    let shadows: Vec<PathBuf> = (1..=8)
        .map(|n| shadow_name(template, n))
        .take_while(|p| p.exists())
        .collect();
    let top = shadows.last().map_or(base, PathBuf::as_path);
    // The top file is written unless it is read-only, or it is the base
    // with `readonly`.
    let base_kept = shadows.is_empty() && readonly;
    let writable = !(read_only(top)? || base_kept);
    if shadows.is_empty() && writable {
        return Ok(alone);
    }
    let lower = if writable {
        &shadows[..shadows.len() - 1]
    } else {
        &shadows[..]
    };
    let read = std::iter::once(base.to_path_buf())
        .chain(lower.iter().cloned())
        .collect();
    if writable {
        let written = shadows.last().expect("a shadow file").clone();
        return Ok(ChainPlan {
            read,
            written: Some(written),
            created: false,
        });
    }
    let n = shadows.len() + 1;
    if n > 8 {
        return Err(format!(
            "{}: eight shadow files are read-only, and there may be no ninth",
            base.display()
        ));
    }
    Ok(ChainPlan {
        read,
        written: Some(shadow_name(template, n as u8)),
        created: true,
    })
}

/// A disk that writes a shadow file, for FE0110I (D133).
struct Shadowed {
    device: u16,
    written: PathBuf,
    base: PathBuf,
    /// Whether a new shadow file was made as the highest is read-only.
    above: bool,
}

impl Shadowed {
    /// Device `device`, whose `plan` writes another file than the base.
    fn new(device: u16, plan: &ChainPlan) -> Self {
        Self {
            device,
            written: plan.written.clone().unwrap_or_default(),
            base: plan.read.first().cloned().unwrap_or_default(),
            above: plan.created && plan.read.len() > 1,
        }
    }
}

/// FE0110I for the `disks` with shadow files: one line for all of them, as
/// a system has a dozen and more; a line of its own, with the files, for a
/// disk that is the only one, or that got a further shadow file as its
/// highest is read-only, which may not be meant.
fn shadow_notes(disks: &[Shadowed]) -> Vec<Message> {
    let (own, together): (Vec<_>, Vec<_>) = disks.iter().partition(|d| d.above);
    let (own, together) = match together.len() {
        0 | 1 => (disks.iter().collect(), Vec::new()),
        _ => (own, together),
    };
    let mut notes: Vec<Message> = own
        .iter()
        .map(|d| {
            let text = format!(
                "device {:03X}: {} is written, {} and its shadow files read",
                d.device,
                d.written.display(),
                d.base.display()
            );
            Message::info(number::SHADOW, text)
        })
        .collect();
    if !together.is_empty() {
        let devices: Vec<String> = together
            .iter()
            .map(|d| format!("{:03X}", d.device))
            .collect();
        let text = format!(
            "{} disks write their shadow files, their images are only read: {}",
            devices.len(),
            devices.join(" ")
        );
        notes.push(Message::info(number::SHADOW, text));
    }
    notes
}

/// The home address flags of a disk image (D199 Q1, A1, N1, N2): read at
/// the power-on reset from the sidecar of the highest layer of the chain
/// that has one, else the base's, and written beside the file the writes
/// go to; with the sidecar read, for messages. A sidecar at the name of
/// the next shadow file to be made belongs to a shadow file the operator
/// removed: refused, as is a sidecar Ferrite cannot read.
pub fn disk_medium(
    template: Option<&Path>,
    plan: &ChainPlan,
    fsync: bool,
    kind: medium::Kind,
) -> Result<(medium::Medium, Option<PathBuf>), String> {
    if let Some(template) = template
        && let Some(next) = (1..=8)
            .map(|n| shadow_name(template, n))
            .find(|p| !p.exists())
    {
        let stale = medium::sidecar_of(&next);
        if stale.exists() {
            return Err(format!(
                "{}: the sidecar of shadow file {}, which is not there; remove it, or \
                 restore the shadow file",
                stale.display(),
                next.display()
            ));
        }
    }
    // The layers of the chain from the base up, the file written last
    // unless it is a new shadow file.
    let mut layers: Vec<&PathBuf> = plan.read.iter().collect();
    if let Some(written) = &plan.written
        && !plan.created
    {
        layers.push(written);
    }
    let with = |p: &PathBuf| medium::sidecar_of(p).exists();
    let read = layers
        .iter()
        .rev()
        .find(|p| with(p))
        .map(|p| medium::sidecar_of(p));
    let flags = match &read {
        Some(path) => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            medium::Flags::parse(&text, kind).map_err(|e| format!("{}: {e}", path.display()))?
        }
        None => medium::Flags::default(),
    };
    let store = plan.written.as_ref().map(|written| {
        let below = layers.iter().take_while(|p| **p != written);
        medium::Store {
            path: medium::sidecar_of(written),
            lower: below.clone().any(|p| with(p)),
            fsync,
        }
    });
    Ok((medium::Medium::new(flags, store), read))
}

/// The CE and SA tracks beyond a disk image (D219, N125): read at the
/// power-on reset from the tracks file of each layer of the chain that
/// has one, a higher layer's track replacing a lower one's, and written
/// beside the file the writes go to. A tracks file at the name of the
/// next shadow file to be made belongs to a shadow file the operator
/// removed: refused, as is a tracks file Ferrite cannot read.
pub fn disk_chart(
    template: Option<&Path>,
    plan: &ChainPlan,
    fsync: bool,
) -> Result<chart::Chart, String> {
    if let Some(template) = template
        && let Some(next) = (1..=8)
            .map(|n| shadow_name(template, n))
            .find(|p| !p.exists())
    {
        let stale = chart::tracks_of(&next);
        if stale.exists() {
            return Err(format!(
                "{}: the tracks file of shadow file {}, which is not there; remove it, or \
                 restore the shadow file",
                stale.display(),
                next.display()
            ));
        }
    }
    let read = |layer: &Path| -> Result<Option<(PathBuf, chart::Images)>, String> {
        let path = chart::tracks_of(layer);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let images =
                    chart::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(Some((path, images)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    };
    let mut lower = Vec::new();
    for layer in &plan.read {
        lower.extend(read(layer)?);
    }
    let own = match &plan.written {
        Some(written) if !plan.created => read(written)?,
        _ => None,
    };
    let store = plan.written.as_ref().map(|written| chart::Store {
        path: chart::tracks_of(written),
        fsync,
    });
    Ok(chart::Chart::new(lower, own, store))
}

/// The files the disks of a CPC open (D133, N57), by their path: for
/// each, the devices that open it. `ferrite run` opens a file that a
/// drive writes for that drive alone, locked exclusively, and files read
/// for every drive that reads them; several 3370s write one plain image
/// in parts of their own. The power-on reset and the import ask the same
/// question of it, so that the import leaves out what the run refuses.
/// A 3370 read only (D141) may share a plain image with 3370s that write
/// other parts of it.
#[derive(Debug, Default)]
pub struct DiskFiles {
    files: BTreeMap<PathBuf, Vec<DiskUse>>,
}

/// A device that opens a file: its number; whether it writes the file;
/// a 3370's blocks of a plain image, from and to.
type DiskUse = (u16, bool, Option<(u64, u64)>);

impl DiskFiles {
    /// The key of a file: its canonical path; for a file not there yet (a
    /// new shadow file) its directory's, with its name, so that two names
    /// of one directory (`..`, a symbolic link) give one key.
    pub fn key(p: &Path) -> PathBuf {
        if let Ok(c) = std::fs::canonicalize(p) {
            return c;
        }
        match (p.parent().map(std::fs::canonicalize), p.file_name()) {
            (Some(Ok(dir)), Some(name)) => dir.join(name),
            _ => p.to_path_buf(),
        }
    }

    /// The files of `plan`, each with whether it is written.
    fn of(plan: &ChainPlan) -> impl Iterator<Item = (&PathBuf, bool)> {
        plan.read
            .iter()
            .map(|p| (p, false))
            .chain(plan.written.iter().map(|p| (p, true)))
    }

    /// The file of `plan` that is a 3370's plain image, if it has `part`
    /// of it: the file written, or the one file read only (D141).
    fn image_of(plan: &ChainPlan) -> Option<&PathBuf> {
        match (&plan.written, plan.read.as_slice()) {
            (Some(w), _) => Some(w),
            (None, [only]) => Some(only),
            _ => None,
        }
    }

    /// Why a device whose files are `plan`'s, with `part` of a plain
    /// image if it is a 3370 on one, cannot open them beside the devices
    /// noted so far; none if it can.
    pub fn collision(&self, plan: &ChainPlan, part: Option<(u64, u64)>) -> Option<String> {
        let image = Self::image_of(plan);
        for (p, writes) in Self::of(plan) {
            let part = if Some(p) == image { part } else { None };
            for &(other, written, theirs) in self.files.get(&Self::key(p)).into_iter().flatten() {
                match (writes, written, part, theirs) {
                    // Parts of one plain image: they meet only where one
                    // of them writes the blocks of the other (N57, D141).
                    (_, _, Some((from, to)), Some((f, t))) => {
                        if (writes || written) && from < t && f < to {
                            return Some(format!(
                                "blocks {} to {} of {} are device {other:03X}'s too: the FBA devices \
                                 of one image have blocks of their own",
                                from.max(f),
                                to.min(t) - 1,
                                p.display()
                            ));
                        }
                    }
                    (false, false, ..) => {}
                    _ => {
                        return Some(format!(
                            "{} is opened by device {other:03X} too, and {} writes it: a file \
                             that a drive writes is that drive's alone",
                            p.display(),
                            match (writes, written) {
                                (true, true) => "each of them".to_string(),
                                (true, false) => "this one".to_string(),
                                _ => format!("device {other:03X}"),
                            }
                        ));
                    }
                }
            }
        }
        None
    }

    /// Notes that `device` opens the files of `plan`, with `part` of a
    /// plain image.
    pub fn note(&mut self, device: u16, plan: &ChainPlan, part: Option<(u64, u64)>) {
        let image = Self::image_of(plan);
        for (p, writes) in Self::of(plan) {
            let part = if Some(p) == image { part } else { None };
            self.files
                .entry(Self::key(p))
                .or_default()
                .push((device, writes, part));
        }
    }

    /// The devices noted that write a file, by device number, with the
    /// file.
    pub fn written(&self) -> BTreeMap<u16, PathBuf> {
        let mut out = BTreeMap::new();
        for (path, uses) in &self.files {
            for &(device, writes, _) in uses {
                if writes {
                    out.insert(device, path.clone());
                }
            }
        }
        out
    }
}

/// The files of an image with a template of shadow files, if it has one
/// (D133), opened as [`chain_plan`] says: those read locked shared, the
/// one written exclusively, a new shadow file created. With the file
/// written, none for an image read only (D141).
pub fn chain_files(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
) -> Result<(ChainFiles, Option<PathBuf>), String> {
    let opened = chain_files_checked(base, template, readonly, &mut |_| None)?;
    Ok(opened.expect("no check refuses"))
}

/// The check of a base that a chain reads (D246 Q6): given the base's
/// file, opened and locked shared, why it is refused, if it is.
pub type BaseCheck<'a> = dyn FnMut(&File) -> Option<String> + 'a;

/// [`chain_files`], the base that the chain reads checked by `check` as
/// soon as it is opened and locked shared, before any other file of the
/// chain is opened or a new shadow file made (D246 Q6):
/// none where `check` refuses it, which then keeps the reason. A base
/// that the chain writes, the image's one file, is not checked.
pub fn chain_files_checked(
    base: &Path,
    template: Option<&Path>,
    readonly: bool,
    check: &mut BaseCheck<'_>,
) -> Result<Option<(ChainFiles, Option<PathBuf>)>, String> {
    let plan = chain_plan(base, template, readonly)?;
    let Some(written) = plan.written else {
        // Read only, locked shared (D141).
        let file = ferrite_media::lock::open(&plan.read[0], false, false)?;
        if check(&file).is_some() {
            return Ok(None);
        }
        return Ok(Some((ChainFiles::ReadOnly(file), None)));
    };
    if plan.read.is_empty() {
        // Locked exclusively on the file the image does its I/O on.
        let file = ferrite_media::lock::open(&written, true, false)?;
        return Ok(Some((ChainFiles::One(file), Some(written))));
    }
    let base_file = ferrite_media::lock::open(&plan.read[0], false, false)?;
    if check(&base_file).is_some() {
        return Ok(None);
    }
    let mut files = Vec::new();
    for p in &plan.read[1..] {
        files.push(ferrite_media::lock::open(p, false, false)?);
    }
    let p = written;
    let new = if plan.created {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&p)
            .map_err(|e| format!("{}: {e}", p.display()))?;
        let exclusive = ferrite_media::lock::Lock::Exclusive;
        ferrite_media::lock::lock(&file, exclusive)
            .map_err(|e| ferrite_media::lock::message(&p, exclusive, &e))?;
        Some(file)
    } else {
        files.push(ferrite_media::lock::open(&p, true, false)?);
        None
    };
    Ok(Some((
        ChainFiles::Shadows {
            base: base_file,
            shadows: files,
            new,
        },
        Some(p),
    )))
}

/// When an image's file is synchronized with the host's disk, as `fsync`
/// of its device in `emio.toml` says (D82).
pub fn fsync_of(setting: ferrite_se::config::Fsync) -> Fsync {
    match setting {
        ferrite_se::config::Fsync::Never => Fsync::Never,
        ferrite_se::config::Fsync::Always => Fsync::Always,
        ferrite_se::config::Fsync::Seconds(n) => {
            Fsync::Within(std::time::Duration::from_secs(n.into()))
        }
    }
}

/// What an image tells the operator through `reports` when it could not
/// be synchronized before its first write (FE0508E, [`unsynced`]).
fn tell_unsynced(device: u16, reports: &Sender<Input>) -> ferrite_media::ckd::TellUnsynced {
    let to = reports.clone();
    Arc::new(move |e| {
        let failure = e.to_owned();
        let _ = to.send(Input::Unsynced { device, failure });
    })
}

/// Has the image of a CKD drive synchronized by `sync` as `fsync` says, a
/// compressed one before its first write and any when it is closed in
/// each case (D81, D82), and the operator told where that first one fails.
pub fn synchronize_ckd<F: std::io::Read + std::io::Write + std::io::Seek>(
    image: &mut CkdImage<F>,
    fsync: Fsync,
    sync: SyncFile,
    device: u16,
    reports: &Sender<Input>,
) {
    image.set_fsync(fsync, sync);
    image.tell_unsynced(tell_unsynced(device, reports));
}

/// As [`synchronize_ckd`] for an FBA drive, which has no `fsync`: its image
/// is as with `"never"`.
pub fn synchronize_fba<F: std::io::Read + std::io::Write + std::io::Seek>(
    image: &mut FbaImage<F>,
    sync: SyncFile,
    device: u16,
    reports: &Sender<Input>,
) {
    image.set_sync(sync);
    image.tell_unsynced(tell_unsynced(device, reports));
}

/// The operator's message when the file of a device's image could not
/// be synchronized with the host's disk at its interval, or a compressed
/// one before its first write (FE0508E; `fsync` of the device in
/// `emio.toml`): the image file has what was written, the host's disk may
/// not, and the host's system may have
/// dropped it. An interval tries it again; without one nothing does, and
/// the run does not close the image.
pub fn unsynced(device: u16, failure: &str) -> Message {
    Message::error(
        number::UNSYNCED,
        format!(
            "{device:03X}: its image could not be synchronized with the host's disk: {failure}; \
             what was written since the last time may not be on the disk"
        ),
    )
}

/// The operator's message for the first instruction a CPU executed of a
/// facility that is not installed (FE0213I): an operation exception, and
/// what would make it an instruction. With more than
/// one CPU (`cpus`), naming it.
pub fn not_installed(cpu: u16, cpus: u16, note: &NotInstalled) -> Message {
    let f = note.facility;
    let text: Vec<String> = note
        .text
        .chunks(2)
        .map(|h| h.iter().map(|b| format!("{b:02X}")).collect())
        .collect();
    let on = if cpus > 1 {
        format!("CPU {cpu:X}: ")
    } else {
        String::new()
    };
    let why = match f.state {
        FacilityState::Optional => {
            "the optional facility, not installed: `facilities` in cpc.toml installs it"
        }
        FacilityState::Absent => "a facility Ferrite does not model yet",
        FacilityState::Standard => "a facility cpc.toml removes",
    };
    Message::info(
        number::NOT_INSTALLED,
        format!(
            "{on}{} at {:06X}, an operation exception: an instruction of {} ({}), {why}",
            text.join(" "),
            note.address,
            f.id,
            f.name,
        ),
    )
}

/// The page that describes the facilities.
const FACILITIES_PAGE: &str = "docs/reference/facilities.md";

/// `ferrite facilities [<cpc-directory>]`: a line for each facility of the
/// catalogue, its id, its state, with a CPC directory whether its
/// `cpc.toml` installs it, and its name; below it what installing it
/// asks for: the facilities it requires, includes and cannot be installed
/// with.
pub fn facilities_report(dir: Option<&CpcDirectory>) -> Result<String, String> {
    let installed = match dir {
        Some(d) => Some(
            ferrite_arch_s370::facilities_of_model(&d.cpc.model, &d.cpc.facilities)
                .map_err(|e| format!("cpc.toml: facilities: {e}"))?,
        ),
        None => None,
    };
    let all = ferrite_arch_s370::S370_FACILITIES;
    let width = all.iter().map(|f| f.id.len()).max().unwrap_or(0);
    let mut out = String::new();
    for f in all {
        let state = match f.state {
            FacilityState::Standard => "standard",
            FacilityState::Optional => "optional",
            FacilityState::Absent => "absent",
        };
        let here = match &installed {
            None => "",
            Some(i) if i.set.contains(f.index) => "installed      ",
            Some(_) => "not installed  ",
        };
        out.push_str(&format!("{:<width$}  {state:<8}  {here}{}\n", f.id, f.name));
        let with = installed
            .iter()
            .flat_map(|i| &i.with)
            .filter(|(needed, _)| *needed == f.id)
            .map(|(_, by)| *by)
            .collect::<Vec<_>>();
        for (what, ids) in [
            ("installed with:", &with[..]),
            ("requires:", f.requires),
            ("includes:", f.members),
            ("not with:", f.excludes),
        ] {
            out.push_str(&listed(what, ids));
        }
    }
    out.push_str(&format!("\nWhat each facility is: {FACILITIES_PAGE}\n"));
    Ok(out)
}

/// The `ids` after `what`, indented, on lines of at most 78 characters;
/// nothing for none.
fn listed(what: &str, ids: &[&str]) -> String {
    let Some((last, before)) = ids.split_last() else {
        return String::new();
    };
    let mut out = String::new();
    let mut line = format!("    {what}");
    let indent = line.len();
    let words = before.iter().map(|id| format!("{id},"));
    for word in words.chain([last.to_string()]) {
        if line.len() > indent && line.len() + 1 + word.len() > 78 {
            out.push_str(&line);
            out.push('\n');
            line = " ".repeat(indent);
        }
        line.push(' ');
        line.push_str(&word);
    }
    out + &line + "\n"
}

/// A device whose medium the operator changes.
#[derive(Clone)]
pub enum Medium {
    /// A card reader: decks are placed in its hopper.
    Reader(Arc<Mutex<CardReader>>),
    /// A tape drive, a 3420 or a 3480: tapes are mounted and unloaded.
    Tape(Arc<Mutex<dyn ferrite_devices::tape::Drive<File>>>),
}

/// A device shared with the operator's side.
struct Handle<D>(Arc<Mutex<D>>);

impl<D: Device> Device for Handle<D> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.lock().unwrap().execute(command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.0.lock().unwrap().deferred()
    }

    fn chain_end(&mut self) {
        self.0.lock().unwrap().chain_end();
    }

    fn started(&mut self, now: Option<u64>) {
        self.0.lock().unwrap().started(now);
    }

    fn status_due(&mut self, now: u64) -> Option<u64> {
        self.0.lock().unwrap().status_due(now)
    }

    fn status(&mut self) -> Option<u8> {
        self.0.lock().unwrap().status()
    }

    fn elapsed(&mut self) -> u64 {
        self.0.lock().unwrap().elapsed()
    }

    fn reset(&mut self) {
        self.0.lock().unwrap().reset();
    }

    fn flush(&mut self, before: Option<std::time::Instant>) -> ferrite_ccw::Flushed {
        self.0.lock().unwrap().flush(before)
    }

    fn busy_elsewhere(&mut self) -> u8 {
        self.0.lock().unwrap().busy_elsewhere()
    }

    /// The drive's interfaces (D216): through the handle, each call under
    /// the drive's lock, which the operator's mount and unload also take.
    fn paths(&mut self) -> Option<&mut dyn Paths> {
        let takes = self.0.lock().unwrap().paths().is_some();
        if takes { Some(self) } else { None }
    }
}

/// The calls of [`Paths`] made on the drive behind the handle; only for a
/// drive whose [`Device::paths`] has some.
impl<D: Device> Paths for Handle<D> {
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        let mut d = self.0.lock().unwrap();
        let p = d.paths().expect("a drive of several interfaces");
        p.execute_from(interface, command, data)
    }

    fn chain_end_from(&mut self, interface: Interface) {
        if let Some(p) = self.0.lock().unwrap().paths() {
            p.chain_end_from(interface);
        }
    }

    fn commit_from(&mut self, interface: Interface) -> Option<u8> {
        self.0.lock().unwrap().paths()?.commit_from(interface)
    }

    fn commit_later_from(&mut self, interface: Interface) -> bool {
        self.0
            .lock()
            .unwrap()
            .paths()
            .is_some_and(|p| p.commit_later_from(interface))
    }

    fn busy_from(&mut self, interface: Interface) -> u8 {
        self.0
            .lock()
            .unwrap()
            .paths()
            .map_or(0, |p| p.busy_from(interface))
    }

    fn reset_from(&mut self, interface: Interface) -> bool {
        self.0
            .lock()
            .unwrap()
            .paths()
            .is_some_and(|p| p.reset_from(interface))
    }

    fn owed_from(&mut self, interface: Interface) -> u8 {
        self.0
            .lock()
            .unwrap()
            .paths()
            .map_or(0, |p| p.owed_from(interface))
    }

    fn on_due(&mut self, due: Due) {
        if let Some(p) = self.0.lock().unwrap().paths() {
            p.on_due(due);
        }
    }
}

/// The HET options of a tape image.
#[derive(Clone, Copy, Debug, Default)]
pub struct HetOptions {
    /// `aws` or `het`; by default by the extension `.het`.
    pub het: Option<bool>,
    /// Compress when writing (default on).
    pub compress: Option<bool>,
    /// 1 zlib, 2 bzip2 (default 1).
    pub method: Option<u8>,
    /// The compression level (default 4).
    pub level: Option<u32>,
    /// The chunk size (default 65535).
    pub chunk_size: Option<u16>,
}

/// Opens (or creates) a tape image, AWS or HET.
pub fn tape_image(path: &Path, o: HetOptions, readonly: bool) -> Result<TapeImage<File>, String> {
    let het = o.het.unwrap_or_else(|| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("het"))
    });
    let options = if het {
        let method = match o.method.unwrap_or(1) {
            1 => Method::Zlib,
            2 => Method::Bzip2,
            m => return Err(format!("{}: method {m} is not 1 or 2", path.display())),
        };
        Options {
            compression: o
                .compress
                .unwrap_or(true)
                .then_some((method, o.level.unwrap_or(4))),
            chunk_size: o.chunk_size.unwrap_or(0xFFFF),
        }
    } else {
        Options::AWS
    };
    // A tape mounted read-only is only read: a shared lock, so that more
    // than one run can mount it; a writable one is locked exclusively.
    let file = ferrite_media::lock::open(path, !readonly, true)?;
    Ok(TapeImage::with_options(file, options).named(path.display().to_string()))
}

/// Tells the operator that a program unloaded the tape of the drive
/// `device` (FE0405I).
fn unloads(device: u16, to: Sender<Input>) -> Unloads {
    Unloads::new(move |file| {
        let _ = to.send(Input::Unloaded {
            device,
            file: file.to_owned(),
        });
    })
}

/// The file of a printer or a punch. What cannot be written, as on a full
/// file system, is kept and tried again with the write-backs
/// ([`Device::flush`]); the device is not ready meanwhile, so no more than
/// the output of one command is kept.
struct OutputFile<W> {
    file: W,
    path: PathBuf,
    /// The output not in the file yet.
    unwritten: Vec<u8>,
    /// Since when writes fail, and the host's error.
    failing: Option<(std::time::Instant, String)>,
}

impl<W: Write> OutputFile<W> {
    fn new(file: W, path: PathBuf) -> Self {
        Self {
            file,
            path,
            unwritten: Vec::new(),
            failing: None,
        }
    }

    /// Appends `output`. Whether the file has it all.
    fn append(&mut self, output: &[u8]) -> bool {
        self.unwritten.extend_from_slice(output);
        self.write()
    }

    /// Writes what the file does not have yet. Whether it has it all then.
    /// A write may take a part before the next one fails: that part is not
    /// written again.
    fn write(&mut self) -> bool {
        let mut written = 0;
        let mut error = None;
        while written < self.unwritten.len() && error.is_none() {
            match self.file.write(&self.unwritten[written..]) {
                Ok(0) => error = Some(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => written += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => error = Some(e),
            }
        }
        self.unwritten.drain(..written);
        self.failing = error.map(|e: std::io::Error| {
            let since = self.failing.take().map(|(since, _)| since);
            (
                since.unwrap_or_else(std::time::Instant::now),
                format!("{}: {e}", self.path.display()),
            )
        });
        self.failing.is_none()
    }

    /// The device's flush: tries again what could not be written; `ready`
    /// makes the device ready when that works.
    fn flush(&mut self, ready: impl FnOnce()) -> Flushed {
        let became = self.failing.is_some() && self.write();
        if became {
            ready();
        }
        Flushed {
            oldest: self.failing.as_ref().map(|&(since, _)| since),
            failure: self.failing.as_ref().map(|(_, error)| Failure {
                error: error.clone(),
                effect: Effect::InterventionRequired,
            }),
            ready: became,
            again: false,
        }
    }
}

/// A printer whose output is appended to a file as it prints. While the
/// file cannot be written the printer is not ready, as one without paper:
/// the command whose output is kept ended as it does, the next one gets
/// intervention required, and device end tells the program when the file
/// has the output.
struct PrintFile<P, W> {
    printer: P,
    file: OutputFile<W>,
}

impl<P: Output, W: Write + Send> Device for PrintFile<P, W> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let status = self.printer.execute(command, data);
        let text = self.printer.take_text();
        if !text.is_empty() && !self.file.append(text.as_bytes()) {
            self.printer.set_ready(false);
        }
        status
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.printer.deferred()
    }

    fn chain_end(&mut self) {
        self.printer.chain_end();
    }

    fn status(&mut self) -> Option<u8> {
        self.printer.status()
    }

    fn reset(&mut self) {
        self.printer.reset();
    }

    fn flush(&mut self, _before: Option<std::time::Instant>) -> Flushed {
        self.file.flush(|| self.printer.set_ready(true))
    }
}

/// A printer, with its print file if the backend gives one.
fn printer<P: Output + 'static>(
    p: P,
    backend: Option<&Backend>,
    dir: &CpcDirectory,
) -> Result<Box<dyn Device>, String> {
    match backend {
        Some(Backend::PrintFile { path }) => {
            let path = dir.resolve(path);
            let file = ferrite_media::lock::append(&path)?;
            Ok(Box::new(PrintFile {
                printer: p,
                file: OutputFile::new(file, path),
            }))
        }
        _ => Ok(Box::new(p)),
    }
}

/// A card punch whose cards are appended to a file as they are punched,
/// or dropped without one. While the file cannot be written the punch is
/// not ready, as [`PrintFile`]'s printer.
struct PunchFile<W> {
    punch: CardPunch,
    file: Option<(OutputFile<W>, DeckFormat)>,
}

impl<W: Write + Send> Device for PunchFile<W> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let status = self.punch.execute(command, data);
        let cards = self.punch.take_cards();
        if let Some((file, format)) = &mut self.file {
            let mut out = Vec::new();
            for (card, _) in cards {
                socket_punch::card_bytes(&card, *format, &mut out);
            }
            if !out.is_empty() && !file.append(&out) {
                self.punch.set_ready(false);
            }
        }
        status
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.punch.deferred()
    }

    fn status(&mut self) -> Option<u8> {
        self.punch.status()
    }

    fn reset(&mut self) {
        self.punch.reset();
    }

    fn flush(&mut self, _before: Option<std::time::Instant>) -> Flushed {
        match &mut self.file {
            Some((file, _)) => file.flush(|| self.punch.set_ready(true)),
            None => Flushed::default(),
        }
    }
}

/// The cards of a deck file.
pub fn deck(path: &Path, format: DeckFormat) -> Result<Vec<Card>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(cards(&bytes, format))
}

/// The cards of a deck: 80 bytes each in binary, a line each in text
/// (translated to EBCDIC); short cards are filled with blanks, long ones
/// cut at 80 columns.
pub fn cards(bytes: &[u8], format: DeckFormat) -> Vec<Card> {
    let mut deck = socket_reader::Cutter::new(format);
    deck.feed(bytes, usize::MAX);
    deck.end()
}

/// A card of these bytes: filled with blanks, or cut at 80 columns.
fn card(bytes: &[u8]) -> Card {
    let mut c = [0x40u8; 80];
    let n = bytes.len().min(80);
    c[..n].copy_from_slice(&bytes[..n]);
    c
}

/// The connect screen of the TN3270 sessions: the file `[tn3270]
/// connect_screen` names in the CPC directory, none for `none`, else
/// `connect-screen.txt` of the directory if it has one, else Ferrite's
/// own. Its variables: the CPC (`CPC`, `MODEL`, `CPUSERIAL`, `CPUMODEL`
/// from the CPU identification), the display (`CUU`, `cuu`, `CCUU`,
/// `ccuu`, `LU`, `GROUP`), Ferrite (`VERSION`) and the host (`HOSTOS`,
/// `HOSTARCH`).
pub fn connect_screen(dir: &CpcDirectory) -> Result<Option<ConnectScreen>, String> {
    let source = match dir.cpc.tn3270.connect_screen.as_deref() {
        Some(n) if n.eq_ignore_ascii_case("none") => return Ok(None),
        Some(file) => {
            let path = dir.resolve(file);
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?
        }
        None => std::fs::read_to_string(dir.resolve("connect-screen.txt"))
            .unwrap_or_else(|_| ferrite_host::connect::BUILT_IN.to_string()),
    };
    let id = format!("{:016X}", cpu_id(dir.cpc.cpu_id.as_deref())?);
    let (cpc, model) = (dir.cpc.name.clone(), dir.cpc.model.clone());
    Ok(Some(Box::new(move |c: &Connecting| {
        let variable = |name: &str| -> Option<String> {
            Some(match name {
                "CPC" => cpc.clone(),
                "MODEL" => model.clone(),
                "CPUSERIAL" => id[2..8].to_string(),
                "CPUMODEL" => id[8..12].to_string(),
                "CUU" => format!("{:03X}", c.device),
                "cuu" => format!("{:03x}", c.device),
                "CCUU" => format!("{:04X}", c.device),
                "ccuu" => format!("{:04x}", c.device),
                "LU" => c.name.clone(),
                "GROUP" => c.group.clone().unwrap_or_default(),
                "VERSION" => env!("CARGO_PKG_VERSION").to_string(),
                "HOSTOS" => std::env::consts::OS.to_string(),
                "HOSTARCH" => std::env::consts::ARCH.to_string(),
                _ => return None,
            })
        };
        ferrite_host::connect::render(&source, &variable)
    })))
}

/// The CPU identification from `cpc.toml`, or Ferrite's default.
fn cpu_id(text: Option<&str>) -> Result<u64, String> {
    match text {
        None => Ok(ferrite_arch_s370::DEFAULT_CPU_ID),
        Some(t) => u64::from_str_radix(t, 16)
            .ok()
            .filter(|_| t.len() == 16)
            .ok_or_else(|| format!("cpc.toml: cpu_id {t:?} is not 16 hexadecimal digits")),
    }
}

#[cfg(test)]
mod cpu_id_tests {
    use super::cpu_id;

    /// The SE's default CPU identification, whose digits 3 to 8 are the
    /// CPC's serial in the SE API (D249 Q1), is the CPU's: serial
    /// 000001, model 0370.
    #[test]
    fn the_se_s_default_is_the_cpu_s() {
        assert_eq!(
            cpu_id(Some(ferrite_se::config::DEFAULT_CPU_ID)),
            Ok(ferrite_arch_s370::DEFAULT_CPU_ID)
        );
        assert_eq!(cpu_id(None), Ok(0x0000_0001_0370_0000));
    }
}

/// The geometry of a disk and whether its storage control has a
/// channel-switch feature, by the hardware of its control unit `cu` in
/// `cpc.toml` (D64): the 2314's model 1, whose access times
/// differ from the A series' ([3599] pp. 1, 13), and the features that
/// bring Device Reserve and Device Release ([3599] pp. 52, 66; [1592] p.
/// 51; [3880] pp. 1-5, 4-65, 4-68). The 3830's model 2 gives its 3330
/// the Read Sector of the 3830 model 2 ([`on_3830_model_2`], D233), and
/// [`models_of_the_3830`] checks the model 1's drives. The 3880's models
/// 1 to 4 change no geometry; [`storage_directors`] checks them against
/// the director's devices and features (D209). The speed matching buffer of a 3375's or a
/// 3380's 3880 changes Sense ID and Read Device Characteristics
/// ([`with_speed_matching_buffer`], D210). Other models of a storage
/// control, and features of other names, are refused.
pub fn dasd_hardware(
    g: Geometry,
    cu: u16,
    hardware: Option<&ControlUnitHardware>,
) -> Result<(Geometry, bool), String> {
    let Some(h) = hardware else {
        return Ok((g, false));
    };
    let g = match (g.control, h.model.as_deref()) {
        (_, None) => g,
        (StorageControl::S2314, Some("1")) => IBM_2314_MODEL_1,
        (StorageControl::S2314, Some(m)) => {
            return Err(format!(
                "cpc.toml: control unit {cu:03X}: {m} is not a model of the 2314 \
                 (1, or none for the A series)"
            ));
        }
        (StorageControl::S3830, Some(m)) => match model_3830(cu, m)? {
            2 => on_3830_model_2(g),
            _ => g,
        },
        (StorageControl::S3880, Some(m)) => {
            model_3880(cu, m)?;
            g
        }
        (_, Some(m)) => return Err(no_model(cu, m)),
    };
    let features: &[&str] = match g.control {
        StorageControl::S2314 => &["two-channel-switch"],
        StorageControl::S3830 => &["two-channel-switch", "two-channel-switch-additional"],
        // Not the two-channel switch: the Model 4's, which attaches only
        // the 3370 and the 3375 ([3880] pp. 1-1, 1-4, 1-5); for the 3340
        // the pairs only ([3880] p. 1-4, D132).
        StorageControl::S3880 if g.image_type == 0x40 => &[
            "two-channel-switch-pair",
            "two-channel-switch-pair-additional",
        ],
        // The 3375: the Model 4's two-channel switch and the pairs, which
        // the Model 4 has not ([3880] p. 1-4; D134), and the speed
        // matching buffer (pp. 1-4, 1-6; D210).
        StorageControl::S3880 if g.image_type == 0x75 => &[
            "two-channel-switch",
            "two-channel-switch-pair",
            "two-channel-switch-pair-additional",
            "speed-matching-buffer",
        ],
        // The 3380: also the attachments of a 3880 model 3 for its larger
        // models ([3880] pp. 1-8, 1-9; D203), and the speed matching buffer
        // for the A04, AA4 and B04 (pp. 1-4, 1-5; D210).
        StorageControl::S3880 if g.image_type == 0x80 => &[
            "two-channel-switch-pair",
            "two-channel-switch-pair-additional",
            "eight-channel-switch",
            "3380-extended-attachment",
            "3380-aj4-ak4-attachment",
            "speed-matching-buffer",
        ],
        StorageControl::S3880 => &[
            "two-channel-switch-pair",
            "two-channel-switch-pair-additional",
            "eight-channel-switch",
        ],
        StorageControl::S3990 => &[],
    };
    let switch = switch_features(cu, h, g.control, g.name, features)?;
    let has = |name: &str| h.features.iter().any(|f| f == name);
    if !has("speed-matching-buffer") {
        return Ok((g, switch));
    }
    // "The speed matching buffer cannot be used with the 3380 Extended
    // Attachment on the Model 3 or if the 3380 AJ4/AK4 Attachment (Feature
    // 3005) is installed" ([3880] p. 1-5; D210).
    if let Some(f) = ["3380-extended-attachment", "3380-aj4-ak4-attachment"]
        .into_iter()
        .find(|f| has(f))
    {
        return Err(format!(
            "cpc.toml: control unit {cu:03X}: speed-matching-buffer cannot be used with {f} \
             (GA26-1661-9 p. 1-5)"
        ));
    }
    Ok((with_speed_matching_buffer(g), switch))
}

/// Whether the storage control `control` of a `name` has a channel-switch
/// feature, of those it can have (`features`), by the hardware of its
/// control unit `cu` in `cpc.toml` (D64).
fn switch_features(
    cu: u16,
    h: &ControlUnitHardware,
    control: StorageControl,
    name: &str,
    features: &[&str],
) -> Result<bool, String> {
    // Model choice: without a model no 3880 has both the Model 4's
    // two-channel switch and a pair (D134); with one, [`storage_directors`]
    // checks each feature against it (D209).
    if control == StorageControl::S3880
        && h.features.iter().any(|f| f == "two-channel-switch")
        && h.features
            .iter()
            .any(|f| f.starts_with("two-channel-switch-pair"))
    {
        return Err(format!(
            "cpc.toml: control unit {cu:03X}: two-channel-switch is the 3880 Model 4's, \
             which has no two-channel-switch-pair"
        ));
    }
    for f in &h.features {
        if !features.contains(&f.as_str()) {
            return Err(format!(
                "cpc.toml: control unit {cu:03X}: {f} is not a feature of the storage \
                 control of the {name} ({})",
                if features.is_empty() {
                    "none modelled".to_string()
                } else {
                    features.join(", ")
                }
            ));
        }
    }
    Ok(h.features.iter().any(|f| f.contains("switch")))
}

/// How many channels the storage control of a disk's control unit attaches
/// to (D211), and what says so: one without a channel-switch feature; two
/// with the two-channel switch (the 2314's, the 3830's and the 3880 Model
/// 4's) or the 3880's two-channel switch pair; four with the 3830's
/// additional two-channel switch or the 3880's additional pair; eight with
/// the 3880's eight-channel switch (GA26-1617-3 p. 1-2, GA26-1592-5 p. 74,
/// GA26-1661-9 pp. 1-4, 1-5). The 3990 four without a feature: model
/// choice, IOCP's limit, "Each logical control unit has one to four
/// channel paths" (GC28-1027-7 p. 1-14). For tapes (D216 Q1): the 3803
/// two with its Two-Channel Switch (GA32-0021-1 pp. 15-16), the 3480 four,
/// its channel adapters A to D (GC35-0042-4 p. 83).
pub fn switch_channels(unit: &str, features: &[String]) -> (usize, String) {
    if unit == "3990" {
        return (4, "the 3990's four paths".into());
    }
    if unit == "3480" {
        return (
            4,
            "the 3480's channel adapters A to D, GC35-0042-4 p. 83".into(),
        );
    }
    if unit == "3803" && features.iter().any(|f| f == "two-channel-switch") {
        return (
            2,
            "the 3803's two-channel-switch, GA32-0021-1 pp. 15-16".into(),
        );
    }
    features
        .iter()
        .filter_map(|f| {
            let n = match f.as_str() {
                "two-channel-switch" | "two-channel-switch-pair" => 2,
                "two-channel-switch-additional" | "two-channel-switch-pair-additional" => 4,
                "eight-channel-switch" => 8,
                _ => return None,
            };
            Some((n, f.clone()))
        })
        .max_by_key(|(n, _)| *n)
        .unwrap_or_else(|| (1, "no channel-switch feature".into()))
}

/// The further channel paths of device `d`, attached at `address` to
/// `control` (D211): one [`Alternate`] for each of its alternate
/// addresses, from [`PATHS`] up, for a CKD drive or a 3370 of this CPC
/// (D213 Q5), or a tape on a 3803 or a 3480 control unit (D216), on
/// control units whose channel-switch features attach to as many channels
/// each, one control unit or the several its type may be on (D198 Q1, Q3). `Err` of the outer result refuses the configuration:
/// more channels on a control unit than its feature attaches to. `Err` of
/// the inner one is why the alternate addresses are not attached, for a
/// warning: a device on more than one control unit that takes one
/// ([`on_one_control_unit`]), a tape on a control unit without a channel
/// switch (D216 Q1, [`tape_one_path`]), an FBA drive of one path, or not a
/// disk drive of this CPC (D211 Q5, D213 Q1; [`one_path`]). The drive learns
/// that it has several interfaces. An alternate address that is another
/// device's needs no check here: IOCP refuses two devices with one unit
/// address on a channel path (ICP305I).
fn alternate_paths(
    d: &iocp::Device,
    address: u16,
    control: &Arc<ferrite_ccw::ControlUnit>,
    iocds: &Iocds,
    cpc: &Cpc,
    io_signal: &shared::Signal,
) -> Result<Result<Vec<(u16, Alternate)>, String>, String> {
    if let Some(why) = on_one_control_unit(d, iocds) {
        return Ok(Err(why));
    }
    let unit = address as u8;
    // A tape on a control unit without a channel switch (D216 Q1).
    let kind = d.control_units.first().map_or("", |&cu| unit_of(iocds, cu));
    if let Some(why) = tape_one_path(&d.unit, kind) {
        return Ok(Err(why.into()));
    }
    if control.device(unit).paths().is_none() {
        return Ok(Err(one_path(&d.unit).into()));
    }
    // Each control unit's channels against its own channel-switch feature
    // (D198 Q3).
    for &cu in &d.control_units {
        let kind = unit_of(iocds, cu);
        let features = cpc
            .control_unit(cu)?
            .map(|h| h.features.clone())
            .unwrap_or_default();
        let (allowed, why) = switch_channels(kind, &features);
        let channels = iocds.channels_of(cu, d.set);
        if channels.len() > allowed {
            let list = channels
                .iter()
                .map(|ch| format!("{ch:X}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "cpc.toml: control unit {cu:03X}: device {:03X} has paths on {} channels \
                 ({list}), and the {} attaches to {allowed} ({why})",
                d.number,
                channels.len(),
                if is_tape(&d.unit) {
                    "tape control"
                } else {
                    "storage control"
                }
            ));
        }
    }
    Alternate::enable(control, unit, Arc::clone(io_signal));
    Ok(Ok(d
        .alternates
        .iter()
        .zip(PATHS..)
        .map(|(&a, interface)| (a, Alternate::new(Arc::clone(control), unit, interface)))
        .collect()))
}

/// Whether `unit` is a tape drive.
fn is_tape(unit: &str) -> bool {
    ferrite_se::iocp::takes(unit) == Some(ferrite_se::iocp::Takes::Tape)
}

/// Why a tape drive on several channels takes no further path (D216 Q1):
/// none for the 3420 on a 3803 and the 3480 on its control unit, whose
/// channel switch [`switch_channels`] counts; the 2803 has no two-channel
/// switch (A22-6866-4), and no source gives the 3411 one. None for a
/// device that is not a tape.
fn tape_one_path(unit: &str, control: &str) -> Option<&'static str> {
    if !is_tape(unit) {
        return None;
    }
    match (unit, control) {
        ("3420", "3803") | ("3480", "3480") => None,
        ("3410", _) | (_, "3411") => Some("no source gives the 3411 a channel switch"),
        ("2401" | "2420", _) | (_, "2803") => {
            Some("the 2803 has no two-channel switch, A22-6866-4")
        }
        _ => Some("a tape takes further paths on a 3803 or a 3480 control unit"),
    }
}

/// The features of a tape drive's control unit in `cpc.toml` (D216 Q6):
/// the 3803's `two-channel-switch` (GA32-0021-1 pp. 15-16); the 2803, the
/// 3411 and the 3480 have none modelled. Whether the 3803 has it.
fn tape_switch(d: &iocp::Device, kind: Option<&str>, cpc: &Cpc) -> Result<bool, String> {
    let Some(&cu) = d.control_units.first() else {
        return Ok(false);
    };
    let Some(h) = cpc.control_unit(cu)? else {
        return Ok(false);
    };
    let kind = kind.unwrap_or("control unit of no type");
    match h
        .features
        .iter()
        .find(|&f| !(kind == "3803" && f == "two-channel-switch"))
    {
        Some(f) => Err(format!(
            "cpc.toml: control unit {cu:03X}: {f} is not a feature of the {kind} \
             (the 3803's two-channel-switch alone is modelled)"
        )),
        None => Ok(kind == "3803" && !h.features.is_empty()),
    }
}

/// Why a device on several channels takes no further path (D211 Q5, D213
/// Q1): the FBA drives but the 3370 have one path; any other device is not
/// a disk drive of this CPC (a drive of another CPC); a tape says why in
/// [`tape_one_path`].
fn one_path(unit: &str) -> &'static str {
    match unit {
        "0671" => "the 0671 has one path",
        "3310" => "the 3310 has one path, on the 4331's DASD adapter",
        "9332" | "9335" | "9336" => "the 9332, 9335 and 9336 have no channel-switch feature",
        _ => "not a disk drive of this CPC",
    }
}

/// Why a device on more than one control unit answers at its primary
/// address alone (D198 Q1, FE0114W): the disks whose second control unit
/// is not modelled, a disk on control units of two kinds of storage
/// control, a tape (D216 Q1), and any other device. None for a device on
/// one control unit, or a disk that answers through all of its own.
fn on_one_control_unit(d: &iocp::Device, iocds: &Iocds) -> Option<String> {
    if d.control_units.len() < 2 {
        return None;
    }
    let why = match d.unit.as_str() {
        "2314" | "2319" => "no manual at hand describes the 2314's second control unit".to_string(),
        "2305" => "the 2305 has no alternate control unit (GC26-3792-8 Fig. 13)".into(),
        "0671" | "3310" | "9332" | "9335" | "9336" => one_path(&d.unit).into(),
        "3330" | "3333" | "3340" | "3344" | "3350" | "3370" | "3375" | "3380" | "3390" => {
            let kinds: BTreeSet<&str> = d
                .control_units
                .iter()
                .map(|&cu| unit_of(iocds, cu))
                .collect();
            if kinds.len() < 2 {
                return None;
            }
            format!(
                "of two kinds of storage control ({}), and one drive answering as two is not \
                 modelled (GC28-1027-7 D-3 note 6)",
                kinds.into_iter().collect::<Vec<_>>().join(" and ")
            )
        }
        unit if is_tape(unit) => "a tape takes further paths on one control unit alone".into(),
        _ => "not a disk drive".into(),
    };
    Some(format!("on more than one control unit, {why}"))
}

/// The UNIT of control unit `cu`.
fn unit_of(iocds: &Iocds, cu: u16) -> &str {
    iocds
        .control_units
        .iter()
        .find(|c| c.number == cu)
        .map_or("", |c| c.unit.as_str())
}

/// The control unit device `d`'s primary address comes through (D198
/// Q3): the one of its control units on the primary address's channel; its
/// first for a device without a path.
fn primary_control_unit(d: &iocp::Device, iocds: &Iocds) -> Option<u16> {
    let channel = d.address.map(|a| (a >> 8) as u8);
    d.control_units
        .iter()
        .copied()
        .find(|&cu| channel.is_some_and(|ch| iocds.channels_of(cu, d.set).contains(&ch)))
        .or_else(|| d.control_units.first().copied())
}

/// The paths of device `d` it answers at, its interfaces in order (its
/// primary address, then its alternate addresses from [`PATHS`] up): for
/// each, the control unit it comes through, its channel and the
/// channel's place among that control unit's channels (D198 Q3, Q5, Q7).
/// A device on more than one control unit that takes one
/// ([`on_one_control_unit`]) answers at its primary address alone.
fn device_paths(d: &iocp::Device, iocds: &Iocds) -> Vec<(u16, u8, u8)> {
    let all = on_one_control_unit(d, iocds).is_none();
    d.address
        .into_iter()
        .chain(d.alternates.iter().copied().filter(|_| all))
        .filter_map(|a| {
            let ch = (a >> 8) as u8;
            d.control_units.iter().find_map(|&cu| {
                let place = iocds.channels_of(cu, d.set).iter().position(|&c| c == ch)?;
                Some((cu, ch, u8::try_from(place).unwrap_or(u8::MAX)))
            })
        })
        .collect()
}

/// What [`usage_channels`] gives: the number of paths and the channels the
/// switch attaches to, and the places.
type Letters = ((u16, u8), Places);

/// The channel letters of a disk's usage counts (D195 Q1, N113): the
/// paths of its primary address's control unit in this CPC (D211), and
/// the channels its storage control's channel-switch feature attaches to;
/// none for a disk on no control unit. On more than one control unit, each
/// interface's place among the paths of its own control unit and that
/// one's switch (D198 Q7, [`Places`]); none on one.
fn usage_channels(d: &iocp::Device, iocds: &Iocds, cpc: &Cpc) -> Result<Option<Letters>, String> {
    let Some(cu) = primary_control_unit(d, iocds) else {
        return Ok(None);
    };
    let switch_of = |cu: u16| -> Result<u8, String> {
        let features = cpc
            .control_unit(cu)?
            .map(|h| h.features.clone())
            .unwrap_or_default();
        Ok(u8::try_from(switch_channels(unit_of(iocds, cu), &features).0).unwrap_or(u8::MAX))
    };
    let paths = device_paths(d, iocds);
    let own = paths.iter().filter(|(c, ..)| *c == cu).count().max(1);
    let places = if paths.iter().any(|(c, ..)| *c != cu) {
        paths
            .iter()
            .map(|&(c, _, place)| Ok((place, switch_of(c)?)))
            .collect::<Result<Places, String>>()?
    } else {
        Places::new()
    };
    Ok(Some((
        (u16::try_from(own).unwrap_or(u16::MAX), switch_of(cu)?),
        places,
    )))
}

/// The disks on more than one control unit (D198 Q1, Q6): no more
/// control units than their type is attached to, and the features that
/// shape the drive alike on each, so that its Sense ID, Read Device
/// Characteristics and sense are the same through every one. Refused at
/// the power-on reset, naming the device, the control units and the page.
pub fn several_control_units(iocds: &Iocds, cpc: &Cpc) -> Result<(), String> {
    for d in iocds
        .devices
        .iter()
        .filter(|d| d.control_units.len() > 1 && on_one_control_unit(d, iocds).is_none())
    {
        let units = d
            .control_units
            .iter()
            .map(|cu| format!("{cu:03X}"))
            .collect::<Vec<_>>()
            .join(", ");
        let kind = unit_of(iocds, d.control_units[0]);
        let (most, what) = match (d.unit.as_str(), kind) {
            ("3330" | "3333", _) => (2, "its string switch, GA26-1617-3 p. 68"),
            ("3340" | "3344", _) => (2, "its string switch, GA26-1619-4 p. 3"),
            ("3350", _) => (2, "its string switch, GA26-1638-0 p. 6"),
            ("3370", _) => (2, "its string switch, GA26-1657-1 p. 2"),
            ("3375", _) => (4, "the A1's and the D1's string switches, GA26-1666-2 p. 2"),
            (_, "3990") => (2, "the 3990's two storage directors, GA32-0099-06 1.4.6"),
            _ => (2, "the 3380's two controllers, GA26-1664-3 pp. 1, 3"),
        };
        if d.control_units.len() > most {
            return Err(format!(
                "device {:03X}: on {} control units ({units}); a {} is on at most {most} \
                 ({what})",
                d.number,
                d.control_units.len(),
                d.unit
            ));
        }
        if kind != "3880" || !matches!(d.unit.as_str(), "3375" | "3380") {
            continue;
        }
        let hardware = d
            .control_units
            .iter()
            .map(|&cu| Ok((cu, cpc.control_unit(cu)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let has = |h: Option<&ControlUnitHardware>, f: &str| {
            h.is_some_and(|h| h.features.iter().any(|x| x == f))
        };
        let (first, h0) = hardware[0];
        for &(cu, h) in &hardware[1..] {
            if has(h, "speed-matching-buffer") != has(h0, "speed-matching-buffer") {
                let page = if d.unit == "3375" { "5-16" } else { "5-17" };
                return Err(format!(
                    "device {:03X}: control units {first:03X} and {cu:03X} differ in \
                     speed-matching-buffer: both storage directors must have the speed matching \
                     buffer feature or neither (GA26-1661-9 p. {page})",
                    d.number
                ));
            }
            if d.unit == "3380" && attachment_3380(h) != attachment_3380(h0) {
                let (feature, why) =
                    if has(h, "3380-aj4-ak4-attachment") != has(h0, "3380-aj4-ak4-attachment") {
                        (
                            "3380-aj4-ak4-attachment",
                            "DASD units cannot be shared with another 3880 Model 3 that does not \
                             have Feature 3005 installed (GA26-1661-9 pp. 1-9, 1-10)",
                        )
                    } else {
                        (
                            "3380-extended-attachment",
                            "the drive's Read Device Characteristics would differ through them",
                        )
                    };
                return Err(format!(
                    "device {:03X}: control units {first:03X} and {cu:03X} differ in {feature}: \
                     {why}",
                    d.number
                ));
            }
        }
    }
    Ok(())
}

/// The device number on the server of a drive of another CPC (D135,
/// D213): `device` of `emio.toml`, hexadecimal, or the drive's own
/// `number`.
fn served_number(number: u16, device: Option<&str>) -> Result<u16, String> {
    match device {
        Some(h) => u16::from_str_radix(h, 16)
            .ok()
            .filter(|n| *n <= 0xFFF)
            .ok_or_else(|| {
                format!("emio.toml: device {number:03X}: device {h:?} is not 000 to FFF")
            }),
        None => Ok(number),
    }
}

/// `FERRITE_DASD_USAGE`: disk `number`'s highest usage counts and its
/// offloads, on standard error when it is closed (D195).
fn usage_report(number: u16) -> Box<dyn Fn(String) + Send> {
    Box::new(move |text| eprintln!("device {number:03X}: {text}"))
}

/// How a 3380 attaches to the 3880 of control unit `hardware` (D203): by
/// its features `3380-aj4-ak4-attachment` (feature 3005), which rules when
/// both are given, and `3380-extended-attachment`.
pub fn attachment_3380(hardware: Option<&ControlUnitHardware>) -> Attachment3380 {
    let has = |name: &str| hardware.is_some_and(|h| h.features.iter().any(|f| f == name));
    if has("3380-aj4-ak4-attachment") {
        Attachment3380::Feature3005
    } else if has("3380-extended-attachment") {
        Attachment3380::Extended
    } else {
        Attachment3380::Base
    }
}

/// The 3274 unit of a control unit's `model` in `cpc.toml`: a D unit
/// unless it names a B unit, `1B` or `21B` (D42, amended:
/// most systems want Write Structured Field; VM/370 CE's CP wants a
/// B unit, set explicitly).
pub fn display_unit_of(model: Option<&str>) -> Result<DisplayUnit, String> {
    match model.map(str::to_ascii_uppercase).as_deref() {
        Some("1B" | "21B") => Ok(DisplayUnit::B),
        None | Some("1D" | "21D" | "31D" | "41D") => Ok(DisplayUnit::D),
        Some(m) => Err(format!(
            "{m} is not a model of the 3274 (1B, 21B, 1D, 21D, 31D, 41D)"
        )),
    }
}

/// Whether the 3880 of a 3370 has a channel-switch feature (D140, D64):
/// as for the 3375, the Model 4's two-channel switch, which attaches only
/// the 3370 and the 3375, and the pairs ([3880] pp. 1-1, 1-4, 1-5). The
/// 3880's models 1 to 4 are taken, and [`storage_directors`] checks them
/// (D209); the 6310 has none modelled. The 0671 (`unit`) has one path and
/// no feature (D142 Q3), nor have the 9332, 9335 and 9336 on their 6310
/// and the 3310 on its 3880 (D146 Q3).
pub fn fba_hardware(
    cu: u16,
    hardware: Option<&ControlUnitHardware>,
    unit: &str,
) -> Result<bool, String> {
    let Some(h) = hardware else {
        return Ok(false);
    };
    if let Some(m) = &h.model {
        if fba::control_unit(unit) == Some("3880") {
            model_3880(cu, m)?;
        } else {
            return Err(no_model(cu, m));
        }
    }
    if unit != "3370" {
        return match h.features.first() {
            Some(f) => Err(format!(
                "cpc.toml: control unit {cu:03X}: {f} is not a feature of the storage control \
                 of the {unit} (none modelled)"
            )),
            None => Ok(false),
        };
    }
    switch_features(
        cu,
        h,
        StorageControl::S3880,
        unit,
        &[
            "two-channel-switch",
            "two-channel-switch-pair",
            "two-channel-switch-pair-additional",
        ],
    )
}

/// A model of the 3880 in `cpc.toml` (D209 Q2): 1 to 4, which attach
/// different disks ([3880] pp. 1-2, 1-3). The models 11, 13, 21 and 23
/// are not modelled.
fn model_3880(cu: u16, model: &str) -> Result<u8, String> {
    match model {
        "1" => Ok(1),
        "2" => Ok(2),
        "3" => Ok(3),
        "4" => Ok(4),
        "11" | "13" | "21" | "23" => Err(format!(
            "cpc.toml: control unit {cu:03X}: the 3880 model {model} is not modelled"
        )),
        _ => Err(format!(
            "cpc.toml: control unit {cu:03X}: {model} is not a model of the 3880 (1, 2, 3, 4)"
        )),
    }
}

/// The refusal of a `model` of the control unit `cu` whose storage control
/// has no model that is modelled.
fn no_model(cu: u16, model: &str) -> String {
    format!(
        "cpc.toml: control unit {cu:03X}: model {model}: only the 2314 (1), the 3830 (1, 2) \
         and the 3880 (1 to 4) have models that are modelled"
    )
}

/// A model of the 3830 in `cpc.toml` (D233 Q1): 1 ([1592]) or 2
/// ([1617]), whose 3330s differ in Read Sector ([1617] p. 40). Without a
/// model a 3330 of the models 1 and 2 is the model 1's and the 3330 model
/// 11, the 3340 and the 3344 are the model 2's, as before D233.
fn model_3830(cu: u16, model: &str) -> Result<u8, String> {
    match model {
        "1" => Ok(1),
        "2" => Ok(2),
        _ => Err(format!(
            "cpc.toml: control unit {cu:03X}: {model} is not a model of the 3830 (1, 2)"
        )),
    }
}

/// The 3830's models of an IOCDS (D233 Q1): a 3830 model 1 attaches the
/// 3330 models 1 and 2 alone ([1592] p. 1: "Two models of the 3330 are
/// available"; p. 2, Fig. 1: "3330 - Responds to commands from 3830-1"),
/// not the 3333, the 3330 model 11, which is on a 3333 model 11 ([1615]
/// pp. 1, 2: the 3333 attaches to a 3830 model 2, and Fig. 1 has no 3830
/// model 1), nor the 3340 and the 3344 (D132, D207). Refused at the
/// power-on reset, naming the control unit and the device. The model's
/// value is checked with the drives ([`dasd_hardware`]).
pub fn models_of_the_3830(iocds: &Iocds, cpc: &ferrite_se::config::Cpc) -> Result<(), String> {
    for c in iocds.control_units.iter().filter(|c| c.unit == "3830") {
        let Some(h) = cpc.control_unit(c.number)? else {
            continue;
        };
        if h.model
            .as_deref()
            .map(|m| model_3830(c.number, m))
            .transpose()?
            != Some(1)
        {
            continue;
        }
        for d in iocds
            .devices
            .iter()
            .filter(|d| d.control_units.contains(&c.number))
        {
            let model_11 = d.unit == "3330" && d.model.as_deref() == Some("11");
            if matches!(d.unit.as_str(), "3333" | "3340" | "3344") || model_11 {
                return Err(format!(
                    "cpc.toml: control unit {:03X}: a 3830 model 1 attaches the 3330 models 1 \
                     and 2 only, not device {:03X}, a {}{} (GA26-1592-5 pp. 1-3; \
                     GA26-1615-3 pp. 1, 2)",
                    c.number,
                    d.number,
                    d.unit,
                    if model_11 { " model 11" } else { "" }
                ));
            }
        }
    }
    Ok(())
}

/// The disk storage option of a 3880 storage director that a device of
/// `unit` belongs to (D209 Q1): "The five disk storage options listed
/// above are mutually exclusive on a storage director" ([3880] p. 1-2).
/// Model choice: the 0671 and the 3310, which Ferrite puts on a 3880 (D142,
/// D146), go with the 3370, the option of fixed block channel programs.
pub fn director_option(unit: &str) -> Option<&'static str> {
    match unit {
        "3340" | "3344" => Some("the 3340 and the 3344"),
        "3330" | "3333" | "3350" => Some("the 3330, the 3333 and the 3350"),
        "3370" | "0671" | "3310" => Some("the 3370, the 0671 and the 3310"),
        "3375" => Some("the 3375"),
        "3380" => Some("the 3380"),
        _ => None,
    }
}

/// What a 3880 `model` attaches, if not every option, and whether it
/// attaches a device of `unit` (D209 Q2; [3880] pp. 1-2, 1-3): the model 1
/// all but the 3380, the model 3 the 3380 only, the model 4 the 3370 and
/// the 3375 only. Model choice: Ferrite does not join two control units
/// into one 3880, so a storage director of a model 2 takes the 3380 or
/// another option, and the model 4's single director is not checked
/// against another.
fn model_attaches(model: u8, unit: &str) -> Result<(), &'static str> {
    match model {
        1 if unit == "3380" => Err("all but the 3380"),
        3 if unit != "3380" => Err("the 3380 only"),
        4 if !matches!(unit, "3370" | "0671" | "3310" | "3375") => {
            Err("the 3370 and the 3375 only")
        }
        _ => Ok(()),
    }
}

/// Whether a 3880 `model` has the `feature` (D209 Q2; [3880] pp. 1-4,
/// 1-9): the two-channel switch is the Model 4's; the pairs, the
/// eight-channel switch and the speed matching buffer (D210) are "not
/// available for a 3880 Model 4"; the 3380's attachments are the Model
/// 3's. Other features are the device's to
/// check ([`dasd_hardware`], [`fba_hardware`]).
fn model_has(cu: u16, model: u8, feature: &str) -> Result<(), String> {
    let (has, which, page) = match feature {
        "two-channel-switch" => (model == 4, "the 3880 Model 4's", "1-4"),
        "two-channel-switch-pair"
        | "two-channel-switch-pair-additional"
        | "eight-channel-switch" => (model != 4, "not available for a 3880 Model 4", "1-4"),
        "3380-extended-attachment" | "3380-aj4-ak4-attachment" => {
            (model == 3, "the 3880 Model 3's", "1-9")
        }
        "speed-matching-buffer" => (model != 4, "not available for a 3880 Model 4", "1-4"),
        _ => (true, "", ""),
    };
    if has {
        Ok(())
    } else {
        Err(format!(
            "cpc.toml: control unit {cu:03X}: model {model}: {feature} is {which} \
             (GA26-1661-9 p. {page})"
        ))
    }
}

/// The 3880's storage directors of an IOCDS (D209): each control unit of
/// UNIT=3880 is one ("each storage director has its own data path, control
/// path, and address for channel communication", [3880] p. 1-2), whose
/// devices are of one disk storage option ([`director_option`]); with a
/// `model` in `cpc.toml`, the model attaches the option and has the
/// features given.
pub fn storage_directors(iocds: &Iocds, cpc: &ferrite_se::config::Cpc) -> Result<(), String> {
    for c in iocds.control_units.iter().filter(|c| c.unit == "3880") {
        let devices: Vec<(&iocp::Device, &str)> = iocds
            .devices
            .iter()
            .filter(|d| d.control_units.contains(&c.number))
            .filter_map(|d| director_option(&d.unit).map(|o| (d, o)))
            .collect();
        if let Some(&(first, option)) = devices.first()
            && let Some(&(other, another)) = devices.iter().find(|(_, o)| *o != option)
        {
            return Err(format!(
                "control unit {:03X}: device {:03X}, a {}, and device {:03X}, a {}, are of two \
                 disk storage options ({option}; {another}), which are mutually exclusive on a \
                 3880 storage director (GA26-1661-9 p. 1-2)",
                c.number, first.number, first.unit, other.number, other.unit
            ));
        }
        let Some(h) = cpc.control_unit(c.number)? else {
            continue;
        };
        let Some(m) = h.model.as_deref() else {
            continue;
        };
        let model = model_3880(c.number, m)?;
        for f in &h.features {
            model_has(c.number, model, f)?;
        }
        for (d, _) in &devices {
            model_attaches(model, &d.unit).map_err(|attaches| {
                format!(
                    "cpc.toml: control unit {:03X}: a 3880 model {model} attaches {attaches}, \
                     not device {:03X}, a {} (GA26-1661-9 pp. 1-2, 1-3)",
                    c.number, d.number, d.unit
                )
            })?;
        }
    }
    Ok(())
}

/// The storage director IDs of the 3880's control units (D221 Q1, N124):
/// in ascending control unit number X'02', X'04', X'06' and so on, each
/// the first, even director of a 3880 of its own, whose odd partner is not
/// configured ("The two numbers must be consecutive, with the even number
/// having the smaller value ... Numbering should not begin with X'00' and
/// X'01'", [3880] p. A-7). The even IDs X'02' to X'FE' are 127: a 128th
/// 3880 control unit is refused, so that no two directors report one ID
/// to EREP.
pub fn director_ids(iocds: &Iocds) -> Result<BTreeMap<u16, u8>, String> {
    let units: BTreeSet<u16> = iocds
        .control_units
        .iter()
        .filter(|c| c.unit == "3880")
        .map(|c| c.number)
        .collect();
    if units.len() > 127 {
        return Err(format!(
            "{} control units of UNIT=3880: a storage director's ID is one of the 127 even \
             numbers X'02' to X'FE', so a CPC has at most 127 (GA26-1661-9 p. A-7)",
            units.len()
        ));
    }
    Ok(units.into_iter().zip((2..=0xFE).step_by(2)).collect())
}

/// A drive another CPC may reach (D135, D213): its device number, control
/// unit and unit address, and what a client is told of its image.
struct Servable {
    number: u16,
    control: Option<u16>,
    address: u8,
    image: shared::Image,
}

/// Starts the device server of `[device-server]` (D135) for the drives
/// that may be served (those with a channel-switch feature of their
/// storage control, and a 3990's; a 3370's, D213), on a thread of its own
/// that takes
/// each client on a thread; the text of FE0111I, and the drives served.
/// With `only`, the list of `devices`, no other drive is served, also when
/// that leaves none (D274). A client's beginning and end are told through
/// `reports` (FE0217I).
fn device_server(
    server: &ferrite_se::config::DeviceServer,
    only: Option<&BTreeSet<u16>>,
    servable: Vec<Servable>,
    controls: &BTreeMap<u16, Arc<ferrite_ccw::ControlUnit>>,
    signal: &shared::Signal,
    reports: &Sender<Input>,
) -> Result<(String, BTreeSet<u16>), String> {
    let mut drives = shared::Drives::new();
    for s in servable {
        if only.is_some_and(|only| !only.contains(&s.number)) {
            continue;
        }
        let Some(unit) = s.control.and_then(|c| controls.get(&c)) else {
            continue;
        };
        drives.insert(
            s.number,
            Served::new(Arc::clone(unit), s.address, s.image, Arc::clone(signal)),
        );
    }
    let at = listen::address(&server.bind, server.port);
    let listener =
        TcpListener::bind(&at).map_err(|e| format!("cpc.toml: [device-server] {at}: {e}"))?;
    // The port the system chose for port 0.
    let at = listener.local_addr().map_or(at, |a| a.to_string());
    let served: BTreeSet<u16> = drives.keys().copied().collect();
    let numbers: Vec<String> = served.iter().map(|n| format!("{n:03X}")).collect();
    let text = match only {
        _ if !numbers.is_empty() => {
            format!("device server on {at}: drives {}", numbers.join(", "))
        }
        Some(only) if only.is_empty() => format!(
            "device server on {at}: no drive to serve (`devices` of [device-server] in \
             cpc.toml is empty)"
        ),
        Some(_) => format!(
            "device server on {at}: no drive to serve (none that `devices` of \
             [device-server] in cpc.toml lists can be served)"
        ),
        None => format!(
            "device server on {at}: no drive to serve (a drive is served with a \
             channel-switch feature of its storage control, or on a 3990)"
        ),
    };
    let drives = Arc::new(drives);
    let to = reports.clone();
    let tell: shared::Tell = Arc::new(move |device, text, warning| {
        let _ = to.send(Input::Connection {
            device,
            text,
            warning,
        });
    });
    let port = port_teller(format!("the device server on {at}"), reports.clone());
    std::thread::Builder::new()
        .name("device-server".into())
        .spawn(move || {
            let mut door = Door::new(listener, port.clone());
            let room = Arc::new(Room::new(room::MOST));
            loop {
                let (stream, from) = door.accept();
                let (stay, closed) = match room.enter(&stream, from) {
                    Ok(entered) => entered,
                    Err(e) => {
                        door.failed(&e);
                        continue;
                    }
                };
                if let Some(c) = closed {
                    port(format!(
                        "the connection from {}, without a request, is closed for a new one: {}",
                        c.from,
                        c.why()
                    ));
                }
                let (drives, tell) = (Arc::clone(&drives), Arc::clone(&tell));
                let served = ferrite_host::listen::start("device-server client", move || {
                    let _ = stream.set_nodelay(true);
                    // A client that is gone gives its interface back, and with
                    // it a reservation (D281).
                    let _ = ferrite_host::tcpnje::keepalive(&stream);
                    let until = std::time::Instant::now() + HELLO_WAIT;
                    let Ok(first) = shared::first(&mut stay.first(&stream, until)) else {
                        return;
                    };
                    drop(stay);
                    let _ = stream.set_read_timeout(None);
                    if let Ok(reader) = stream.try_clone() {
                        shared::accept(&drives, first, reader, stream, &tell);
                    }
                });
                if let Err(e) = served {
                    door.failed(&e);
                }
            }
        })
        .map_err(|e| format!("device server: {e}"))?;
    Ok((text, served))
}

/// How long a client of the device server may take for its first request.
const HELLO_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Tells the operator of a port as a whole (FE0244W): `what` with the text.
pub(crate) fn port_teller(
    what: String,
    reports: Sender<Input>,
) -> impl Fn(String) + Clone + Send + 'static {
    move |text| {
        let text = format!("{what}: {text}");
        let _ = reports.send(Input::Port { text });
    }
}

/// A drive of another CPC (D135): connected to `server`, told `Hello` for
/// its device `on`, with its replies pumped on a thread; what the server
/// says of the image. A lost connection is told through `reports`
/// (FE0218W), and connecting again (FE0217I).
fn remote_drive(
    server: &str,
    on: u16,
    number: u16,
    signal: &shared::Signal,
    reports: &Sender<Input>,
) -> Result<(Remote, shared::Image), String> {
    let connect = {
        let (server, to) = (server.to_owned(), reports.clone());
        move || -> Result<(Arc<Link>, shared::Image), String> {
            let stream = shared::connect(&server).map_err(|e| e.to_string())?;
            let _ = stream.set_nodelay(true);
            let reader = stream.try_clone().map_err(|e| e.to_string())?;
            let requests = shared::Requests::new(stream).map_err(|e| e.to_string())?;
            let link = Link::new(Box::new(requests));
            let (pumped, lost, at) = (Arc::clone(&link), to.clone(), server.clone());
            // A connection that is refused was none.
            let (welcome, welcomed) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                pumped.pump(reader);
                if welcomed.recv().is_err() {
                    return;
                }
                let _ = lost.send(Input::Connection {
                    device: number,
                    text: format!(
                        "the connection to the device server {at} is lost; not operational until \
                         it connects again"
                    ),
                    warning: true,
                });
            });
            let image = Remote::hello(&link, on)?;
            let _ = welcome.send(());
            let size = match image {
                shared::Image::Ckd { cylinders, .. } => format!("{cylinders} cylinders"),
                shared::Image::Fba { blocks, .. } => format!("{blocks} blocks"),
            };
            let _ = to.send(Input::Connection {
                device: number,
                text: format!("device {on:03X} of the device server {server}, its image of {size}"),
                warning: false,
            });
            Ok((link, image))
        }
    };
    let (link, image) = connect()?;
    let (to, at) = (reports.clone(), server.to_owned());
    let mut told_last: Option<String> = None;
    let remote = Remote::new(link, on, Arc::clone(signal)).with_reconnect(Box::new(move || {
        // Tried every second: why it fails is told once, until that
        // changes.
        let made = connect().map(|(link, _)| link);
        let failed = made.as_ref().err();
        if let Some(why) = failed.filter(|why| told_last.as_ref() != Some(why)) {
            let _ = to.send(Input::Connection {
                device: number,
                text: format!("the device server {at} gives no connection: {why}"),
                warning: true,
            });
        }
        told_last = failed.cloned();
        made
    }));
    Ok((remote, image))
}

/// What a ctca side over TCP tells the operator of its connection (FE0217I,
/// FE0218W; D176's missing answer).
fn ctca_tell(device: u16, reports: &Sender<Input>) -> ferrite_host::ctca::Tell {
    let to = reports.clone();
    std::sync::Arc::new(move |text, warning| {
        let _ = to.send(Input::Connection {
            device,
            text,
            warning,
        });
    })
}

/// The sides of the channel-to-channel adapters of `emio.toml` (D67), by
/// device number: pairs of this CPC (`peer`, each naming the
/// other), sides whose other side is another Ferrite over TCP (`listen`,
/// `connect`), and sides whose other side is a Hercules `CTCE` (backend
/// `ctce`, D77; what happens to its connections is told to the operator,
/// FE0217I and FE0218W, through `reports`, as for `listen` and `connect`).
/// Each signals the I/O system of `machine`.
fn ctca_sides(
    backends: &BTreeMap<u16, Backend>,
    machine: &Machine,
    reports: &Sender<Input>,
) -> Result<BTreeMap<u16, Ctca>, String> {
    let io = machine.io().clone();
    let signal: ctca::Signal = std::sync::Arc::new(move || io.signal());
    let mut sides = BTreeMap::new();
    for (&n, b) in backends {
        if let Backend::Ctce {
            lport,
            rhost,
            rport,
            bind,
        } = b
        {
            let at = format!("emio.toml: device {n:03X}");
            if *lport == 0 || *rport == 0 {
                return Err(format!("{at}: lport and rport are 1 to 65535"));
            }
            let bind: std::net::IpAddr = bind
                .parse()
                .map_err(|_| format!("{at}: bind {bind:?} is not an IP address"))?;
            let partner = std::net::ToSocketAddrs::to_socket_addrs(&(rhost.as_str(), *rport))
                .map_err(|e| format!("{at}: rhost {rhost:?}: {e}"))?
                .find(|a| a.is_ipv4())
                .ok_or_else(|| format!("{at}: rhost {rhost:?}: no IPv4 address"))?;
            let endpoint = ferrite_host::ctce::Endpoint {
                bind,
                lport: *lport,
                partner,
                device: n,
            };
            let (side, receiver) = Ctca::side(signal.clone());
            let to = reports.clone();
            let link = ferrite_host::ctce::link(endpoint, receiver, move |note| {
                let _ = to.send(Input::Connection {
                    device: n,
                    text: note.text(&endpoint),
                    warning: note.warning(),
                });
            });
            sides.insert(n, Ctca::new(link, side));
            continue;
        }
        let Backend::Ctca {
            peer,
            listen,
            bind,
            connect,
        } = b
        else {
            continue;
        };
        let at = format!("emio.toml: device {n:03X}");
        match (peer, listen, connect) {
            (Some(p), None, None) => {
                let other = u16::from_str_radix(p, 16)
                    .ok()
                    .filter(|o| *o <= 0xFFF && *o != n)
                    .ok_or_else(|| format!("{at}: peer {p:?} is not another device number"))?;
                let names_back = matches!(
                    backends.get(&other),
                    Some(Backend::Ctca { peer: Some(q), .. })
                        if u16::from_str_radix(q, 16).ok() == Some(n)
                );
                if !names_back {
                    return Err(format!(
                        "{at}: peer {other:03X} is not a ctca whose peer is {n:03X}"
                    ));
                }
                if n < other {
                    let (x, y) = ctca::pair(signal.clone(), signal.clone());
                    sides.insert(n, x);
                    sides.insert(other, y);
                }
            }
            (None, Some(port), None) => {
                let listener =
                    std::net::TcpListener::bind((bind.as_str(), *port)).map_err(|e| {
                        format!("{at}: listen on {}: {e}", listen::address(bind, *port))
                    })?;
                let (side, receiver) = Ctca::side(signal.clone());
                let link = ferrite_host::ctca::link(
                    ferrite_host::ctca::Endpoint::Listen(listener),
                    receiver,
                    ctca_tell(n, reports),
                );
                sides.insert(n, Ctca::new(link, side));
            }
            (None, None, Some(address)) => {
                let (side, receiver) = Ctca::side(signal.clone());
                let link = ferrite_host::ctca::link(
                    ferrite_host::ctca::Endpoint::Connect(address.clone()),
                    receiver,
                    ctca_tell(n, reports),
                );
                sides.insert(n, Ctca::new(link, side));
            }
            _ => {
                return Err(format!(
                    "{at}: a ctca has exactly one of peer, listen and connect"
                ));
            }
        }
    }
    Ok(sides)
}

/// A network of `emio.toml` with its CTCI devices, running (D73).
pub struct NetworkUp {
    /// Its name.
    pub name: String,
    /// The devices that share its interface.
    pub devices: Vec<u16>,
    /// The NAT's settings.
    pub config: nat::Config,
    /// The forwarded ports the host did not let the NAT bind.
    pub refused: Vec<String>,
    /// The NAT, running while this lives.
    pub nat: Nat,
}

/// How often the operator is told of a device's blocks that are not valid:
/// once in this time, with the count of the others.
pub const NOTICE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Tells the operator of a CTCI Write's block that is not valid, at most
/// once in `every` ([`NOTICE_EVERY`]) per device.
pub fn notice(reports: Sender<Input>, every: std::time::Duration) -> ctci::Report {
    let last: Mutex<BTreeMap<u16, (std::time::Instant, u32)>> = Mutex::new(BTreeMap::new());
    Arc::new(move |device, text| {
        let mut l = last.lock().unwrap();
        let now = std::time::Instant::now();
        if let Some((at, held)) = l.get_mut(&device)
            && now.duration_since(*at) < every
        {
            *held += 1;
            return;
        }
        let held = l.insert(device, (now, 0)).map_or(0, |(_, h)| h);
        let text = if held > 0 {
            format!("{text} ({held} more not shown)")
        } else {
            text
        };
        let _ = reports.send(Input::Notice { device, text });
    })
}

/// The text of the message about a network that runs (FE0207I).
pub fn network(n: &NetworkUp) -> String {
    let devices: Vec<String> = n.devices.iter().map(|d| format!("{d:03X}")).collect();
    let c = &n.config;
    let mut text = format!(
        "network {}: CTCI {}, guest {}, host {} (NAT)",
        n.name,
        devices.join(", "),
        c.guest,
        c.host
    );
    for f in &c.forwards {
        let p = match f.protocol {
            nat::Protocol::Tcp => "tcp",
            nat::Protocol::Udp => "udp",
        };
        text.push_str(&format!(
            "; {p} {}:{} to port {}",
            f.bind, f.port, f.guest_port
        ));
    }
    match c.dns {
        Some(d) => text.push_str(&format!("; name server {d}")),
        None => text.push_str("; no name server"),
    }
    text
}

/// The NAT's settings of a network of `emio.toml`.
pub fn nat_config(network: &Network) -> Result<nat::Config, String> {
    let address = |key: &str, v: &str| {
        v.parse::<std::net::Ipv4Addr>()
            .map_err(|_| format!("{key} {v:?} is not an IPv4 address"))
    };
    let guest = address("guest", &network.guest)?;
    let host = address("host", &network.host)?;
    if guest == host {
        return Err("guest and host are the same address".into());
    }
    let forwards = network
        .forward
        .iter()
        .map(|f| nat::Forward::parse(f))
        .collect::<Result<Vec<_>, _>>()?;
    let dns = match &network.dns {
        Some(d) => Some(
            d.parse::<std::net::SocketAddrV4>()
                .or_else(|_| address("dns", d).map(|a| std::net::SocketAddrV4::new(a, 53)))
                .map_err(|_| format!("dns {d:?} is not an IPv4 address with or without a port"))?,
        ),
        None => nat::host_name_server(),
    };
    let mtu = network.mtu.unwrap_or(1500);
    if !(68..=ctci::MAX_PACKET as u16).contains(&mtu) {
        return Err(format!("mtu {mtu} is not 68 to {}", ctci::MAX_PACKET));
    }
    Ok(nat::Config {
        guest,
        host,
        forwards,
        dns,
        mtu: usize::from(mtu),
    })
}

/// The CTCI devices of `emio.toml`, each network's sharing one interface
/// whose host side is the network's NAT.
fn ctci_devices(
    emio: &Emio,
    backends: &BTreeMap<u16, Backend>,
    machine: &Machine,
    reports: &Sender<Input>,
) -> Result<(BTreeMap<u16, Ctci>, Vec<NetworkUp>), String> {
    let mut by_network: BTreeMap<&str, Vec<u16>> = BTreeMap::new();
    for (&n, b) in backends {
        if let Backend::Ctci { network } = b {
            by_network.entry(network.as_str()).or_default().push(n);
        }
    }
    let mut devices = BTreeMap::new();
    let mut up = Vec::new();
    for (name, numbers) in by_network {
        let network = emio.network.get(name).ok_or_else(|| {
            format!(
                "emio.toml: device {:03X}: network {name:?} is not in [network]",
                numbers[0]
            )
        })?;
        let at = format!("emio.toml: network {name:?}");
        let config = nat_config(network).map_err(|e| format!("{at}: {e}"))?;
        let io = machine.io().clone();
        let interface = ctci::Interface::new(
            Arc::new(move || io.signal()),
            Some(notice(reports.clone(), NOTICE_EVERY)),
        );
        let link: Arc<dyn nat::Link> = interface.clone();
        let (nat, refused) = Nat::start(config.clone(), link).map_err(|e| format!("{at}: {e}"))?;
        interface.connect(nat.port());
        for &n in &numbers {
            devices.insert(n, interface.device(n));
        }
        up.push(NetworkUp {
            name: name.to_string(),
            devices: numbers,
            config,
            refused,
            nat,
        });
    }
    Ok((devices, up))
}

/// The CTCT pairs of `emio.toml` (D76), by device number: both
/// addresses of a pair, the even one and the odd one after it, are `ctct`.
/// Each address connects, or listens, through its own endpoint, and reads
/// in blocks of its own `bufsize`; what happens to its connection is told
/// to the operator (FE0217I, FE0218W) through `reports`.
fn ctct_devices(
    backends: &BTreeMap<u16, Backend>,
    machine: &Machine,
    reports: &Sender<Input>,
) -> Result<BTreeMap<u16, Ctct>, String> {
    let mut devices = BTreeMap::new();
    for (&n, b) in backends {
        let Backend::Ctct { .. } = b else {
            continue;
        };
        let other = n ^ 1;
        if !matches!(backends.get(&other), Some(Backend::Ctct { .. })) {
            return Err(format!(
                "emio.toml: device {n:03X}: backend ctct, but device {other:03X}, the other \
                 address of its pair, is not ctct"
            ));
        }
        if n & 1 == 1 {
            continue;
        }
        let mut ends = Vec::new();
        let mut sizes = [ctct::DEFAULT_BUFSIZE; 2];
        for number in [n, other] {
            let Some(Backend::Ctct {
                lport,
                rhost,
                rport,
                bufsize,
                bind,
            }) = backends.get(&number)
            else {
                unreachable!("checked");
            };
            let at = format!("emio.toml: device {number:03X}");
            let size = bufsize.map_or(ctct::DEFAULT_BUFSIZE, |b| b as usize);
            if !(1..=ctct::MAX_BUFSIZE).contains(&size) {
                return Err(format!(
                    "{at}: bufsize {size} is not 1 to {}",
                    ctct::MAX_BUFSIZE
                ));
            }
            sizes[usize::from(number & 1)] = size;
            if *lport == 0 || *rport == 0 {
                return Err(format!("{at}: lport and rport are 1 to 65535"));
            }
            let bind: std::net::IpAddr = bind
                .parse()
                .map_err(|_| format!("{at}: bind {bind:?} is not an IP address"))?;
            let partner = std::net::ToSocketAddrs::to_socket_addrs(&(rhost.as_str(), *rport))
                .map_err(|e| format!("{at}: rhost {rhost:?}: {e}"))?
                .find(|a| a.is_ipv4() == bind.is_ipv4())
                .ok_or_else(|| format!("{at}: rhost {rhost:?}: no address like bind {bind}"))?;
            ends.push((
                number,
                ferrite_host::ctct::Endpoint {
                    bind,
                    lport: *lport,
                    partner,
                },
            ));
        }
        let io = machine.io().clone();
        let pair = ctct::Pair::new(
            sizes,
            Arc::new(move || io.signal()),
            Some(notice(reports.clone(), NOTICE_EVERY)),
        );
        for (number, endpoint) in ends {
            let to = reports.clone();
            ferrite_host::ctct::start(endpoint, Arc::clone(&pair), number & 1 == 1, move |note| {
                let _ = to.send(Input::Connection {
                    device: number,
                    text: note.text(&endpoint),
                    warning: note.warning(),
                });
            });
            devices.insert(number, pair.device(number));
        }
    }
    Ok(devices)
}

/// The settings of the 3287 `device` on a 3274 of the type `unit`, by
/// its hardware in `cpc.toml` (D66): the buffer size of the
/// 3274's table (GA23-0061-2 pp. 1-19, 1-20, 2-51; 3564 not on a B
/// unit), the maximum print line (at most 132, p. 2-20) and the lines of
/// a form (at most 99, p. 2-24). Defaults: 1920, 132, 66.
pub fn printer_settings(
    device: u16,
    unit: DisplayUnit,
    hardware: Option<&DeviceHardware>,
) -> Result<ibm3287::Settings, String> {
    let mut s = ibm3287::Settings::default();
    let Some(h) = hardware else {
        return Ok(s);
    };
    let at = format!("cpc.toml: device {device:03X}");
    if h.terminal_control.is_some() || h.switched.is_some() {
        return Err(format!(
            "{at}: terminal_control and switched are settings of a 2703 line, not of a 3287"
        ));
    }
    if h.model.is_some() {
        return Err(format!(
            "{at}: model is a setting of a 3340 or a 3344, not of a 3287"
        ));
    }
    if h.ucs.is_some() {
        return Err(format!("{at}: ucs is a setting of a 1403, not of a 3287"));
    }
    if let Some(b) = h.buffer {
        if ibm3287::sizes(b).is_none() {
            return Err(format!(
                "{at}: buffer {b} is not a buffer size of the 3287 (960, 1920, 2560, 3440, 3564)"
            ));
        }
        if b == 3564 && unit == DisplayUnit::B {
            return Err(format!(
                "{at}: buffer 3564 needs a 3274 A, C or D unit, not a B unit"
            ));
        }
        s.buffer = b;
    }
    if let Some(p) = h.print_line {
        if !(1..=132).contains(&p) {
            return Err(format!("{at}: print_line {p} is not 1 to 132"));
        }
        s.print_line = p;
    }
    if let Some(f) = h.form_lines {
        if !(1..=99).contains(&f) {
            return Err(format!("{at}: form_lines {f} is not 1 to 99"));
        }
        s.form_lines = f;
    }
    Ok(s)
}

/// The terminal control of the 2703 line `device` and whether its data
/// set is switched, by its hardware in `cpc.toml` (D69): the
/// terminal control is required; the line is switched unless
/// `switched = false`.
pub fn line_hardware(
    device: u16,
    hardware: Option<&DeviceHardware>,
) -> Result<(TerminalControl, bool), String> {
    let at = format!("cpc.toml: device {device:03X}");
    let h = hardware.cloned().unwrap_or_default();
    if h.buffer.is_some() || h.print_line.is_some() || h.form_lines.is_some() {
        return Err(format!(
            "{at}: buffer, print_line and form_lines are settings of a 3287, not of a 2703 line"
        ));
    }
    if h.model.is_some() {
        return Err(format!(
            "{at}: model is a setting of a 3340 or a 3344, not of a 2703 line"
        ));
    }
    if h.ucs.is_some() {
        return Err(format!(
            "{at}: ucs is a setting of a 1403, not of a 2703 line"
        ));
    }
    let control = h.terminal_control.ok_or_else(|| {
        format!("{at}: a 2703 line needs its terminal_control (twx, ibm1 or bsc)")
    })?;
    Ok((control, h.switched.unwrap_or(true)))
}

/// The model of the 3203 `device` on a control unit of the type
/// `control_unit`, the model 5 without `MODEL=`; or why it is not modelled.
fn model_of_3203(
    device: &iocp::Device,
    control_unit: Option<&str>,
) -> Result<ibm3211::Model, String> {
    let model = match device.model.as_deref() {
        Some("4") => ibm3211::Model::Ibm3203M4,
        None | Some("" | "5") => ibm3211::Model::Ibm3203M5,
        Some(model) => {
            return Err(format!(
                "MODEL={model} of the 3203 is not modelled, only 4 and 5"
            ));
        }
    };
    match control_unit {
        Some("3203") => Ok(model),
        cu => Err(format!(
            "the 3203 attaches to a control unit 3203, not to a {}",
            cu.unwrap_or("control unit of no type")
        )),
    }
}

/// Whether the 1403 `device` has the universal-character-set feature, by
/// its hardware in `cpc.toml` (D193): `ucs = true`; without it, or with
/// `ucs = false`, the 1403 is the N1 without the feature.
pub fn ucs_feature(device: u16, hardware: Option<&DeviceHardware>) -> Result<bool, String> {
    let at = format!("cpc.toml: device {device:03X}");
    let h = hardware.cloned().unwrap_or_default();
    if h.terminal_control.is_some() || h.switched.is_some() {
        return Err(format!(
            "{at}: terminal_control and switched are settings of a 2703 line, not of a 1403"
        ));
    }
    if h.buffer.is_some() || h.print_line.is_some() || h.form_lines.is_some() {
        return Err(format!(
            "{at}: buffer, print_line and form_lines are settings of a 3287, not of a 1403"
        ));
    }
    if h.model.is_some() {
        return Err(format!(
            "{at}: model is a setting of a 3340 or a 3344, not of a 1403"
        ));
    }
    Ok(h.ucs.unwrap_or(false))
}

/// The name of a terminal control in `cpc.toml`.
fn control_name(c: TerminalControl) -> &'static str {
    match c {
        TerminalControl::Twx => "twx",
        TerminalControl::Ibm1 => "ibm1",
        TerminalControl::Bsc => "bsc",
    }
}

/// Checks that the lines of a 2703 line set have one terminal control
/// (GA27-2703-2 pp. 9, 12-13): a start/stop line set is an aligned group
/// of eight addresses, a synchronous one of four, so that an aligned
/// group of eight has one terminal control (two BSC sets have the same).
pub fn line_sets(lines: &BTreeMap<u16, TerminalControl>) -> Result<(), String> {
    // The aligned groups of eight, by their first address: the line that
    // claimed each, and its terminal control.
    let mut groups: BTreeMap<u16, (u16, TerminalControl)> = BTreeMap::new();
    for (&n, &c) in lines {
        let (other, oc) = *groups.entry(n & !7).or_insert((n, c));
        if oc != c {
            return Err(format!(
                "cpc.toml: devices {other:03X} and {n:03X}: {} and {}, but the lines of a \
                 2703 line set have one terminal control (eight start/stop or four BSC lines)",
                control_name(oc),
                control_name(c)
            ));
        }
    }
    Ok(())
}

/// The key `^X` of `break_key`: the control character, `^@` to `^_`.
pub fn control_key(key: &str) -> Option<u8> {
    match key.as_bytes() {
        [b'^', c @ b'@'..=b'_'] => Some(c & 0x1F),
        [b'^', c @ b'a'..=b'z'] => Some(c & 0x1F),
        _ => None,
    }
}

/// The 2703 lines of a CPC by device number, with their terminal
/// controls.
type Lines = BTreeMap<u16, (Arc<Line>, ibm2703::TerminalControl)>;

/// The features of a 2703 control unit that are modelled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features2703 {
    /// The 2741 Break feature of IBM Terminal Control Type I.
    pub break_2741: bool,
    /// The Autocall feature: Dial on the switched BSC lines.
    pub autocall: bool,
}

/// The features of the 2703 control unit `cu`, by its hardware in
/// `cpc.toml`: `2741-break`, `autocall`; Type I Terminal Interrupt is
/// not modelled, as no test bed is configured with it and nothing at
/// hand settles its ending (GA27-2703 p. 46; D172).
pub fn features_2703(
    cu: u16,
    hardware: Option<&ControlUnitHardware>,
) -> Result<Features2703, String> {
    let mut features = Features2703::default();
    let Some(h) = hardware else {
        return Ok(features);
    };
    let at = format!("cpc.toml: control unit {cu:03X}");
    if let Some(m) = &h.model {
        return Err(format!(
            "{at}: model {m}: the 2703 has no model that is modelled"
        ));
    }
    for f in &h.features {
        match f.as_str() {
            "2741-break" => features.break_2741 = true,
            "autocall" => features.autocall = true,
            "terminal-interrupt" => {
                return Err(format!(
                    "{at}: terminal-interrupt, the 2703's Type I Terminal Interrupt feature, is \
                     not modelled: no test bed is configured with it"
                ));
            }
            _ => {
                return Err(format!(
                    "{at}: {f} is not a feature of the 2703 (2741-break, autocall)"
                ));
            }
        }
    }
    Ok(features)
}

/// The 2741 of a `telnet-line` backend.
pub fn terminal_2741(
    at: &str,
    code: Option<Code2741>,
    element: Option<Element2741>,
    features: [Option<bool>; 3],
    aliases: Option<&BTreeMap<String, String>>,
) -> Result<ibm2741::Terminal, String> {
    let code = match code.unwrap_or(Code2741::Correspondence) {
        Code2741::Correspondence => ibm2741::Code::Correspondence,
        Code2741::Bcd => ibm2741::Code::Bcd,
        Code2741::Ebcd => ibm2741::Code::Ebcd,
    };
    let mut t = ibm2741::Terminal::new(code);
    match (element, code) {
        (None, _) => {}
        (Some(e), ibm2741::Code::Correspondence) => {
            t.element = match e {
                Element2741::Courier72 => ibm2741::Element::Courier72,
                Element2741::Manifold72 => ibm2741::Element::Manifold72,
            };
        }
        (Some(_), _) => {
            return Err(format!(
                "{at}: element is the print element of a correspondence 2741"
            ));
        }
    }
    let [receive, transmit, inhibit] = features;
    t.receive_interrupt = receive.unwrap_or(t.receive_interrupt);
    t.transmit_interrupt = transmit.unwrap_or(t.transmit_interrupt);
    t.print_inhibit = inhibit.unwrap_or(t.print_inhibit);
    for (typed, printed) in aliases.into_iter().flatten() {
        let one = |s: &str| {
            let mut chars = s.chars();
            chars.next().filter(|_| chars.next().is_none())
        };
        let (Some(typed), Some(printed)) = (one(typed), one(printed)) else {
            return Err(format!(
                "{at}: aliases {typed:?} = {printed:?}: one character for one character"
            ));
        };
        if !ibm2741::prints(code, t.element, printed) {
            return Err(format!(
                "{at}: aliases {typed:?} = {printed:?}: the print element has no {printed:?}"
            ));
        }
        t.aliases.retain(|(t, _)| *t != typed);
        t.aliases.push((typed, printed));
    }
    Ok(t)
}

/// The TCPNJE links, by device number, with what the end of the run has to
/// tell of them.
pub type NjeLinks = Vec<(u16, ferrite_host::tcpnje::Untold)>;

/// The lines of the 2703s, and what serves their other ends.
type ServedLines = (Lines, Vec<TelnetLines>, Vec<BscLine>, NjeLinks);

/// The 2703 lines of the IOCDS (D69), by device number, with
/// the telnet groups of their terminals and the other ends of the BSC
/// lines. The far stations of the lines whose other end is NJE over TCP
/// (backend `tcpnje`, D78) are started here; what happens to their
/// connections is told to the operator (FE0217I, FE0218W) through
/// `reports`.
fn lines(
    iocds: &Iocds,
    dir: &CpcDirectory,
    backends: &BTreeMap<u16, Backend>,
    machine: &Machine,
    reports: &Sender<Input>,
) -> Result<ServedLines, String> {
    let mut controls = BTreeMap::new();
    let mut lines = BTreeMap::new();
    let io = machine.io().clone();
    let signal: ibm2703::Signal = Arc::new(move || io.signal());
    for d in iocds.devices.iter().filter(|d| d.unit == "2703") {
        let (control, switched) = line_hardware(d.number, dir.cpc.device(d.number)?)?;
        controls.insert(d.number, control);
        let features = match d.control_units.first() {
            Some(&cu) => features_2703(cu, dir.cpc.control_unit(cu)?)?,
            None => Features2703::default(),
        };
        let device_control = match control {
            TerminalControl::Twx => ibm2703::TerminalControl::Twx,
            TerminalControl::Ibm1 => ibm2703::TerminalControl::Ibm1 {
                break_feature: features.break_2741,
            },
            TerminalControl::Bsc => ibm2703::TerminalControl::Bsc {
                autocall: features.autocall,
            },
        };
        // The real-time mode takes no device times (D38).
        let line = Line::new(switched, Pace::Host, signal.clone());
        lines.insert(d.number, (line, device_control));
    }
    line_sets(&controls)?;
    let mut bsc_lines = Vec::new();
    let mut nje_links = Vec::new();
    for (&n, b) in backends {
        let Backend::BscLine {
            port,
            bind,
            connect,
        } = b
        else {
            continue;
        };
        let at = format!("emio.toml: device {n:03X}");
        let Some((line, control)) = lines.get(&n) else {
            return Err(format!(
                "{at}: backend bsc-line, but no 2703 line of the IOCDS"
            ));
        };
        let ibm2703::TerminalControl::Bsc { autocall } = *control else {
            return Err(format!(
                "{at}: backend bsc-line, but the line's terminal control is not bsc (a \
                 start/stop line's terminal is telnet-line)"
            ));
        };
        let switched = line_hardware(n, dir.cpc.device(n)?)?.1;
        if switched && connect.is_some() {
            return Err(format!(
                "{at}: connect is for a leased line (switched = false); a switched line calls \
                 by Dial, with the control unit's feature autocall"
            ));
        }
        let dial = switched && autocall;
        if port.is_none() && connect.is_none() && !dial {
            return Err(format!(
                "{at}: a bsc-line takes calls on a port, calls its other end (connect, a leased \
                 line), or makes its Dials' calls (a switched line with autocall)"
            ));
        }
        bsc_lines.push(BscLine {
            device: n,
            line: Arc::clone(line),
            listen: port.map(|p| (bind.clone(), p)),
            connect: connect.clone(),
            dial,
        });
    }
    for (&n, b) in backends {
        let Backend::Tcpnje {
            lnode,
            rnode,
            lport,
            rhost,
            rport,
            bind,
        } = b
        else {
            continue;
        };
        let at = format!("emio.toml: device {n:03X}");
        let Some((line, control)) = lines.get(&n) else {
            return Err(format!(
                "{at}: backend tcpnje, but no 2703 line of the IOCDS"
            ));
        };
        if !matches!(control, ibm2703::TerminalControl::Bsc { .. }) {
            return Err(format!(
                "{at}: backend tcpnje, but the line's terminal control is not bsc"
            ));
        }
        if line_hardware(n, dir.cpc.device(n)?)?.1 {
            return Err(format!(
                "{at}: tcpnje is the far station of a leased line (switched = false)"
            ));
        }
        let name = |key: &str, v: &str| {
            ferrite_host::tcpnje::wire::node(v).ok_or_else(|| {
                format!("{at}: {key} {v:?} is not a node name (1 to 8 letters, digits, @, #, $)")
            })
        };
        let (lnode, rnode) = (name("lnode", lnode)?, name("rnode", rnode)?);
        if *lport == 0 || *rport == 0 {
            return Err(format!("{at}: lport and rport are 1 to 65535"));
        }
        let bind: std::net::IpAddr = bind
            .parse()
            .map_err(|_| format!("{at}: bind {bind:?} is not an IP address"))?;
        let partner = std::net::ToSocketAddrs::to_socket_addrs(&(rhost.as_str(), *rport))
            .map_err(|e| format!("{at}: rhost {rhost:?}: {e}"))?
            .find(|a| a.is_ipv4())
            .ok_or_else(|| format!("{at}: rhost {rhost:?}: no IPv4 address"))?;
        let endpoint = ferrite_host::tcpnje::Endpoint {
            bind,
            lport: *lport,
            partner,
            lnode,
            rnode,
        };
        let to = reports.clone();
        let stopped = machine.configuration().all_stopped();
        let untold =
            ferrite_host::tcpnje::serve(Arc::clone(line), endpoint, stopped, move |note| {
                let _ = to.send(Input::Connection {
                    device: n,
                    text: note.text(&endpoint),
                    warning: note.warning(),
                });
            });
        nje_links.push((n, untold));
    }
    let mut telnet = Vec::new();
    for (&n, b) in backends {
        let Backend::TelnetLine {
            port,
            bind,
            eol,
            parity,
            answerback,
            skip,
            break_key,
            code,
            element,
            receive_interrupt,
            transmit_interrupt,
            print_inhibit,
            aliases,
        } = b
        else {
            continue;
        };
        let at = format!("emio.toml: device {n:03X}");
        let Some((line, control)) = lines.get(&n) else {
            return Err(format!(
                "{at}: backend telnet-line, but no 2703 line of the IOCDS"
            ));
        };
        let break_key = match break_key {
            Some(k) => Some(control_key(k).ok_or_else(|| {
                format!("{at}: break_key {k:?} is not a control key, ^@ to ^_ (such as ^C)")
            })?),
            None => None,
        };
        let twx_keys = eol.is_some() || parity.is_some() || answerback.is_some() || skip.is_some();
        let skip = skip
            .iter()
            .flatten()
            .map(|b| {
                (b.len() == 2)
                    .then(|| u8::from_str_radix(b, 16).ok())
                    .flatten()
                    .ok_or_else(|| {
                        format!("{at}: skip {b:?} is not a byte in hexadecimal, such as \"DF\"")
                    })
            })
            .collect::<Result<Vec<u8>, String>>()?;
        let keys_2741 = code.is_some()
            || element.is_some()
            || receive_interrupt.is_some()
            || transmit_interrupt.is_some()
            || print_inhibit.is_some()
            || aliases.is_some();
        let station = match control {
            ibm2703::TerminalControl::Twx => {
                if keys_2741 {
                    return Err(format!(
                        "{at}: code, element, receive_interrupt, transmit_interrupt, \
                         print_inhibit and aliases are settings of a 2741, not of a TWX line"
                    ));
                }
                Station::Teletype(Terminal {
                    eol: match eol.unwrap_or_default() {
                        LineEnd::Xoff => teletype::Eol::Xoff,
                        LineEnd::Cr => teletype::Eol::Cr,
                        LineEnd::CrXoff => teletype::Eol::CrXoff,
                    },
                    parity: match parity.unwrap_or_default() {
                        EighthBit::Mark => teletype::Parity::Mark,
                        EighthBit::Space => teletype::Parity::Space,
                        EighthBit::Even => teletype::Parity::Even,
                        EighthBit::Odd => teletype::Parity::Odd,
                    },
                    answerback: answerback.clone(),
                    break_key,
                    skip,
                })
            }
            ibm2703::TerminalControl::Ibm1 { .. } => {
                if twx_keys {
                    return Err(format!(
                        "{at}: eol, parity, answerback and skip are settings of a TWX line, \
                         not of a 2741"
                    ));
                }
                let mut t = terminal_2741(
                    &at,
                    *code,
                    *element,
                    [*receive_interrupt, *transmit_interrupt, *print_inhibit],
                    aliases.as_ref(),
                )?;
                t.break_key = break_key;
                Station::Ibm2741(t)
            }
            ibm2703::TerminalControl::Bsc { .. } => {
                return Err(format!(
                    "{at}: backend telnet-line, but the line is a BSC line (its other end is \
                     bsc-line or tcpnje)"
                ));
            }
        };
        telnet.push((bind.clone(), *port, (n, Arc::clone(line), station)));
    }
    listen::group_telnet_lines(telnet.iter_mut().map(|(bind, port, _)| (bind, *port)));
    let mut groups: BTreeMap<(String, u16), TelnetLines> = BTreeMap::new();
    for (bind, port, line) in telnet {
        groups
            .entry((bind.clone(), port))
            .or_insert_with(|| TelnetLines {
                bind,
                port,
                lines: Vec::new(),
            })
            .lines
            .push(line);
    }
    Ok((lines, groups.into_values().collect(), bsc_lines, nje_links))
}

/// 32 bytes of the host's randomness, from `/dev/urandom`, or where it
/// cannot be read from [`hash_seed`]: the seed of the wrapping keys of
/// the message-security-assist extension 3 (D110).
pub fn host_seed() -> [u8; 32] {
    use std::io::Read;
    let mut seed = [0u8; 32];
    match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut seed)) {
        Ok(()) => seed,
        Err(_) => hash_seed(),
    }
}

/// 32 bytes from the standard library's random hash keys, which it takes
/// from the system and makes new for each set: four hashes of the part's
/// number with one set of keys.
pub fn hash_seed() -> [u8; 32] {
    use std::hash::{BuildHasher, Hasher};
    let keys = std::collections::hash_map::RandomState::new();
    let mut seed = [0u8; 32];
    for (i, part) in seed.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let mut h = keys.build_hasher();
        h.write_usize(i);
        *part = h.finish().to_be_bytes();
    }
    seed
}

/// The model of the 3340 or the 3344 `number` (D207 Q10): `model` of its
/// `[device."nnn"]` in cpc.toml, which alone names the 70F and the B2F,
/// IOCP's MODEL= being one or two characters (GC24-3964-3 p. 2-13), or
/// else IODEVICE's MODEL= (`iocp`). With both, MODEL= is `model` or its
/// first two characters: the IOCP does not validate it (p. 2-13).
fn dasd_model<'a>(
    number: u16,
    unit: &str,
    iocp: &'a str,
    hardware: Option<&DeviceHardware>,
) -> Result<&'a str, String> {
    let at = format!("cpc.toml: device {number:03X}");
    let Some(h) = hardware else {
        return Ok(iocp);
    };
    if h.terminal_control.is_some()
        || h.switched.is_some()
        || h.buffer.is_some()
        || h.print_line.is_some()
        || h.form_lines.is_some()
        || h.ucs.is_some()
    {
        return Err(format!(
            "{at}: a {unit} takes only model, not the settings of a 3287, a 2703 line or a 1403"
        ));
    }
    let Some(m) = h.model.as_deref() else {
        return Ok(iocp);
    };
    let models: &[&'static str] = if unit == "3344" {
        &["B2", "B2F"]
    } else {
        &["35", "70", "70F"]
    };
    let Some(&chosen) = models.iter().find(|x| x.eq_ignore_ascii_case(m)) else {
        return Err(format!(
            "{at}: model {m:?} is not a {unit}'s: {}",
            models.join(", ")
        ));
    };
    let short = &chosen[..2];
    if !iocp.is_empty() && !iocp.eq_ignore_ascii_case(chosen) && !iocp.eq_ignore_ascii_case(short) {
        let allowed = if short == chosen {
            chosen.to_string()
        } else {
            format!("{chosen} or {short}")
        };
        return Err(format!(
            "{at}: model {chosen} and IODEVICE's MODEL={iocp} disagree (MODEL={allowed})"
        ));
    }
    Ok(chosen)
}

/// The refusal of a 3344 at unit address `unit`, a 3340's (D207): the
/// unit address's bits 2-7 name the logical device, bits 0-1 the storage
/// director (GA26-1619-4 p. 16), and GA26-1661-9 Fig. A-3 places the
/// 3344s on strings 0 and 2 only. Names the 3344s' primary addresses of the
/// string, for an IOCP written by hand.
fn not_a_3344_address(number: u16, unit: u8) -> String {
    let base = unit & 0xC0;
    let logical = unit & 0x3F;
    let string = (logical >> 3) & 3;
    let hint = match string {
        0 => format!(
            "its 3344s have the primary addresses {:02X}-{:02X}",
            base | 0x02,
            base | 0x07
        ),
        2 => format!(
            "its 3344s have the primary addresses {:02X}, {:02X} and {:02X}-{:02X}",
            base | 0x10,
            base | 0x11,
            base | 0x14,
            base | 0x17
        ),
        _ => "it has no 3344s, only strings 0 and 2 do".to_string(),
    };
    format!(
        "device {number:03X}: unit address {unit:02X} is a 3340's on string {string}, not a 3344's: \
         {hint} (GA26-1661-9 Fig. A-3)"
    )
}

/// The version of Ferrite, as an IOCDS's header and the IOCP's reports
/// name it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether `slot` can name an IOCDS slot: letters and digits, as `A0`.
pub fn slot_name(slot: &str) -> Result<&str, String> {
    if ferrite_se::config::slot_name(slot) {
        Ok(slot)
    } else {
        Err(format!(
            "IOCDS slot {slot:?}: a slot is named with 1 to 8 letters and digits, as A0"
        ))
    }
}

/// A refusal of a slot's IOCDS that cannot be used, as a message (D223
/// Q6): FE0118E for a hand edit, FE0119E for one unreadable or of a newer
/// format.
pub fn unusable(slot: &str, why: &slot_iocds::Unusable) -> String {
    let n = match why {
        slot_iocds::Unusable::Edited { .. } => number::IOCDS_EDITED,
        _ => number::IOCDS_UNREADABLE,
    };
    Message::error(n, format!("IOCDS {slot} not used: {why}")).to_string()
}

/// The IOCDS of `slot` for the power-on reset, as `ferrite run` takes it
/// (D223 Q6), and the messages of its build, if built.
/// - Stored, and its source the one it was built from: used.
/// - Stored without its source: used, with FE0120I.
/// - Missing, without a header (written by beta.3 or before), or older than its
///   source: built first (IOCP's messages and FE0116I), and used even if
///   it cannot be written (FE0117W).
/// - Edited by hand, of a newer format or unreadable: refused.
pub fn slot_for_power_on(dir: &CpcDirectory, slot: &str) -> Result<(Iocds, Vec<Message>), String> {
    let slot = slot_name(slot)?;
    let stored = dir.read_slot_file(slot, "iocds")?;
    let source = dir.read_slot_file(slot, "iocp")?;
    let why = match slot_iocds::examine(stored.as_deref(), source.as_deref().map(str::as_bytes)) {
        Slot::Built {
            stored,
            source: Source::Current,
        } => return Ok((stored.iocds, Vec::new())),
        Slot::Built {
            stored,
            source: Source::Missing,
        } => {
            let note = no_source(slot, &stored);
            return Ok((stored.iocds, vec![note]));
        }
        Slot::Unusable(why) => return Err(unusable(slot, &why)),
        Slot::Empty { unheaded: false } => "there was none".to_string(),
        Slot::Empty { unheaded: true } => {
            "the one there has no header (written by beta.3 or before)".to_string()
        }
        Slot::Built {
            stored,
            source: Source::Changed,
        } => format!(
            "{slot}.iocp has changed since the build at {} (its checksum was {})",
            stored.generated.at, stored.generated.source
        ),
    };
    let build = slot_iocds::build(dir, slot, VERSION, slot_iocds::now())?;
    let Some(iocds) = build.iocds else {
        let text: Vec<String> = build.messages.iter().map(ToString::to_string).collect();
        return Err(format!("IOCDS {slot} has errors:\n{}", text.join("\n")));
    };
    let mut notes: Vec<Message> = build
        .messages
        .iter()
        .map(|m| {
            let severity = match m.severity {
                Severity::Warning => message::Severity::Warning,
                Severity::Error => message::Severity::Error,
            };
            Message::new(number::IOCP, severity, m.to_string())
        })
        .collect();
    notes.push(Message::info(
        number::IOCDS_BUILT,
        format!("IOCDS {slot} built from {slot}.iocp: {why}"),
    ));
    if let Some(e) = build.unwritten {
        notes.push(Message::warning(
            number::IOCDS_NOT_WRITTEN,
            format!(
                "IOCDS {slot} or its report not written ({e}): the power-on reset uses the \
                 IOCDS as built"
            ),
        ));
    }
    Ok((iocds, notes))
}

/// FE0120I: the slot's IOCDS is used without its source.
fn no_source(slot: &str, stored: &slot_iocds::Stored) -> Message {
    Message::info(
        number::IOCDS_NO_SOURCE,
        format!(
            "IOCDS {slot}: there is no source {slot}.iocp; the IOCDS built at {} is used",
            stored.generated.at
        ),
    )
}

/// The IOCDS of `slot` as it is built, for the CPC process of the SE
/// (`ferrite cpc --as-built`, D242 Q4): the SE builds a slot before the
/// power-on reset where it has to, and says a changed source (FE0813W),
/// so this never builds nor writes a slot. One whose source changed is
/// used as built; one without its source too (FE0120I); an empty slot
/// and an IOCDS that cannot be used are refused.
pub fn slot_as_built(dir: &CpcDirectory, slot: &str) -> Result<(Iocds, Vec<Message>), String> {
    let slot = slot_name(slot)?;
    let stored = dir.read_slot_file(slot, "iocds")?;
    let source = dir.read_slot_file(slot, "iocp")?;
    match slot_iocds::examine(stored.as_deref(), source.as_deref().map(str::as_bytes)) {
        Slot::Built {
            stored,
            source: Source::Missing,
        } => {
            let note = no_source(slot, &stored);
            Ok((stored.iocds, vec![note]))
        }
        Slot::Built { stored, .. } => Ok((stored.iocds, Vec::new())),
        Slot::Unusable(why) => Err(unusable(slot, &why)),
        Slot::Empty { unheaded } => Err(format!(
            "IOCDS {slot} is empty{}: as built, the CPC process takes the IOCDS as it is and \
             builds none (its SE builds it)",
            if unheaded {
                " (the file there has no header, written by beta.3 or before)"
            } else {
                ""
            }
        )),
    }
}

/// The IOCDS a power-on reset takes: the reset profile's slot or the one
/// named (`--iocds`, D229 step 3c), built first where `ferrite run` builds
/// it (D223 Q6) or as built (`--as-built`, D242 Q4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotChoice {
    /// The slot instead of the reset profile's, if one is named.
    pub slot: Option<String>,
    /// The slot's IOCDS as built, never built nor written
    /// ([`slot_as_built`]), as the SE's CPC process takes it.
    pub as_built: bool,
}

/// The operator's message for what a device reports by itself: a client's
/// size, a medium, a disk's writes, a drive's display, a connection; the
/// request again if it is none of them. One text for `ferrite run` and
/// the control interface's events (D224).
pub fn device_message(request: Request) -> Result<Message, Request> {
    Ok(match request {
        Request::ClientSize {
            device,
            client,
            display,
        } => client_size(device, client, display),
        Request::Unattributed { device, client } => unattributed(device, &client),
        Request::Unread { device, client } => unread(device, client.as_deref()),
        Request::DeckRefused { device, text } => {
            Message::warning(number::DECK_REFUSED, format!("{device:03X}: {text}"))
        }
        Request::Port { text } => Message::warning(number::PORT, text),
        Request::Punched { device, text, fate } => punched(device, &text, fate),
        // Once per facility, from whichever CPU is first.
        Request::Medium { device, failure } => medium(device, failure.as_ref()),
        Request::Packing { device, failure } => packing(device, &failure),
        Request::Unsynced { device, failure } => unsynced(device, &failure),
        Request::Notice { device, text } => {
            Message::warning(number::BAD_BLOCK, format!("device {device:03X}: {text}"))
        }
        Request::Writes {
            device,
            inhibited,
            text,
        } => {
            let text = format!("device {device:03X}: {text}");
            if inhibited {
                Message::warning(number::WRITES_INHIBITED, text)
            } else {
                Message::info(number::WRITES_ENABLED, text)
            }
        }
        Request::Display { device, text } => Message::info(
            number::DRIVE_DISPLAY,
            format!("device {device:03X} displays: {text}"),
        ),
        Request::Unloaded { device, file } => Message::info(
            number::TAPE_UNLOADED,
            format!("tape on {device:03X} unloaded by the system: {file}"),
        ),
        Request::Connection {
            device,
            text,
            warning,
        } => {
            let text = format!("device {device:03X}: {text}");
            if warning {
                Message::warning(number::CONNECTION_LOST, text)
            } else {
                Message::info(number::CONNECTION, text)
            }
        }
        other => return Err(other),
    })
}

/// How long the end of a run waits, at most, for the devices to send what
/// the program wrote over their connections.
pub const DRAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// The end of a run, and of the CPC's power (D224 Q7): the CPUs end; what
/// the devices keep of their media in storage goes to the media, and a
/// medium that cannot take it is reported (FE0505E); what the program
/// wrote to a connection goes to the partner, for at most [`DRAIN`]
/// together (D183); then the devices close their media, `closed` told of
/// each. Each message goes to `say` as it comes; whether a medium failed.
pub fn power_off(
    machine: &mut Machine,
    nje_links: &[(u16, ferrite_host::tcpnje::Untold)],
    punches: &[SocketPunch],
    up: bool,
    mut say: impl FnMut(Message),
    closed: impl FnMut(u16),
) -> bool {
    let mut failed = false;
    machine.stop();
    for p in punches {
        p.end(up);
    }
    for (device, e) in machine.io().flush_all() {
        say(Message::error(
            number::MEDIUM_FAILED,
            format!("{device:03X}: writing to its medium failed at the end: {e}; changes are lost"),
        ));
        failed = true;
    }
    let until = std::time::Instant::now() + DRAIN;
    for (device, unsent) in machine.io().drain_all(until) {
        say(Message::warning(
            number::UNSENT,
            format!(
                "{device:03X}: {unsent} bytes the program wrote were not sent to the partner within {} s at the end of the run; they are lost",
                DRAIN.as_secs()
            ),
        ));
    }
    for p in punches {
        for text in p.finish(until) {
            say(punched(p.device, &text, Fate::NotSent));
            failed = true;
        }
    }
    for (device, link) in nje_links {
        if let Some(text) = link.text() {
            say(Message::warning(
                number::CONNECTION_LOST,
                format!("device {device:03X}: {text}"),
            ));
        }
    }
    // The media close as the end of their use does (a compressed image's
    // option "opened" off): the run's threads still hold the devices, and
    // the process ends without dropping them.
    for (device, e) in machine.io().close_each(closed) {
        say(Message::error(
            number::MEDIUM_FAILED,
            format!("{device:03X}: closing its medium failed at the end: {e}"),
        ));
        failed = true;
    }
    failed
}

/// Whether an open deck of a punch may get more cards, before the run ends:
/// some CPU operates, an enabled wait included, or was stopped by the
/// operator, or does not answer. None comes from a CPU in the check-stop
/// state or in the load state, that of a load that failed, which only a
/// reset or another load ends.
pub fn deck_goes_on(on: &PoweredOn) -> bool {
    // Asked also while no deck is open: a first card can still come before
    // the CPUs end.
    if on.socket_punches.is_empty() {
        return false;
    }
    let held =
        |cpu: u16| on.stopped_by[usize::from(cpu)].is_some_and(ferrite_control::StoppedBy::held);
    on.machine
        .paused_within(std::time::Duration::from_secs(1), |cpus, _| {
            cpus.iter().any(|c| match c.state {
                RunState::Stopped => held(c.address),
                RunState::CheckStop | RunState::Load => false,
                RunState::Operating => !ferrite_cpc::disabled_wait(&c.psw),
            })
        })
        .unwrap_or(true)
}

/// Power-on reset: reads the IOCDS of the reset profile's slot, building
/// it first where `ferrite run` does (D223), and builds the machine with
/// its devices; what becomes of its CPUs goes to `reports`.
pub fn power_on_reset(
    dir: &CpcDirectory,
    reset: &str,
    reports: Sender<Input>,
) -> Result<PoweredOn, String> {
    power_on_reset_with(dir, reset, &SlotChoice::default(), reports)
}

/// Makes the directories in the CPC directory for the files that its
/// devices write, where one is not there: Git and some archives do not
/// keep an empty directory, and a CPC that has not run yet has
/// `printers/`, `punchcards/` and `images/<IMAGE>/dasd/` empty. Not one
/// above another, nor one outside the CPC directory.
fn directories_there(
    dir: &CpcDirectory,
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
) -> Result<(), String> {
    for d in &iocds.devices {
        let written = match backends.get(&d.number) {
            Some(Backend::PrintFile { path } | Backend::PunchFile { path, .. }) => path,
            Some(
                Backend::Ckd {
                    shadow: Some(shadow),
                    ..
                }
                | Backend::Fba {
                    shadow: Some(shadow),
                    ..
                },
            ) => shadow,
            _ => continue,
        };
        let within = Path::new(written)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        let at = dir.resolve(written);
        if let Some(at) = at.parent().filter(|_| within)
            && std::fs::symlink_metadata(at)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            && at.parent().is_some_and(Path::is_dir)
        {
            std::fs::create_dir(at).map_err(|e| format!("{}: {e}", at.display()))?;
        }
    }
    Ok(())
}

/// Refuses a CPC one of whose drives has a volume that is not there. For a
/// base outside the CPC directory it says what to do: that directory was
/// copied without the media library (D251 Q4).
fn volumes_there(
    dir: &CpcDirectory,
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
) -> Result<(), String> {
    for d in &iocds.devices {
        let (path, base) = match backends.get(&d.number) {
            Some(
                Backend::Ckd {
                    path,
                    shadow,
                    readonly,
                    ..
                }
                | Backend::Fba {
                    path,
                    shadow,
                    readonly,
                    ..
                },
            ) => (path, *readonly && shadow.is_some()),
            _ => continue,
        };
        let error = match std::fs::metadata(dir.resolve(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => e,
            _ => continue,
        };
        // From the CPC directory's full path, each `..` of `path` taken
        // off it, as no link can be followed where nothing is.
        let home = std::fs::canonicalize(&dir.path).unwrap_or_else(|_| dir.path.clone());
        let mut full = home.clone();
        for part in Path::new(path).components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    full.pop();
                }
                part => full.push(part),
            }
        }
        let what = format!(
            "device {:03X}: {}: {error}",
            d.number,
            ferrite_se::config::plain(&full).display()
        );
        return Err(if base && !full.starts_with(&home) {
            format!(
                "{what}. It is a base in the shared media library, outside the CPC directory: \
                 bring the library to that place too, or make the CPC with `ferrite cpc new \
                 --standalone`, which keeps its bases in the CPC directory"
            )
        } else {
            what
        });
    }
    Ok(())
}

/// [`power_on_reset`] with the IOCDS that `iocds` chooses: of another
/// slot than the reset profile's, where one is named (the SE's power-on
/// reset, D229 step 3c), and as built (the SE's CPC process, D242 Q4).
pub fn power_on_reset_with(
    dir: &CpcDirectory,
    reset: &str,
    iocds: &SlotChoice,
    reports: Sender<Input>,
) -> Result<PoweredOn, String> {
    let profile = dir.reset_profile(reset)?;
    let slot = iocds.slot.as_deref().unwrap_or(&profile.iocds);
    let (iocds, mut notes) = if iocds.as_built {
        slot_as_built(dir, slot)?
    } else {
        slot_for_power_on(dir, slot)?
    };

    // The facilities (D56): the standard ones, changed by `facilities`.
    let installed = ferrite_arch_s370::facilities_of_model(&dir.cpc.model, &dir.cpc.facilities)
        .map_err(|e| format!("cpc.toml: facilities: {e}"))?;
    let facilities = installed.set;
    // S/370 addresses 16 MiB of real storage, 64 MiB with extended real
    // addressing (GA22-7000-10, pp. 1-1, 1-2; SA22-7121-6, p. 7-18; D137).
    let mib = u64::from(dir.cpc.storage);
    let most = if ferrite_arch_s370::extended_real_addressing(&facilities) {
        64
    } else {
        16
    };
    if mib == 0 || mib > most {
        return Err(format!(
            "cpc.toml: storage must be 1 to {most} MiB for S/370 (64 MiB with \
             extended-real-addressing, 16 MiB without)"
        ));
    }
    let cpus = dir.cpc.cpus;
    if !(1..=ferrite_arch_s370::mp::MAX_CPUS).contains(&cpus) {
        return Err(format!(
            "cpc.toml: cpus must be 1 to {}",
            ferrite_arch_s370::mp::MAX_CPUS
        ));
    }
    let mem = MainStorage::new(mib << 20);
    let id = cpu_id(dir.cpc.cpu_id.as_deref())?;
    // A standard facility that `facilities` removes: the machine is
    // modelled without it (D137).
    for f in ferrite_arch_s370::S370_FACILITIES {
        if f.state == FacilityState::Standard && !facilities.contains(f.index) {
            notes.push(Message::info(
                number::FACILITY_REMOVED,
                format!("facility {} removed: the machine is without it", f.id),
            ));
        }
    }
    // An optional facility installed because one named requires it or
    // has it as a member, so that the configuration's facilities are all
    // seen.
    for (needed, by) in &installed.with {
        let member = ferrite_arch_s370::S370_FACILITIES
            .iter()
            .any(|f| f.id == *by && f.members.contains(needed));
        let how = if member { "includes" } else { "requires" };
        notes.push(Message::info(
            number::FACILITY_WITH,
            format!("facility {by} {how} {needed}: installed with it"),
        ));
    }
    // A member that is not modelled yet: the facility is installed
    // without it, and nobody takes it for whole.
    for (member, of) in &installed.missing {
        notes.push(Message::warning(
            number::FACILITY_MISSING,
            format!(
                "facility {of} includes {member}, which is not modelled yet: \
                 its instructions are operation exceptions"
            ),
        ));
    }
    // What of an installed facility is not done as its manual says, by
    // decision, so that nobody takes it for complete.
    for f in ferrite_arch_s370::S370_FACILITIES {
        if facilities.contains(f.index) && !f.limits.is_empty() {
            notes.push(Message::info(
                number::FACILITY_LIMITS,
                format!("facility {}: {}", f.id, f.limits),
            ));
        }
    }
    let notices = reports.clone();
    let mut machine = Machine::new(cpus, id, facilities, host_tod(), mem, reports);
    machine.connect_screen = connect_screen(dir)?;
    // The wrapping keys of the message-security-assist extension 3 from
    // the host's randomness, their first generation.
    machine.configuration().seed_wrapping_keys(host_seed());
    // X'75' on the host's sockets, with the facility tcpip.
    let tcpip = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .find(|f| f.id == "tcpip")
        .is_some_and(|f| facilities.contains(f.index));
    let bind = match &dir.cpc.tcpip.bind {
        Some(_) if !tcpip => {
            return Err("cpc.toml: [tcpip] bind, but the facility tcpip is not installed".into());
        }
        Some(a) => Some(
            a.parse::<std::net::Ipv4Addr>()
                .map_err(|_| format!("cpc.toml: [tcpip] bind: {a:?} is not an IPv4 address"))?,
        ),
        None => None,
    };
    if tcpip {
        machine
            .configuration()
            .set_tcpip(std::sync::Arc::new(ferrite_arch_s370::Tcpip::new(
                Box::new(ferrite_host::tcpip::Sockets::new(bind)),
            )));
    }
    // `sh` belongs to DIAGNOSE X'008'.
    let diag8 = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .find(|f| f.id == "diag8")
        .is_some_and(|f| facilities.contains(f.index));
    if dir.cpc.diag8.shell && !diag8 {
        return Err("cpc.toml: [diag8] shell, but the facility diag8 is not installed".into());
    }
    // FERRITE_TRACE_IO: the device numbers whose I/O is traced, such as
    // "010,150" (a diagnostic aid).
    if let Ok(list) = std::env::var("FERRITE_TRACE_IO") {
        let numbers: Vec<u16> = list
            .split(',')
            .filter_map(|n| u16::from_str_radix(n.trim(), 16).ok())
            .collect();
        let addresses = iocds
            .devices
            .iter()
            .filter(|d| numbers.contains(&d.number))
            // Its alternate addresses too (D211).
            .flat_map(|d| d.address.into_iter().chain(d.alternates.iter().copied()));
        machine.io().trace(addresses);
    }
    let mut registry = Registry::default();
    let mut media = BTreeMap::new();
    // The disks that write shadow files, for FE0110I (D133).
    let mut shadows: Vec<Shadowed> = Vec::new();
    let mut unattached: BTreeMap<u16, String> = BTreeMap::new();
    let mut not_modelled = BTreeSet::new();
    let mut mounted: BTreeMap<u16, ferrite_control::MediumState> = BTreeMap::new();
    let mut offloads = ByDevice::default();
    let mut faults = ByDevice::default();
    // The control units at run time, by CUNUMBR: a device's is
    // the one its primary address comes through (D198 Q3), made when the
    // first of its devices is attached; a device without a control unit
    // has one of its own.
    let mut controls: BTreeMap<u16, Arc<ferrite_ccw::ControlUnit>> = BTreeMap::new();
    let mut control_of = |d: &iocp::Device| match primary_control_unit(d, &iocds) {
        Some(n) => Arc::clone(
            controls
                .entry(n)
                .or_insert_with(|| ferrite_ccw::ControlUnit::new(Some(n))),
        ),
        None => ferrite_ccw::ControlUnit::new(None),
    };
    let mut socket_readers = Vec::new();
    let mut socket_punches = Vec::new();
    let mut console: Option<IntegratedConsole> = None;
    // The 3274 of a display: a D unit unless its hardware says B
    // ([`display_unit_of`]).
    let display_unit = |d: &iocp::Device| -> Result<DisplayUnit, String> {
        let Some(&cu) = d.control_units.first() else {
            return Ok(DisplayUnit::D);
        };
        let hardware = dir.cpc.control_unit(cu)?;
        if let Some(f) = hardware.and_then(|h| h.features.first()) {
            return Err(format!(
                "cpc.toml: control unit {cu:03X}: {f}: no feature of the 3274 is modelled"
            ));
        }
        display_unit_of(hardware.and_then(|h| h.model.as_deref()))
            .map_err(|e| format!("cpc.toml: control unit {cu:03X}: {e}"))
    };
    let backends = dir.emio.devices()?;
    // The drives to serve to other CPCs, if `cpc.toml` lists them (D274).
    let listed = match &dir.cpc.device_server {
        Some(server) => server
            .drives()
            .map_err(|e| format!("cpc.toml: [device-server] devices: {e}"))?,
        None => None,
    };
    // Before a print or punch file is made.
    volumes_there(dir, &iocds, &backends)?;
    directories_there(dir, &iocds, &backends)?;
    let mut ctcas = ctca_sides(&backends, &machine, &notices)?;
    let (mut ctcis, networks) = ctci_devices(&dir.emio, &backends, &machine, &notices)?;
    let mut ctcts = ctct_devices(&backends, &machine, &notices)?;
    let (mut lines, telnet_lines, bsc_lines, nje_links) =
        lines(&iocds, dir, &backends, &machine, &notices)?;
    // The UNIT of a device's control unit, the one of its primary address.
    let control = |d: &iocp::Device| {
        primary_control_unit(d, &iocds)
            .and_then(|n| iocds.control_units.iter().find(|c| c.number == n))
            .map(|c| c.unit.as_str())
    };
    // The 3830's model 1 and its drives (D233); the 3880's storage
    // directors: one disk storage option each, and the model's options and
    // features (D209).
    models_of_the_3830(&iocds, &dir.cpc)?;
    storage_directors(&iocds, &dir.cpc)?;
    // Their IDs, which the sense bytes of their drives report (D221).
    let director_ids = director_ids(&iocds)?;
    // The disks on more than one control unit (D198 Q1, Q6).
    several_control_units(&iocds, &dir.cpc)?;

    // The drives other CPCs may reach (D135), and the signal of this CPC's
    // I/O system for a drive of another CPC or of several interfaces
    // (D211). The drives keep it, so it does not keep the I/O system
    // that holds them: their images are closed with the machine.
    let servable = std::cell::RefCell::new(Vec::new());
    // The signal of this CPC's I/O system, for a drive of another CPC or
    // of several interfaces (D211), and for a control-unit end due (D217).
    let io_signal: shared::Signal = Arc::new(machine.io().signaller());
    // The storage directors of the control units, by number: the
    // inhibit-write state of the 3880's drives (D194 Q4), and the
    // contingent connection of the 3830's, the 3880's and the 2314's
    // (D217 Q1), whose control-unit end the I/O system learns of by its
    // signal; a 3880's with its ID (D221). A new power-on reset makes them
    // anew.
    let directors: std::cell::RefCell<BTreeMap<u16, Arc<Director>>> = Default::default();
    let director_of = |cu: u16| -> Arc<Director> {
        directors
            .borrow_mut()
            .entry(cu)
            .or_insert_with(|| {
                let director = Director::with_id(director_ids.get(&cu).copied().unwrap_or(0));
                let signal = Arc::clone(&io_signal);
                director.on_due(Arc::new(move |_| signal()));
                director
            })
            .clone()
    };
    // The path group IDs of the storage controls, by control unit (D212
    // Q2): those of their interfaces, shared by their drives. A new
    // power-on reset makes them anew, with no IDs.
    let path_group_ids: std::cell::RefCell<BTreeMap<u16, Arc<PathGroupIds>>> = Default::default();
    // How each interface of a disk reaches it (D198 Q5): the storage
    // director of its control unit, which keeps the path's group ID and
    // inhibits by its channel. Every disk of a control unit gets its
    // routes, so that the director's keys are its channels whatever the
    // disk's interfaces.
    let routes_of = |d: &iocp::Device| -> Vec<Route> {
        device_paths(d, &iocds)
            .into_iter()
            .map(|(cu, number, _)| Route {
                channel: Channel {
                    set: u16::from(d.set),
                    number,
                },
                ids: path_group_ids.borrow_mut().entry(cu).or_default().clone(),
                director: director_of(cu),
            })
            .collect()
    };
    // Whether a disk answers through more than one control unit (D198 Q1),
    // and the control units it answers through but its primary address's.
    let several = |d: &iocp::Device| {
        let primary = primary_control_unit(d, &iocds);
        device_paths(d, &iocds)
            .iter()
            .any(|&(cu, ..)| Some(cu) != primary)
    };
    let others = |d: &iocp::Device| -> BTreeSet<u16> {
        let primary = primary_control_unit(d, &iocds);
        device_paths(d, &iocds)
            .into_iter()
            .map(|(cu, ..)| cu)
            .filter(|&cu| Some(cu) != primary)
            .collect()
    };
    // FERRITE_DASD_USAGE: each disk reports its highest usage counts and
    // its offloads when it is closed (D195, a diagnostic aid).
    let report_usage = std::env::var_os("FERRITE_DASD_USAGE").is_some();
    // Channel set 1 and up without a CPU (cpus): their devices are
    // attached, and reachable once a CPU connects the set (D55).
    let mut without_cpu: BTreeMap<u8, Vec<u16>> = BTreeMap::new();
    // The files the disks attached so far open (D133, N57): a disk that
    // would open one that another writes, or write one another opens, is
    // refused with that device's number before its files are locked.
    let disks = std::cell::RefCell::new(DiskFiles::default());
    // The defective blocks of the FBA image files the 3370s write, by
    // their sidecar, shared by the 3370s that write parts of one file
    // (D199 A2).
    let block_files: std::cell::RefCell<BTreeMap<PathBuf, Arc<medium::BlockFile>>> =
        std::cell::RefCell::new(BTreeMap::new());
    // The plain images the FBA devices attached so far have, by their key
    // ([`DiskFiles::key`]): one open file with its lock for all devices on
    // parts of it (N57), as on Windows the lock holds against any other.
    let plain_images: std::cell::RefCell<BTreeMap<PathBuf, Arc<File>>> =
        std::cell::RefCell::new(BTreeMap::new());
    // The files that FBA devices write without shadow files: one that a
    // read-only device opens first is opened to be written all the same.
    let fba_written: BTreeSet<PathBuf> = iocds
        .devices
        .iter()
        .filter(|d| d.address.is_some())
        .filter_map(|d| match backends.get(&d.number) {
            Some(Backend::Fba {
                path,
                shadow: None,
                readonly: false,
                ..
            }) => Some(DiskFiles::key(&dir.resolve(path))),
            _ => None,
        })
        .collect();
    // The I/O addresses of the device numbers, for the disks written.
    let mut addresses = BTreeMap::new();
    for d in &iocds.devices {
        let Some(address) = d.address else {
            let why = "no S/370 path with a channel number";
            unattached.insert(d.number, why.into());
            notes.push(Message::warning(
                number::NO_PATH,
                format!("device {:03X}: {why}, not attached", d.number),
            ));
            continue;
        };
        addresses.insert(d.number, address);
        let set = u16::from(d.set);
        if iocds.path_sets(d).len() > 1 {
            notes.push(Message::warning(
                number::BOTH_SETS,
                format!(
                    "device {:03X}: paths in channel sets 0 and 1; attached in set 0 only",
                    d.number
                ),
            ));
        }
        if set >= cpus {
            without_cpu.entry(d.set).or_default().push(d.number);
        }
        let kind = match iocds.channel_type_in(d.set, (address >> 8) as u8) {
            Some(IocpType::BY) => ChannelType::ByteMultiplexer,
            _ => ChannelType::BlockMultiplexer,
        };
        let backend = backends.get(&d.number);
        let model = d.model.as_deref().unwrap_or("");
        // The 3340's data module and the 3344's model, by cpc.toml too
        // (D207 Q10).
        let model = match d.unit.as_str() {
            "3340" | "3344" => dasd_model(d.number, &d.unit, model, dir.cpc.device(d.number)?)?,
            _ => model,
        };
        // A disk: its geometry chosen by `pick` from the image's cylinders
        // (0 without an image), where the model depends on them (D131);
        // what of its shadow files is written, for FE0110I (D133).
        let shadowed = std::cell::RefCell::new(None);
        // The disk's usage counts for `offload` (D197), or why it has none.
        let usage_of: std::cell::RefCell<Option<Result<UsageCounts, String>>> =
            std::cell::RefCell::new(None);
        // Whether a unit check of the disk holds its control unit (D217
        // Q1), whose TEST I/O then asks the disk.
        let holds = std::cell::Cell::new(false);
        // The disk's faults for `fault` (D199 Q4), or why it has none.
        let faults_of: std::cell::RefCell<Option<Result<medium_faults::Faults, String>>> =
            std::cell::RefCell::new(None);
        // Why the base the drive's image reads was refused by its stamp
        // (D246 Q6): the drive is not attached (FE0819E).
        let refused: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        // The stamps its base directory does not take, the CPC directory
        // keeps (D246).
        let kept = stamp::kept_in(&dir.path);
        let stamp_check = |base: &Path, file: &File| match stamp::compare(base, file, Some(&kept)) {
            stamp::Compared::Refused(why) => {
                refused.replace(Some(why.clone()));
                Some(why)
            }
            stamp::Compared::NotRecorded | stamp::Compared::Taken => None,
        };
        let dasd = |pick: &dyn Fn(u32) -> Result<Geometry, String>| -> Result<Option<Box<dyn Device>>, String> {
            // fba-remote is the 3370's (D213 Q6).
            if let Some(Backend::FbaRemote { .. }) = backend {
                return Err(format!(
                    "device {:03X}: fba-remote is for a 3370; a {} of another CPC is ckd-remote",
                    d.number, d.unit
                ));
            }
            // A drive of another CPC, through its device server (D135).
            if let Some(Backend::CkdRemote { server, device }) = backend {
                let on = served_number(d.number, device.as_deref())?;
                let (remote, image) = remote_drive(server, on, d.number, &io_signal, &notices)
                    .map_err(|e| format!("device {:03X}: {server}: {e}", d.number))?;
                let shared::Image::Ckd {
                    image_type,
                    cylinders,
                    heads,
                } = image
                else {
                    return Err(format!(
                        "device {:03X}: {server} device {on:03X} is an FBA drive; ckd-remote is \
                         for a CKD drive, fba-remote for a 3370",
                        d.number
                    ));
                };
                let g = pick(cylinders).map_err(|e| {
                    format!("device {:03X}: {server} device {on:03X}: {e}", d.number)
                })?;
                if g.image_type != image_type || u32::from(g.heads) != heads {
                    return Err(format!(
                        "device {:03X}: {server} device {on:03X} is no {} (image type {image_type:02X}, \
                         {heads} heads)",
                        d.number, g.name
                    ));
                }
                usage_of.replace(Some(Err(format!(
                    "device {:03X} is a drive of another CPC, through {server} (ckd-remote): \
                     its usage counts are that CPC's",
                    d.number
                ))));
                faults_of.replace(Some(Err(format!(
                    "device {:03X} is a drive of another CPC, through {server} (ckd-remote): \
                     its medium is that CPC's",
                    d.number
                ))));
                return Ok(Some(Box::new(remote)));
            }
            let image = match backend {
                Some(Backend::Ckd {
                    path,
                    fsync,
                    shadow,
                    readonly,
                }) => 'ckd: {
                    let path = dir.resolve(path);
                    let shadow = shadow.as_ref().map(|t| dir.resolve(t));
                    let plan = chain_plan(&path, shadow.as_deref(), *readonly)?;
                    if let Some(why) = disks.borrow().collision(&plan, None) {
                        return Err(format!("device {:03X}: {why}", d.number));
                    }
                    let (medium, sidecar) = disk_medium(
                        shadow.as_deref(),
                        &plan,
                        fsync_of(*fsync) != Fsync::Never,
                        medium::Kind::Ckd,
                    )
                    .map_err(|e| format!("device {:03X}: {e}", d.number))?;
                    let tracks = disk_chart(
                        shadow.as_deref(),
                        &plan,
                        fsync_of(*fsync) != Fsync::Never,
                    )
                    .map_err(|e| format!("device {:03X}: {e}", d.number))?;
                    let Some((mut image, written)) = open_chain_checked(
                        &path,
                        shadow.as_deref(),
                        *readonly,
                        &mut |f| stamp_check(&path, f),
                    )?
                    else {
                        // Its base refused: no image, FE0819E (D246).
                        break 'ckd None;
                    };
                    disks.borrow_mut().note(d.number, &plan, None);
                    if let Some((written, sync)) = written {
                        if *written != path {
                            shadowed.replace(Some(Shadowed::new(d.number, &plan)));
                        }
                        let fsync = fsync_of(*fsync);
                        synchronize_ckd(&mut image, fsync, sync, d.number, &notices);
                        Some((image, path, false, (medium, sidecar), tracks))
                    } else {
                        Some((image, path, true, (medium, sidecar), tracks))
                    }
                }
                _ => None,
            };
            let cylinders = image.as_ref().map_or(0, |(i, ..)| i.cylinders());
            let g = pick(cylinders).map_err(|e| match &image {
                Some((_, path, ..)) => format!("device {:03X}: {}: {e}", d.number, path.display()),
                None => format!("device {:03X}: {e}", d.number),
            })?;
            let primary = primary_control_unit(d, &iocds);
            let picked = g;
            let (g, switch) = match primary {
                Some(cu) => dasd_hardware(g, cu, dir.cpc.control_unit(cu)?)?,
                None => (g, false),
            };
            // The other control units' hardware (D198 Q6): checked as the
            // primary's; any channel-switch feature among them lets another
            // CPC reach the drive.
            let mut any_switch = switch;
            for cu in others(d) {
                any_switch |= dasd_hardware(picked, cu, dir.cpc.control_unit(cu)?)?.1;
            }
            let Some((image, path, read_only, (medium, sidecar), tracks)) = image else {
                return Ok(None);
            };
            // The 3344's string and drive, by its logical address (D207).
            let place = g
                .name
                .starts_with("3344")
                .then(|| ibm_3344_address(address as u8))
                .flatten();
            let mut drive = Dasd::new(image, g, place.map_or((address & 7) as u8, |p| p.drive))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(p) = place {
                drive = drive.with_controller(p.string);
            }
            // The home address flags (D199 Q1, N2).
            drive = drive.with_medium(medium).map_err(|e| match &sidecar {
                Some(p) => format!("device {:03X}: {}: {e}", d.number, p.display()),
                None => format!("device {:03X}: {e}", d.number),
            })?;
            // The CE and SA tracks beyond the image (D219).
            drive = drive
                .with_chart(tracks)
                .map_err(|e| format!("device {:03X}: {e}", d.number))?;
            // `readonly` without shadow files: read-only (D141).
            if read_only {
                drive = drive.with_read_only();
            }
            // The 3375's controller of its string: the address's bits 3-4
            // (D134).
            if g.image_type == 0x75 {
                drive = drive.with_controller(((address >> 3) & 3) as u8);
            }
            // On more than one control unit, the string switch or the second
            // controller makes Device Reserve valid (D198 Q4).
            if switch || several(d) {
                drive = drive.with_channel_switch();
            }
            if let Some(((paths, channels), places)) = usage_channels(d, &iocds, &dir.cpc)? {
                drive = drive.with_channels(paths, channels).with_places(places);
            }
            if report_usage {
                drive = drive.with_usage_report(usage_report(d.number));
            }
            usage_of.replace(Some(drive.usage_counts().ok_or_else(|| {
                let control = match g.control {
                    StorageControl::S3990 => "the 3990",
                    _ => "the 2314's storage control",
                };
                format!("device {:03X}: {control} keeps no usage counts", d.number)
            })));
            faults_of.replace(Some(
                drive
                    .faults()
                    .map_err(|why| format!("device {:03X}: {why}", d.number)),
            ));
            // The storage director, shared by the drives of its control
            // unit: the 3830's, the 3880's and the 2314's contingent
            // connection (D217 Q1), the 3880's inhibit-write state that
            // Diagnostic Control's Inhibit Write and Enable Write keep (D194
            // Q4), the operator learning each change (FE0227W, FE0228I).
            if g.control != StorageControl::S3990
                && let Some(cu) = primary
            {
                drive = drive.with_director(director_of(cu));
            }
            if g.control == StorageControl::S3880 {
                let to = notices.clone();
                let number = d.number;
                drive = drive.with_notices(Box::new(move |writes, text| {
                    let _ = to.send(Input::Writes {
                        device: number,
                        inhibited: writes == Writes::Inhibited,
                        text,
                    });
                }));
            }
            // The storage control's path group IDs (D212 Q2) and the routes
            // of the drive's interfaces (D198 Q5), and the 3380's unit
            // address on the 3880 for its sense byte 4 (Q8).
            if let Some(cu) = primary {
                let ids = path_group_ids.borrow_mut().entry(cu).or_default().clone();
                drive = drive.with_path_group_ids(ids).with_routes(routes_of(d));
            }
            if g.control == StorageControl::S3880 && g.image_type == 0x80 {
                drive = drive.with_unit(address as u8);
            }
            // The 3990's identity in Read Configuration Data and Sense
            // Subsystem Status (D144 step 2, N67): the device number, the
            // unit address, and as the subsystem identifier the lowest
            // device number of the drive's logical control unit, so that
            // both storage directors of a 3990 give one (D198 Q6).
            if g.control == StorageControl::S3990 {
                let group = primary.map(|cu| iocds.logical_control_unit(cu)).unwrap_or_default();
                let ssid = iocds
                    .devices
                    .iter()
                    .filter(|x| x.control_units.iter().any(|cu| group.contains(cu)))
                    .map(|x| x.number)
                    .min()
                    .unwrap_or(d.number);
                drive = drive.with_identity(d.number, address as u8, ssid);
            }
            // A drive another CPC may reach (D135): one whose storage
            // control has a channel-switch feature, any of its control units
            // on more than one (D198 Q6), or a 3990's.
            if any_switch || g.control == StorageControl::S3990 {
                servable.borrow_mut().push(Servable {
                    number: d.number,
                    control: primary,
                    address: address as u8,
                    image: shared::Image::Ckd {
                        image_type: g.image_type,
                        cylinders,
                        heads: u32::from(g.heads),
                    },
                });
            }
            holds.set(drive.holds_its_control_unit());
            Ok(Some(Box::new(drive)))
        };
        let fixed = |g: Geometry| move |_: u32| -> Result<Geometry, String> { Ok(g) };
        // The 3380's and the 3390's model: IODEVICE's MODEL= or the
        // image's size (D131).
        let id = (!model.is_empty()).then_some(model);
        let device: Option<Box<dyn Device>> = match d.unit.as_str() {
            // The 3330 and the 3333 on the 3830 or the 3880 (D206), the
            // model 11 by MODEL=11; the 3830's model 2 by its hardware
            // ([`dasd_hardware`], D233).
            "3330" | "3333" => {
                let g = if model == "11" { IBM_3330_11 } else { IBM_3330 };
                match control(d) {
                    Some("3880") => dasd(&fixed(on_3880(g)))?,
                    Some("3830") => dasd(&fixed(g))?,
                    cu => {
                        return Err(format!(
                            "device {:03X}: the {} attaches to a 3830 or a 3880, not to a {}",
                            d.number,
                            d.unit,
                            cu.unwrap_or("control unit of no type")
                        ));
                    }
                }
            }
            "3350" => dasd(&fixed(IBM_3350))?,
            // The 3340 on the 3830 model 2 or the 3880 (D132), its data
            // module by MODEL= or the image's size.
            "3340" => match control(d) {
                Some("3880") => {
                    dasd(&|c| model_of(&MODELS_3340, id, c).map(|m| on_3880(m.geometry)))?
                }
                Some("3830") => dasd(&|c| model_of(&MODELS_3340, id, c).map(|m| m.geometry))?,
                cu => {
                    return Err(format!(
                        "device {:03X}: the 3340 attaches to a 3830 or a 3880, not to a {}",
                        d.number,
                        cu.unwrap_or("control unit of no type")
                    ));
                }
            },
            // The 3344 on the 3830 model 2 or the 3880 (D207), its model by
            // MODEL= (B2, B2F) or the image's size: the B2F's fixed heads
            // are its primary address's; a unit address no 3344 has is
            // refused.
            "3344" => {
                let Some(place) = ibm_3344_address(address as u8) else {
                    return Err(not_a_3344_address(d.number, address as u8));
                };
                let pick = move |c: u32| {
                    model_of(&MODELS_3344, id, c)
                        .map(|m| if place.primary { m.geometry } else { IBM_3344 })
                };
                match control(d) {
                    Some("3880") => dasd(&|c| pick(c).map(on_3880))?,
                    Some("3830") => dasd(&pick)?,
                    cu => {
                        return Err(format!(
                            "device {:03X}: the 3344 attaches to a 3830 or a 3880, not to a {}",
                            d.number,
                            cu.unwrap_or("control unit of no type")
                        ));
                    }
                }
            }
            // The 3375 on the 3880 only (D134); its size bounds the image.
            "3375" => match control(d) {
                Some("3880") => dasd(&|c| model_of(&MODELS_3375, None, c).map(|m| m.geometry))?,
                cu => {
                    return Err(format!(
                        "device {:03X}: the 3375 attaches to a 3880, not to a {}",
                        d.number,
                        cu.unwrap_or("control unit of no type")
                    ));
                }
            },
            // The 3370, the 0671 and the 3310 on the 3880 only (D140,
            // D142, D146), the 9332, 9335 and 9336 on the 6310 only
            // (D146): the model by MODEL= or by the image's blocks; an
            // image larger than the model is refused (H139).
            "3370" | "0671" | "9332" | "9335" | "9336" | "3310" => match control(d) {
                cu if cu.is_some() && cu == fba::control_unit(&d.unit) => match backend {
                    Some(Backend::Fba {
                        path,
                        origin,
                        blocks,
                        shadow,
                        readonly,
                    }) => 'fba: {
                        let path = dir.resolve(path);
                        let shadow = shadow.as_ref().map(|t| dir.resolve(t));
                        // A plain image other 3370s have: blocks of its
                        // own, as Hercules' minidisks of one file (N57).
                        // The file is opened and locked for the first one.
                        let plan = chain_plan(&path, shadow.as_deref(), *readonly)?;
                        let key = DiskFiles::key(&path);
                        let shared = match shadow {
                            None => plain_images.borrow().get(&key).cloned(),
                            Some(_) => None,
                        };
                        if shared.is_none()
                            && let Some(why) = disks.borrow().collision(&plan, None)
                        {
                            return Err(format!("device {:03X}: {why}", d.number));
                        }
                        // The 3370's defective blocks (D199 Q3, A2, N1, N2),
                        // read before a new shadow file is made; the other
                        // FBA drives keep none (N53, N117).
                        let medium = if d.unit == "3370" {
                            Some(
                                disk_medium(shadow.as_deref(), &plan, true, medium::Kind::Fba)
                                    .map_err(|e| format!("device {:03X}: {e}", d.number))?,
                            )
                        } else {
                            None
                        };
                        let one = match shared {
                            Some(file) => Some(file),
                            // Only read by this device, and written by one
                            // that comes later with the same file.
                            None if plan.written.is_none() && fba_written.contains(&key) => {
                                Some(Arc::new(ferrite_media::lock::open(&path, true, false)?))
                            }
                            None => None,
                        };
                        let opened = match one {
                            // Read and written, or only read (D141), and
                            // then checked as a base (D246).
                            Some(file) => match plan.written {
                                Some(_) => Some((ChainFiles::One(file), Some(path.clone()))),
                                None if stamp_check(&path, &file).is_some() => None,
                                None => Some((ChainFiles::ReadOnly(file), None)),
                            },
                            None => chain_files_checked(
                                &path,
                                shadow.as_deref(),
                                *readonly,
                                &mut |f| stamp_check(&path, f),
                            )?
                            .map(|(files, written)| (files.map(Arc::new), written)),
                        };
                        let Some((files, written)) = opened else {
                            // Its base refused: no drive, FE0819E (D246).
                            break 'fba None;
                        };
                        // What synchronizes the file written with the
                        // host's disk (D81).
                        let sync = match (&written, files.written()) {
                            (Some(written), Some(file)) => Some(syncer(file, written)?),
                            _ => None,
                        };
                        // The one file, for the devices on other parts of it.
                        let whole = match &files {
                            ChainFiles::One(file) | ChainFiles::ReadOnly(file) => {
                                Some(Arc::clone(file))
                            }
                            ChainFiles::Shadows { .. } => None,
                        };
                        let mut image = match files.map(Positioned::new) {
                            ChainFiles::One(file) => FbaImage::open(file, *origin, *blocks),
                            ChainFiles::ReadOnly(file) => {
                                FbaImage::open_read_only(file, *origin, *blocks)
                            }
                            ChainFiles::Shadows { .. } if *origin != 0 || blocks.is_some() => Err(
                                "origin and blocks are for a plain FBA image, not for a CFBA image"
                                    .into(),
                            ),
                            ChainFiles::Shadows { base, shadows, new } => {
                                FbaImage::open_with_shadows(base, shadows, new)
                            }
                        }
                        .map_err(|e| format!("device {:03X}: {}: {e}", d.number, path.display()))?;
                        let part = image.header().is_none().then(|| {
                            let from = u64::from(*origin);
                            (from, from + u64::from(image.blocks()))
                        });
                        if let Some(why) = disks.borrow().collision(&plan, part) {
                            return Err(format!("device {:03X}: {why}", d.number));
                        }
                        disks.borrow_mut().note(d.number, &plan, part);
                        if let (Some(_), Some(file)) = (part, whole) {
                            plain_images.borrow_mut().insert(key, file);
                        }
                        if written.as_ref().is_some_and(|w| *w != path) {
                            shadowed.replace(Some(Shadowed::new(d.number, &plan)));
                        }
                        let model =
                            fba::Model::of_unit(&d.unit, d.model.as_deref(), image.blocks())
                                .expect("an FBA device type");
                        let model = model.map_err(|e| {
                            format!(
                                "device {:03X}: {}: {e}; `blocks` in emio.toml takes a part of the \
                                 image",
                                d.number,
                                path.display()
                            )
                        })?;
                        if let Some(sync) = sync {
                            synchronize_fba(&mut image, sync, d.number, &notices);
                        }
                        let primary = primary_control_unit(d, &iocds);
                        let switch = match primary {
                            Some(cu) => fba_hardware(cu, dir.cpc.control_unit(cu)?, &d.unit)?,
                            None => false,
                        };
                        // The other control unit's hardware (D198 Q6).
                        let mut any_switch = switch;
                        for cu in others(d) {
                            any_switch |= fba_hardware(cu, dir.cpc.control_unit(cu)?, &d.unit)?;
                        }
                        let blocks = image.blocks();
                        // The blocks of the file: a CFBA image's, or a plain
                        // file's of which the device may be a part.
                        let file_blocks = match image.header() {
                            Some(_) => u64::from(blocks),
                            None => {
                                std::fs::metadata(&path)
                                    .map_err(|e| format!("{}: {e}", path.display()))?
                                    .len()
                                    / ferrite_media::fba::BLOCK as u64
                            }
                        };
                        let mut drive = FbaDrive::new(image, model);
                        if let Some((medium, sidecar)) = medium {
                            if let Some(b) =
                                medium.flags().blocks.iter().find(|&&b| b >= file_blocks)
                            {
                                return Err(format!(
                                    "device {:03X}: {}: block {b} is not a block of the image",
                                    d.number,
                                    sidecar.unwrap_or_default().display()
                                ));
                            }
                            let file = match medium.store().map(|s| s.path.clone()) {
                                Some(at) => block_files
                                    .borrow_mut()
                                    .entry(at)
                                    .or_insert_with(|| medium.into_block_file())
                                    .clone(),
                                None => medium.into_block_file(),
                            };
                            drive = drive.with_sidecar(file, u64::from(*origin));
                        }
                        // `readonly` without shadow files: read-only (D141).
                        if written.is_none() {
                            drive = drive.with_read_only();
                        }
                        if report_usage {
                            drive = drive.with_usage_report(usage_report(d.number));
                        }
                        // The 3370's channel letters (D213 Q3, Q6; D198 Q7).
                        if let Some(((paths, channels), places)) =
                            usage_channels(d, &iocds, &dir.cpc)?
                        {
                            drive = drive.with_channels(paths, channels).with_places(places);
                        }
                        usage_of.replace(Some(Ok(drive.usage_counts())));
                        // The 3370's blocks may have faults (D199 Q4); the
                        // others' sense formats are no page at hand.
                        faults_of.replace(Some(
                            drive
                                .faults()
                                .map_err(|why| format!("device {:03X}: {why}", d.number)),
                        ));
                        // On two control units, the string switch makes
                        // Device Reserve valid (D198 Q4).
                        if switch || several(d) {
                            drive = drive.with_channel_switch();
                        }
                        // The 3370's storage director, shared by the
                        // drives of its control unit, and the routes of its
                        // interfaces (D198 Q5): its contingent connection
                        // (D217 Q1).
                        if let Some(cu) = primary {
                            drive = drive
                                .with_director(director_of(cu))
                                .with_routes(routes_of(d));
                        }
                        holds.set(drive.holds_its_control_unit());
                        // A 3370 another CPC may reach (D213 Q6): only the
                        // 3370's storage control has a channel-switch
                        // feature (`fba_hardware`), on any of its control
                        // units (D198 Q6).
                        if any_switch {
                            servable.borrow_mut().push(Servable {
                                number: d.number,
                                control: primary,
                                address: address as u8,
                                image: shared::Image::Fba {
                                    device_type: 0x3370,
                                    blocks,
                                },
                            });
                        }
                        Some(Box::new(drive) as Box<dyn Device>)
                    }
                    // A 3370 of another CPC, through its device server
                    // (D213 Q6); the other FBA drives have one path (Q1).
                    Some(Backend::FbaRemote { server, device }) => {
                        if d.unit != "3370" {
                            return Err(format!(
                                "device {:03X}: fba-remote is for a 3370; the {} has one path",
                                d.number, d.unit
                            ));
                        }
                        let on = served_number(d.number, device.as_deref())?;
                        let (remote, image) =
                            remote_drive(server, on, d.number, &io_signal, &notices)
                                .map_err(|e| format!("device {:03X}: {server}: {e}", d.number))?;
                        let blocks = match image {
                            shared::Image::Fba {
                                device_type: 0x3370,
                                blocks,
                            } => blocks,
                            shared::Image::Fba { device_type, .. } => {
                                return Err(format!(
                                    "device {:03X}: {server} device {on:03X} is no 3370 (device \
                                     type {device_type:04X})",
                                    d.number
                                ));
                            }
                            shared::Image::Ckd { image_type, .. } => {
                                return Err(format!(
                                    "device {:03X}: {server} device {on:03X} is a CKD drive \
                                     (image type {image_type:02X}); fba-remote is for a 3370, \
                                     ckd-remote for a CKD drive",
                                    d.number
                                ));
                            }
                        };
                        // MODEL= or the served image's blocks (N54).
                        fba::Model::of_unit(&d.unit, d.model.as_deref(), blocks)
                            .expect("an FBA device type")
                            .map_err(|e| {
                                format!("device {:03X}: {server} device {on:03X}: {e}", d.number)
                            })?;
                        usage_of.replace(Some(Err(format!(
                            "device {:03X} is a drive of another CPC, through {server} \
                             (fba-remote): its usage counts are that CPC's",
                            d.number
                        ))));
                        faults_of.replace(Some(Err(format!(
                            "device {:03X} is a drive of another CPC, through {server} \
                             (fba-remote): its medium is that CPC's",
                            d.number
                        ))));
                        Some(Box::new(remote) as Box<dyn Device>)
                    }
                    Some(Backend::CkdRemote { .. }) => {
                        return Err(format!(
                            "device {:03X}: ckd-remote is for a CKD drive; a 3370 of another \
                             CPC is fba-remote",
                            d.number
                        ));
                    }
                    _ => None,
                },
                cu => {
                    return Err(format!(
                        "device {:03X}: the {} attaches to a {}, not to a {}",
                        d.number,
                        d.unit,
                        fba::control_unit(&d.unit).unwrap_or_default(),
                        cu.unwrap_or("control unit of no type")
                    ));
                }
            },
            // The 2314 and the 2319, which is functionally the same
            // ([3599] p. 1), on the 2314's storage control.
            "2314" | "2319" => dasd(&fixed(IBM_2314))?,
            // The storage control by the UNIT of the device's control unit:
            // the 3380 on a 3880 or a 3990, the 3390 on a 3990 only (D48);
            // on the 3880 the 3380 A04, AA4 and B04, and its other models
            // with the attachment feature they need (D131, D203).
            "3380" | "3390" => match (d.unit.as_str(), control(d)) {
                ("3380", Some("3990")) => {
                    dasd(&|c| model_of(&MODELS_3380, id, c).map(|m| m.geometry))?
                }
                ("3380", _) => {
                    let hardware = match primary_control_unit(d, &iocds) {
                        Some(cu) => dir.cpc.control_unit(cu)?,
                        None => None,
                    };
                    let attachment = attachment_3380(hardware);
                    dasd(&|c| on_3880_3380(model_of(&MODELS_3380, id, c)?, attachment))?
                }
                (_, Some("3990")) => dasd(&|c| model_of(&MODELS_3390, id, c).map(|m| m.geometry))?,
                (_, cu) => {
                    return Err(format!(
                        "device {:03X}: the 3390 attaches to a 3990, not to a {}",
                        d.number,
                        cu.unwrap_or("control unit of no type")
                    ));
                }
            },
            "3420" | "3410" | "2401" | "2420" => {
                let switch = tape_switch(d, control(d), &dir.cpc)?;
                let tape = match backend {
                    Some(Backend::Tape {
                        path,
                        format,
                        readonly,
                        compress,
                        method,
                        level,
                        chunksize,
                    }) => {
                        let options = HetOptions {
                            het: format.as_deref().map(|f| f.eq_ignore_ascii_case("het")),
                            compress: *compress,
                            method: *method,
                            level: *level,
                            chunk_size: *chunksize,
                        };
                        let file = dir.resolve(path);
                        let image = tape_image(&file, options, *readonly)
                            .map_err(|e| format!("device {:03X}: {e}", d.number))?;
                        mounted.insert(d.number, tape_medium(&file, *readonly));
                        Tape::new(Some(image), *readonly)
                    }
                    // No tape mounted: not ready.
                    _ => Tape::new(None, false),
                };
                let tape = tape.with_unloads(unloads(d.number, notices.clone()));
                let tape = if switch {
                    tape.with_two_channel_switch()
                } else {
                    tape
                };
                let tape = Arc::new(Mutex::new(tape));
                media.insert(d.number, Medium::Tape(Arc::clone(&tape) as _));
                Some(Box::new(Handle(tape)))
            }
            // The 3480 on its control unit, an A22 with B22 drives (D136).
            "3480" => {
                if control(d) != Some("3480") {
                    return Err(format!(
                        "device {:03X}: the 3480 attaches to a 3480 control unit, not to a {}",
                        d.number,
                        control(d).unwrap_or("control unit of no type")
                    ));
                }
                let image = match backend {
                    Some(Backend::Tape {
                        path,
                        format,
                        readonly,
                        compress,
                        method,
                        level,
                        chunksize,
                    }) => {
                        let options = HetOptions {
                            het: format.as_deref().map(|f| f.eq_ignore_ascii_case("het")),
                            compress: *compress,
                            method: *method,
                            level: *level,
                            chunk_size: *chunksize,
                        };
                        let file = dir.resolve(path);
                        let image = tape_image(&file, options, *readonly)
                            .map_err(|e| format!("device {:03X}: {e}", d.number))?;
                        mounted.insert(d.number, tape_medium(&file, *readonly));
                        Some((image, *readonly))
                    }
                    // No cartridge: not ready.
                    _ => None,
                };
                let (image, readonly) = image.map_or((None, false), |(i, r)| (Some(i), r));
                tape_switch(d, control(d), &dir.cpc)?;
                let to = notices.clone();
                let number = d.number;
                // A channel adapter for each of its paths (D216 Q1); more
                // than four are refused with the paths.
                let paths = if d.control_units.len() == 1 {
                    1 + d.alternates.len()
                } else {
                    1
                };
                let drive = Ibm3480::new(address as u8, image, readonly)
                    .with_channel_adapters(paths.min(4) as u8)
                    .with_unloads(unloads(d.number, notices.clone()))
                    .with_display(Box::new(move |text| {
                        let _ = to.send(Input::Display {
                            device: number,
                            text,
                        });
                    }));
                let drive = Arc::new(Mutex::new(drive));
                media.insert(d.number, Medium::Tape(Arc::clone(&drive) as _));
                Some(Box::new(Handle(drive)))
            }
            "3277" | "3278" | "3279" => {
                let model = match model {
                    "3" => Model::M3,
                    "4" => Model::M4,
                    "5" => Model::M5,
                    _ => Model::M2,
                };
                let control = control_of(d);
                machine.attach_display_to(set, address, kind, &control, display_unit(d)?, model);
                let (lu, group) = match backend {
                    Some(Backend::Tn3270 { lu, group }) => (lu.as_deref(), group.as_deref()),
                    _ => (None, None),
                };
                registry.add(d.number, lu, group);
                continue;
            }
            "3505" | "2540R" | "2540" | "2501" => {
                // A deck of `emio.toml` with End of File pressed unless
                // `eof = false`, as `mount` places one; a socket
                // reader's empty hopper so too.
                let mut end_of_file = false;
                let cards = match backend {
                    Some(Backend::CardReader { path, format, eof }) => {
                        end_of_file = *eof;
                        let file = dir.resolve(path);
                        let binary = *format == DeckFormat::Binary;
                        mounted.insert(d.number, deck_medium(&file, binary, *eof));
                        deck(&file, *format)?
                    }
                    Some(Backend::SocketReader {
                        port,
                        bind,
                        format,
                        eof,
                    }) => {
                        end_of_file = *eof;
                        socket_readers.push(SocketReader {
                            device: d.number,
                            bind: bind.clone(),
                            port: *port,
                            format: *format,
                        });
                        Vec::new()
                    }
                    _ => Vec::new(),
                };
                let mut reader = CardReader::with_cards(cards);
                reader.end_of_file = end_of_file;
                let reader = Arc::new(Mutex::new(reader));
                media.insert(d.number, Medium::Reader(Arc::clone(&reader)));
                Some(Box::new(Handle(reader)))
            }
            "2540P" | "3525" => {
                let model = if d.unit == "3525" {
                    PunchModel::Ibm3525
                } else {
                    PunchModel::Ibm2540
                };
                if let Some(Backend::SocketPunch {
                    connect,
                    port,
                    bind,
                    format,
                    pause,
                }) = backend
                {
                    let endpoint = match (connect, port) {
                        (Some(address), _) => Endpoint::Connect(
                            // An IPv6 address in brackets, so that the
                            // messages show which part is the port.
                            ferrite_se::config::host_and_port(address)
                                .map_or_else(|| address.clone(), |(h, p)| listen::address(h, p)),
                        ),
                        (None, port) => Endpoint::Listen(bind.clone(), port.unwrap_or_default()),
                    };
                    let (device, sending) = socket_punch::punch(
                        d.number,
                        CardPunch::new(model),
                        endpoint,
                        *format,
                        &dir.path,
                        Limits::new(std::time::Duration::from_secs((*pause).into())),
                    );
                    socket_punches.push(sending);
                    Some(Box::new(device))
                } else {
                    let file = match backend {
                        Some(Backend::PunchFile { path, format }) => {
                            let path = dir.resolve(path);
                            let file = ferrite_media::lock::append(&path)?;
                            Some((OutputFile::new(file, path), *format))
                        }
                        _ => None,
                    };
                    Some(Box::new(PunchFile {
                        punch: CardPunch::new(model),
                        file,
                    }))
                }
            }
            // The console printer-keyboard, at the prompt of `ferrite run`;
            // the 1052-7 is this model (D162: its commands are the 3215's,
            // GA22-6942-1 p. 31, GA24-3557-3 p. 15).
            "3215" | "1052" => {
                // A console for telnet clients on the TN3270 port (D163).
                if let Some(Backend::Telnet { lu, group, prompt }) = backend {
                    let unit = Arc::new(Mutex::new(Ibm3215::default()));
                    let greeting = Message::info(
                        number::TELNET_CONSOLE,
                        format!("CPC {} device {:03X} ({})", dir.cpc.name, d.number, d.unit),
                    )
                    .to_string();
                    let prompt = prompt.then(|| {
                        Message::info(
                            number::PROCEED,
                            format!("{:03X}: a read waits for input", d.number),
                        )
                        .to_string()
                    });
                    let console = Arc::new(LineConsole::new(
                        d.number,
                        lu.as_deref(),
                        group.as_deref(),
                        Arc::clone(&unit),
                        machine.io().clone(),
                        greeting,
                        prompt,
                    ));
                    registry.consoles.push(Arc::clone(&console));
                    let sink: Arc<Mutex<Sink>> = Arc::new(Mutex::new(Box::new(move |o| {
                        if let Some(o) = line_output(o) {
                            console.output(o);
                        }
                    })));
                    Some(Box::new(ConsoleUnit {
                        unit,
                        sink,
                        proceed: false,
                        told: None,
                    }))
                } else {
                    if !matches!(backend, Some(Backend::Integrated)) {
                        let why = "no backend in emio.toml (integrated or telnet)";
                        unattached.insert(d.number, why.into());
                        notes.push(Message::warning(
                            number::NO_BACKEND,
                            format!("device {:03X}: {why}, not attached", d.number),
                        ));
                        continue;
                    }
                    if let Some(c) = &console {
                        return Err(format!(
                            "device {:03X}: the integrated console is device {:03X} already",
                            d.number, c.device
                        ));
                    }
                    let unit = Arc::new(Mutex::new(Ibm3215::default()));
                    let sink: Arc<Mutex<Sink>> = Arc::new(Mutex::new(Box::new(print_on_stdout)));
                    let told = Arc::new(AtomicUsize::new(0));
                    console = Some(IntegratedConsole {
                        device: d.number,
                        unit: Arc::clone(&unit),
                        sink: Arc::clone(&sink),
                        told: Arc::clone(&told),
                    });
                    Some(Box::new(ConsoleUnit {
                        unit,
                        sink,
                        proceed: false,
                        told: Some(told),
                    }))
                }
            }
            // The 1403, with the UCS feature by `ucs = true` (D193).
            "1403" => {
                let p = match ucs_feature(d.number, dir.cpc.device(d.number)?)? {
                    true => Printer::with_ucs(),
                    false => Printer::default(),
                };
                Some(printer(p, backend, dir)?)
            }
            // The channel-to-channel adapter, and the 3088 as it until its
            // manual is at hand (D67).
            // A CTCI pair, as the 3088 of Hercules' CTCI (D73).
            "CTCA" | "3088" if ctcis.contains_key(&d.number) => {
                Some(Box::new(ctcis.remove(&d.number).unwrap()))
            }
            // A CTCT pair, as the 3088 of Hercules' CTCT (D76).
            "CTCA" | "3088" if ctcts.contains_key(&d.number) => {
                Some(Box::new(ctcts.remove(&d.number).unwrap()))
            }
            "CTCA" | "3088" => match ctcas.remove(&d.number) {
                Some(side) => Some(Box::new(side)),
                None => {
                    let why = "no other side in emio.toml (backend ctca)";
                    unattached.insert(d.number, why.into());
                    notes.push(Message::warning(
                        number::NO_BACKEND,
                        format!("device {:03X}: {why}, not attached", d.number),
                    ));
                    continue;
                }
            },
            // A line of the 2703 transmission control (D69); a
            // line without a terminal has no calls.
            "2703" => match lines.remove(&d.number) {
                Some((line, control)) => {
                    if backend.is_none() {
                        let (other, kind) = match control {
                            ibm2703::TerminalControl::Bsc { .. } => {
                                ("other end", "bsc-line or tcpnje")
                            }
                            _ => ("terminal", "telnet-line"),
                        };
                        notes.push(Message::warning(
                            number::NO_BACKEND,
                            format!(
                                "device {:03X}: no {other} in emio.toml ({kind}): attached, no \
                                 call comes",
                                d.number
                            ),
                        ));
                    }
                    Some(Box::new(Ibm2703::new(line, control)))
                }
                None => continue,
            },
            // The 3287 on a local 3274, as its displays (D66).
            "3287" => {
                let unit = display_unit(d)?;
                let settings = printer_settings(d.number, unit, dir.cpc.device(d.number)?)?;
                Some(printer(Ibm3287::new(unit, settings), backend, dir)?)
            }
            // The 3211 on its own control unit, the 3811.
            "3211" => match control(d) {
                Some("3811") => Some(printer(Ibm3211::default(), backend, dir)?),
                cu => {
                    return Err(format!(
                        "device {:03X}: the 3211 attaches to a 3811, not to a {}",
                        d.number,
                        cu.unwrap_or("control unit of no type")
                    ));
                }
            },
            // The 3203 models 4 and 5 on a control unit 3203 of the IOCP
            // (GC28-1027-5 p. D-6). Another one is not attached, and the
            // CPC starts without it, as it did when no 3203 was modelled.
            "3203" => match model_of_3203(d, control(d)) {
                Ok(model) => Some(printer(Ibm3211::new(model), backend, dir)?),
                Err(why) => {
                    notes.push(Message::warning(
                        number::NOT_MODELLED,
                        format!("device {:03X}: {why}, not attached", d.number),
                    ));
                    unattached.insert(d.number, why);
                    not_modelled.insert(d.number);
                    continue;
                }
            },
            unit => {
                let why = format!("UNIT={unit} is not modelled yet");
                notes.push(Message::warning(
                    number::NOT_MODELLED,
                    format!("device {:03X}: {why}, not attached", d.number),
                ));
                unattached.insert(d.number, why);
                not_modelled.insert(d.number);
                continue;
            }
        };
        shadows.extend(shadowed.take());
        match device {
            Some(device) => {
                let control = control_of(d);
                // A drive of another CPC (D135), or one whose unit check
                // holds its control unit (D217): TEST I/O and HALT I/O ask
                // it whether another interface holds it.
                if matches!(
                    backend,
                    Some(Backend::CkdRemote { .. } | Backend::FbaRemote { .. })
                ) || holds.get()
                {
                    control.share();
                }
                machine.io().attach_to(set, address, kind, &control, device);
                let usage = usage_of.take();
                let faultable = faults_of.take().map(|f| match f {
                    Ok(faults) => Faultable::Faults {
                        faults,
                        number: d.number,
                    },
                    Err(why) => Faultable::Refused(why),
                });
                if let Some(entry) = &faultable {
                    faults.number(d.number, entry.clone());
                    faults.address(address, entry.clone());
                    for &alternate in &d.alternates {
                        faults.address(alternate, entry.clone());
                    }
                }
                match &usage {
                    Some(Ok(counts)) => {
                        let at = |interface| Offloadable::Counts {
                            usage: counts.clone(),
                            interface,
                            number: d.number,
                        };
                        offloads.number(d.number, at(ferrite_ccw::LOCAL));
                        offloads.address(address, at(ferrite_ccw::LOCAL));
                    }
                    Some(Err(why)) => {
                        offloads.number(d.number, Offloadable::Refused(why.clone()));
                        offloads.address(address, Offloadable::Refused(why.clone()));
                    }
                    None => {}
                }
                if !d.alternates.is_empty() {
                    let attached =
                        alternate_paths(d, address, &control, &iocds, &dir.cpc, &io_signal)?;
                    let listed = d
                        .alternates
                        .iter()
                        .map(|a| format!("{a:03X}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    // A device number on one of the other channels is an
                    // alternate address: the primary stays on the lowest
                    // (ICP054I), and a load of the number loads from it.
                    let number_alternate = attached.is_ok() && d.alternates.contains(&d.number);
                    // Each alternate address that comes through another
                    // control unit than the primary's names it (D198 Q3).
                    let primary = primary_control_unit(d, &iocds);
                    let through = device_paths(d, &iocds);
                    let named = d
                        .alternates
                        .iter()
                        .zip(through.iter().skip(1))
                        .map(|(a, &(cu, ..))| {
                            if Some(cu) == primary {
                                format!("{a:03X}")
                            } else {
                                format!("{a:03X} (control unit {cu:03X})")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    notes.push(match attached {
                        Ok(paths) => {
                            for ((alternate, path), interface) in
                                paths.into_iter().zip(ferrite_ccw::PATHS..)
                            {
                                if let Some(Ok(counts)) = &usage {
                                    offloads.address(
                                        alternate,
                                        Offloadable::Counts {
                                            usage: counts.clone(),
                                            interface,
                                            number: d.number,
                                        },
                                    );
                                }
                                let kind =
                                    match iocds.channel_type_in(d.set, (alternate >> 8) as u8) {
                                        Some(IocpType::BY) => ChannelType::ByteMultiplexer,
                                        _ => ChannelType::BlockMultiplexer,
                                    };
                                let own = ferrite_ccw::ControlUnit::new(None);
                                own.share();
                                machine
                                    .io()
                                    .attach_to(set, alternate, kind, &own, Box::new(path));
                            }
                            Message::info(
                                number::ALTERNATE_PATHS,
                                format!(
                                    "device {:03X}: also at {named}, further channel paths to \
                                     the drive",
                                    d.number
                                ),
                            )
                        }
                        Err(why) => Message::warning(
                            number::PATHS_NOT_ATTACHED,
                            format!(
                                "device {:03X}: {why}: its alternate addresses {listed} are not \
                                 attached, it answers at {address:03X} only",
                                d.number
                            ),
                        ),
                    });
                    if number_alternate {
                        notes.push(Message::warning(
                            number::NUMBER_ALTERNATE,
                            format!(
                                "device {n:03X}: the device number is an alternate address, on \
                                 channel {:X}; the primary address is {address:03X}, on the \
                                 lowest channel, and a load of {n:03X} loads from {address:03X}",
                                d.number >> 8,
                                n = d.number
                            ),
                        ));
                    }
                }
            }
            None => match refused.take() {
                // The base its image reads is not as placed (D246 Q6).
                Some(why) => {
                    unattached.insert(d.number, format!("its base is refused: {why}"));
                    notes.push(Message::error(
                        number::BASE_CHANGED,
                        format!(
                            "device {:03X}: {}: {why}; not attached. `ferrite cpc check {}` \
                             hashes its bases in full",
                            d.number,
                            match backend {
                                Some(Backend::Ckd { path, .. } | Backend::Fba { path, .. }) => {
                                    dir.resolve(path).display().to_string()
                                }
                                _ => String::new(),
                            },
                            dir.path.display()
                        ),
                    ));
                }
                None => {
                    let why = "no volume in emio.toml";
                    unattached.insert(d.number, why.into());
                    notes.push(Message::warning(
                        number::NO_BACKEND,
                        format!("device {:03X}: {why}, not attached", d.number),
                    ));
                }
            },
        }
    }
    // A writer for each storage control with images to pack.
    machine.start_writers();
    notes.extend(shadow_notes(&shadows));
    notes.extend(entries::without_file(&iocds, &backends, &not_modelled));
    notes.extend(entries::no_deck(&iocds, &backends, &not_modelled));
    notes.extend(entries::left_over(dir, slot, &iocds, &backends));
    // The device server of this CPC's drives (D135).
    if let Some(server) = &dir.cpc.device_server {
        let (text, served) = device_server(
            server,
            listed.as_ref(),
            servable.into_inner(),
            &controls,
            &io_signal,
            &notices,
        )?;
        notes.push(Message::info(number::DEVICE_SERVER, text));
        let left_out: Vec<u16> = listed.iter().flatten().copied().collect();
        notes.extend(
            left_out
                .into_iter()
                .filter(|n| !served.contains(n))
                .map(|n| entries::not_served(n, slot, &iocds, &backends, &unattached)),
        );
    }
    // A ctca of emio.toml for a device that is no adapter.
    if let Some(n) = ctcas.keys().next() {
        let name = match backends.get(n) {
            Some(Backend::Ctce { .. }) => "ctce",
            _ => "ctca",
        };
        return Err(format!(
            "emio.toml: device {n:03X}: backend {name}, but no CTCA or 3088 of the IOCDS"
        ));
    }
    if let Some(n) = ctcis.keys().next() {
        return Err(format!(
            "emio.toml: device {n:03X}: backend ctci, but no CTCA or 3088 of the IOCDS"
        ));
    }
    if let Some(n) = ctcts.keys().next() {
        return Err(format!(
            "emio.toml: device {n:03X}: backend ctct, but no CTCA or 3088 of the IOCDS"
        ));
    }
    // `[device."nnn"]` of cpc.toml only for a device that takes settings
    // (D66, D207 Q10, D193).
    for k in dir.cpc.devices.keys() {
        let n = u16::from_str_radix(k, 16)
            .ok()
            .filter(|n| *n <= 0xFFF)
            .ok_or_else(|| format!("cpc.toml: device {k:?} is not 000 to FFF"))?;
        match iocds.devices.iter().find(|d| d.number == n) {
            Some(d) if matches!(d.unit.as_str(), "3287" | "2703" | "3340" | "3344" | "1403") => {}
            Some(d) => {
                return Err(format!(
                    "cpc.toml: device {n:03X}: UNIT={} takes no settings",
                    d.unit
                ));
            }
            None => return Err(format!("cpc.toml: device {n:03X} is not in the IOCDS")),
        }
    }
    for (set, devices) in &without_cpu {
        let first = devices.first().copied().unwrap_or(0);
        notes.push(Message::warning(
            number::NO_CPU_FOR_SET,
            format!(
                "channel set {set}: {} devices (from {first:03X}) and no CPU (cpus = {cpus}); \
                 reachable once a CPU connects the set",
                devices.len()
            ),
        ));
    }
    // The session menu, by its LU name.
    let menu = match dir.cpc.tn3270.menu.as_deref() {
        Some(m) if m.eq_ignore_ascii_case("none") => None,
        Some(m) => Some(m.to_uppercase()),
        None => Some("MENU".to_string()),
    };
    if let Some(m) = &menu
        && let Some(e) = registry.entries().iter().find(|e| e.name == *m)
    {
        return Err(format!(
            "emio.toml: display {:03X} has the LU name {m} of the session menu ([tn3270] menu)",
            e.device
        ));
    }
    registry.menu = menu;
    registry.title = dir.cpc.name.clone();
    let written = disks
        .into_inner()
        .written()
        .into_iter()
        .filter_map(|(n, path)| addresses.get(&n).map(|&a| (a, path)))
        .collect();
    let sessions = Arc::new(Mutex::new(registry.clone()));
    Ok(PoweredOn {
        machine,
        iocds,
        registry,
        sessions,
        unattached,
        mounted,
        notes,
        media,
        socket_readers,
        socket_punches,
        telnet_lines,
        bsc_lines,
        nje_links,
        console,
        networks,
        stopped_by: vec![None; usize::from(cpus)],
        written,
        offloads,
        faults,
        load_failed: false,
        tn3270: None,
    })
}

/// Clear reset of the configuration (GA22-7000-10, p. 4-34), as the
/// system-reset-clear key and the load-clear key perform it (pp. 4-31,
/// 12-3, 12-5; D160): on every CPU an initial CPU reset, with the general
/// and floating-point registers set to zero (Programming Note 1's "in most
/// models", N70); main storage and the storage keys, with their reference
/// and change bits, set to zero; a subsystem reset (the I/O-system reset
/// of every channel, the channel sets connected home). The TOD clock goes
/// on (Programming Note 2). Ferrite's own: X'75''s sockets are closed, and
/// a new set of wrapping keys is made with its verification patterns
/// (SA22-7832-12, p. 4-80; D110).
pub fn clear_reset(machine: &Machine) {
    let config = machine.configuration().clone();
    machine.with_all_cpus_then(clear_cpu, 0, move |_, mem| clear_rest(&config, mem));
}

/// The part of [`clear_reset`] that each CPU does for itself.
fn clear_cpu(c: &mut Cpu, _: &MainStorage) {
    c.reset(Reset::InitialCpu);
    c.gpr = [0u32; 16].into();
    c.fpr = [0; 4];
    c.afp = [0; 12];
    c.fpc = 0;
}

/// The part of [`clear_reset`] beyond the CPUs, once all are reset.
fn clear_rest(config: &Configuration, mem: &MainStorage) {
    config.io().reset();
    config.reset_tcpip();
    config.new_wrapping_keys();
    mem.clear();
}

/// Load: initial program load from a device, or a list-directed IPL, on
/// CPU 0. The other CPUs are reset and stay stopped until the program
/// starts them (with SIGNAL PROCESSOR, as MVS does); no CPU runs from the
/// first CPU's reset to the load, so that what ran before starts none
/// again. CPU 0 goes from its reset to the load state, and no stopped
/// state is reported of it in between (p. 4-33, CPU reset, item 6). The
/// load profile's `clear` is the load-clear key: a clear reset of the
/// configuration first, before anything is read into storage (D160);
/// otherwise the load-normal key, which keeps storage, the keys and the
/// registers. What the profile names is looked at before: a load refused
/// for it resets and clears nothing.
///
/// The profile's `stop` is load and stop (D179): the load with the rate
/// control at the instruction-step position, at the process position
/// again afterwards. When the PSW has been loaded, CPU 0 enters the
/// stopped state instead of the operating state (GA22-7000-10, pp. 4-3,
/// 4-36; `Cpu::end_load_checked`), so that it executes no instruction and takes
/// no interruption before the operator starts it. A load that fails
/// leaves the CPU in the load state, with or without `stop`; so does a
/// list-directed one whose PSW at location 0 is not valid (p. 6-9).
pub fn load(on: &mut PoweredOn, dir: &CpcDirectory, profile: &LoadProfile) -> Result<(), String> {
    // The rate control's position, read before the load begins (p. 12-4:
    // a change during the load is unpredictable).
    let rate = if profile.stop {
        RateControl::InstructionStep
    } else {
        RateControl::Process
    };
    match (&profile.address, &profile.ldipl) {
        (Some(number), None) => {
            let n = u16::from_str_radix(number, 16)
                .map_err(|_| format!("load profile: address {number:?} is not hexadecimal"))?;
            let device = on
                .iocds
                .devices
                .iter()
                .find(|d| d.number == n)
                .ok_or_else(|| format!("load profile: device {n:03X} is not in the IOCDS"))?;
            let address = device
                .address
                .ok_or_else(|| format!("device {n:03X} has no S/370 address"))?;
            // CPU 0 loads, through its channel set, set 0 (D55).
            if device.set != 0 {
                return Err(format!(
                    "load profile: device {n:03X} is in channel set {}; the IPL device must be in channel set 0",
                    device.set
                ));
            }
            reset_and_load(on, profile.clear, move |c, mem| {
                c.ipl_at(mem, address, rate)
            })
            .map_err(|e| format!("IPL from {n:03X} failed: {e:?}"))
        }
        (None, Some(control)) => {
            let regions = ferrite_media::ldipl::load(&dir.resolve(control))
                .map_err(|e| format!("{control}: {e}"))?;
            if !ferrite_media::ldipl::fits(&regions, on.machine.mem.size()) {
                return Err(format!("{control}: beyond storage"));
            }
            let config = on.machine.configuration().clone();
            reset_and_load(on, profile.clear, move |c, mem| {
                // Any load is an I/O-system reset too (GA22-7000-10, pp.
                // 4-31, 4-34), as `ipl_at` does it.
                config.io().reset();
                // A load closes X'75''s sockets.
                config.reset_tcpip();
                for r in regions {
                    mem.write(r.address, &r.bytes).expect("within storage");
                }
                let psw = mem.read_u64(0).unwrap().to_be_bytes();
                c.end_load_checked(Psw::from_bytes(psw), rate)
            })
            .map_err(|e| format!("IPL by {control} failed: {e:?}"))
        }
        _ => Err("load profile: give either address or ldipl".into()),
    }
}

/// The resets of a load, and `load` on CPU 0 when they are done: with
/// `clear` a clear reset of the configuration ([`clear_reset`]), otherwise
/// an initial CPU reset of CPU 0 and a CPU reset of the others (p. 4-36).
/// The I/O-system reset is `load`'s. Who stopped a CPU before is forgotten,
/// as after a system reset, whether the load succeeds or not: every CPU
/// has been reset. A failure is noted in [`PoweredOn::load_failed`].
fn reset_and_load<T: Send + 'static, E: Send + 'static>(
    on: &mut PoweredOn,
    clear: bool,
    load: impl FnOnce(&mut Cpu, &MainStorage) -> Result<T, E> + Send + 'static,
) -> Result<T, E> {
    on.stopped_by.fill(None);
    let config = on.machine.configuration().clone();
    let loaded = on.machine.with_all_cpus_then(
        move |c, mem| {
            if clear {
                clear_cpu(c, mem);
            } else if c.cpu_address == 0 {
                c.reset(Reset::InitialCpu);
            } else {
                c.reset(Reset::Cpu);
            }
        },
        0,
        move |c, mem| {
            if clear {
                clear_rest(&config, mem);
            }
            load(c, mem)
        },
    );
    on.load_failed = loaded.is_err();
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(device: u16, above: bool) -> Shadowed {
        Shadowed {
            device,
            written: format!("d{device:03X}_1").into(),
            base: format!("d{device:03X}").into(),
            above,
        }
    }

    #[test]
    fn the_disks_with_shadow_files_in_one_line() {
        let told = |disks: &[Shadowed]| -> Vec<String> {
            let notes = shadow_notes(disks);
            notes.iter().map(ToString::to_string).collect()
        };
        assert!(told(&[]).is_empty());
        let alone = "FE0110I device 150: d150_1 is written, d150 and its shadow files read";
        assert_eq!(told(&[disk(0x150, false)]), [alone]);
        let two = "FE0110I 2 disks write their shadow files, their images are only read: 151 25A";
        // A further shadow file above a read-only one keeps its line.
        let disks = [disk(0x150, true), disk(0x151, false), disk(0x25A, false)];
        assert_eq!(told(&disks), [alone, two]);
        assert_eq!(told(&disks[..2]).len(), 2);
    }

    /// A file system with room for so many bytes.
    #[derive(Clone, Default)]
    struct Disk {
        room: Arc<AtomicUsize>,
        file: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let n = bytes.len().min(self.room.load(Ordering::Relaxed));
            if n == 0 {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            self.room.fetch_sub(n, Ordering::Relaxed);
            self.file.lock().unwrap().extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Disk {
        fn new(room: usize) -> Self {
            let disk = Self::default();
            disk.room.store(room, Ordering::Relaxed);
            disk
        }

        fn text(&self) -> String {
            String::from_utf8(self.file.lock().unwrap().clone()).unwrap()
        }
    }

    /// Two chained commands at X'100', each with a line of its own.
    fn two(device: &mut dyn Device, command: u8, lines: [&str; 2]) -> ferrite_ccw::Start {
        let mem = ferrite_mem::MainStorage::new(64 * 1024);
        for (i, line) in (0u64..).zip(lines) {
            let bytes = ferrite_media::ebcdic::encode(line);
            let at = 0x2000 + i * 0x100;
            mem.write(at, &bytes).unwrap();
            let flags = if i == 0 { 0x60 } else { 0x20 };
            let ccw = u64::from(command) << 56 | at << 32 | flags << 24 | bytes.len() as u64;
            mem.write(0x100 + 8 * i, &ccw.to_be_bytes()).unwrap();
        }
        ferrite_ccw::start(&mem, 0x100, device)
    }

    /// The disk is full in the middle of the first line: its command ends
    /// as it does, the chained one is refused and gives no output. A flush
    /// without room tells the failure and keeps the rest; with room for a
    /// part it writes that part; with room for all the device is ready,
    /// presents device end, and the file has each byte once.
    fn full_and_room_again(device: &mut dyn Device, disk: &Disk, command: u8) {
        let ferrite_ccw::Start::Completed(c) = two(device, command, ["FIRST", "SECOND"]) else {
            panic!("not started");
        };
        // The CCW after the refused one, and its status alone.
        assert_eq!(
            (c.ccw_address, c.unit),
            (0x110, ferrite_ccw::unit::UNIT_CHECK)
        );
        assert_eq!(disk.text(), "FI");
        let f = device.flush(None);
        let failure = f.failure.unwrap();
        assert_eq!(failure.effect, Effect::InterventionRequired);
        assert!(failure.error.starts_with("out.txt: "), "{failure:?}");
        assert!(f.oldest.is_some() && !f.ready);
        disk.room.store(2, Ordering::Relaxed);
        assert!(device.flush(None).failure.is_some());
        assert_eq!(disk.text(), "FIRS");
        assert_eq!(device.status(), None);
        disk.room.store(1000, Ordering::Relaxed);
        let ready = Flushed {
            ready: true,
            ..Flushed::default()
        };
        assert_eq!(device.flush(None), ready);
        assert_eq!(disk.text(), "FIRST\n");
        assert_eq!(device.status(), Some(ferrite_ccw::unit::DEVICE_END));
        assert_eq!(device.flush(None), Flushed::default());
        two(device, command, ["SECOND", "THIRD"]);
        assert_eq!(disk.text(), "FIRST\nSECOND\nTHIRD\n");
    }

    #[test]
    fn output_that_cannot_be_written_is_kept_and_the_device_not_ready() {
        let disk = Disk::new(2);
        let file = OutputFile::new(disk.clone(), "out.txt".into());
        let printer = Printer::default();
        full_and_room_again(&mut PrintFile { printer, file }, &disk, 0x09);
        let disk = Disk::new(2);
        let file = OutputFile::new(disk.clone(), "out.txt".into());
        let printer = Ibm3211::default();
        full_and_room_again(&mut PrintFile { printer, file }, &disk, 0x09);
        for model in [PunchModel::Ibm2540, PunchModel::Ibm3525] {
            let disk = Disk::new(2);
            let file = OutputFile::new(disk.clone(), "out.txt".into());
            let mut punch = PunchFile {
                punch: CardPunch::new(model),
                file: Some((file, DeckFormat::Text)),
            };
            full_and_room_again(&mut punch, &disk, 0x01);
        }
    }

    /// A 3287's printout that the disk takes in part ends as it does, and
    /// its next command is refused until the file has it all, once.
    #[test]
    fn a_printout_of_a_3287_that_cannot_be_written_is_kept() {
        const END: u8 = ferrite_ccw::unit::CHANNEL_END | ferrite_ccw::unit::DEVICE_END;
        let disk = Disk::new(2);
        let mut device = PrintFile {
            printer: Ibm3287::new(DisplayUnit::D, ibm3287::Settings::default()),
            file: OutputFile::new(disk.clone(), "out.txt".into()),
        };
        // Erase/Write: the WCC with Start Print, the text, EM.
        let print = |device: &mut dyn Device, text: &str| {
            let mem = ferrite_mem::MainStorage::new(64 * 1024);
            let stream = [&[0x48][..], &ferrite_media::ebcdic::encode(text), &[0x19]].concat();
            mem.write(0x2000, &stream).unwrap();
            let ccw = 0x05u64 << 56 | 0x2000u64 << 32 | 0x20 << 24 | stream.len() as u64;
            mem.write(0x100, &ccw.to_be_bytes()).unwrap();
            ferrite_ccw::start(&mem, 0x100, device)
        };
        let ferrite_ccw::Start::Completed(c) = print(&mut device, "REPORT") else {
            panic!("not started");
        };
        assert_eq!(c.unit | c.deferred.map_or(0, |(_, s)| s), END);
        assert_eq!(disk.text(), "RE");
        assert!(matches!(
            print(&mut device, "NEXT"),
            ferrite_ccw::Start::Rejected {
                unit: ferrite_ccw::unit::UNIT_CHECK,
                ..
            }
        ));
        assert!(device.flush(None).failure.is_some());
        disk.room.store(1000, Ordering::Relaxed);
        assert!(device.flush(None).ready);
        assert_eq!(device.status(), Some(ferrite_ccw::unit::DEVICE_END));
        print(&mut device, "NEXT");
        assert_eq!(disk.text(), "REPORT\nNEXT\n");
    }

    #[test]
    fn the_message_says_what_the_device_does_meanwhile() {
        let failure = |effect| Failure {
            error: "disk full".to_owned(),
            effect,
        };
        let dasd = medium(0x190, Some(&failure(Effect::EquipmentCheck))).to_string();
        assert!(dasd.contains("commands end with equipment check"), "{dasd}");
        let printer = medium(0x00E, Some(&failure(Effect::InterventionRequired))).to_string();
        assert!(printer.starts_with("FE0505E 00E: "), "{printer}");
        assert!(printer.contains("the device is not ready"), "{printer}");
    }
}
