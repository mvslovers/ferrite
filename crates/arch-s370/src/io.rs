//! The S/370 channel frontend: the I/O instructions (GA22-7000-10,
//! chapter 13), I/O interruptions (pp. 13-60 to 13-62, 6-13, 6-14), and
//! CONNECT and DISCONNECT CHANNEL SET of the channel-set-switching
//! facility (pp. 10-4 to 10-6).
//!
//! Channels and their devices are attached to an [`Io`] configuration,
//! which the CPU holds. Channel programs run when they are started
//! ([`ferrite_ccw::start`]); their ending, and a device end that the
//! device presents later, occur at times of the TOD clock: with the
//! mechanical times of the devices in virtual time, at once in the
//! real-time mode, which models no device times (D38, [`Io::untimed`]).
//! Until then the
//! subchannel or the device is working, then it has an interruption
//! condition pending. A program that waits at a command for its device,
//! as a console read for the operator's input, keeps the subchannel
//! working until the device is signalled and has what it waited for
//! ([`ferrite_ccw::resume`]), or until HALT I/O or HALT DEVICE ends it.
//! A program whose device left its commit to the writer of its control
//! unit ([`Start::Owed`]) has run to its end, and its ending is owed: the
//! subchannel is working, as for an ending whose time has not come, until
//! the writer signals and the device has the outcome
//! ([`Device::committed`]); the CPU that started it goes on meanwhile.
//! Every subchannel belongs to one device, as on
//! multiplexer channels. A channel that does not exist is not operational:
//! condition code 3 ("Condition-Code Settings for I/O States and
//! Functions", p. 13-13).
//!
//! Model choice, as on the oracle: the configuration has four channel sets,
//! addresses 0 to 3. A channel belongs to one set (D55: the set of its
//! path in the IOCP); set k is connected to CPU k initially (D51), and only
//! the CPU a set is connected to starts I/O at its channels and takes
//! their interruptions (pp. 4-38, 4-43, 4-44). Channel numbers may be in
//! more than one set: channel n of set 0 and channel n of set 1 are
//! different channels.
//!
//! The locks (D80): the channels of a channel set, with the state of
//! their subchannels, are behind the set's lock; a device is behind its
//! control unit's ([`ControlUnit`]). The order is the set, then the
//! control unit. No two sets are locked at once, so that two CPUs with a
//! channel set each do not wait for one another. A CPU asks the devices
//! of the set connected to it ([`Io::poll`]); those of a set connected
//! to no CPU are asked when it is connected.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ferrite_ccw::{
    Access, Compact, Completion, ControlUnit, Device, Failure, Idaws, Start, Waiting,
};
use ferrite_mem::MainStorage;

use crate::compare::{Referenced, Source};
use crate::cpu::{Cpu, Exec, RateControl, Reset, RunState};
use crate::mp::Configuration;
use crate::psw::Psw;

/// The number of channel sets (p. 10-4: the channel-set address is bits
/// 16-31; a set above them is not operational).
const CHANNEL_SETS: u16 = 4;

/// In the table of connections: the channel set is connected to no CPU.
const NOT_CONNECTED: u32 = u32::MAX;

/// CR0 bit 0: block-multiplexing control (p. 13-5).
const CR0_BLOCK_MULTIPLEXING: u32 = 0x8000_0000;

/// How long a change a device keeps of its medium in storage waits at
/// most before it is written to the medium.
pub const WRITE_BACK_AGE: Duration = Duration::from_secs(1);

/// No write-back is due: no channel program ran since the last one.
const NOT_DUE: u64 = u64::MAX;

/// The compactors of a control unit's devices, each with its device's I/O
/// address ([`Io::compactors`]).
pub type Compactors = Vec<(u16, Arc<dyn Compact>)>;

/// The type of a channel, as stored by STORE CHANNEL ID (p. 13-32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelType {
    /// Selector channel.
    Selector = 0,
    /// Byte-multiplexer channel.
    ByteMultiplexer = 1,
    /// Block-multiplexer channel.
    BlockMultiplexer = 2,
}

/// A device on a channel: its control unit and its unit address there
/// (whoever works with the device holds its control unit meanwhile,
/// [`ControlUnit::device`]); the ending of its program in the
/// subchannel, and the status the device presents later, with the
/// TOD-clock values at which they occur; or the program that waits for
/// the device.
struct Attached {
    unit: Arc<ControlUnit>,
    address: u8,
    ending: Option<(u64, Completion)>,
    device_end: Option<(u64, u8)>,
    waiting: Option<Waiting>,
    /// The ending of a program that ran to its end and whose device has
    /// not committed yet ([`Start::Owed`]): it occurs when the device has
    /// the outcome.
    owed: Option<Completion>,
    /// The TOD-clock value at which the program that waits ends by
    /// itself if nothing comes ([`Device::timer`]).
    until: Option<u64>,
    /// Writes to the device's medium failed at the last write-back.
    failing: bool,
    /// The TOD-clock value from which the program that waits has the
    /// interruption condition of its program-controlled interruption
    /// pending ([`Waiting::pci`]; D164).
    pci: Option<u64>,
    /// The channel programs started on the device at this address
    /// ([`Io::starts`]).
    starts: Arc<AtomicU64>,
}

/// The state of a subchannel or a device at a time (p. 13-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State<T> {
    Available,
    Working,
    Pending(T),
}

impl Attached {
    fn subchannel(&self, now: u64) -> State<Completion> {
        match self.ending {
            None if self.waiting.is_some() || self.owed.is_some() => State::Working,
            None => State::Available,
            Some((at, _)) if at > now => State::Working,
            Some((_, c)) => State::Pending(c),
        }
    }

    fn device_state(&self, now: u64) -> State<u8> {
        match self.device_end {
            None => State::Available,
            Some((at, _)) if at > now => State::Working,
            Some((_, status)) => State::Pending(status),
        }
    }

    /// The next time at which a condition arises.
    fn next_event(&self, now: u64) -> Option<u64> {
        let ending = self.ending.map(|(at, _)| at);
        let device = self.device_end.map(|(at, _)| at);
        let pci = self.pci.filter(|_| self.waiting.is_some());
        [ending, device, pci]
            .into_iter()
            .flatten()
            .filter(|&t| t > now)
            .min()
    }

    /// The timer of the program that waits, if it has one.
    fn timer(&self) -> Option<u64> {
        self.waiting.and(self.until)
    }

    /// The program-controlled interruption of the program that waits,
    /// pending at `now` while the subchannel works (p. 13-44; D164).
    fn pci(&self, now: u64) -> Option<Completion> {
        self.pci
            .filter(|&at| at <= now)
            .and(self.waiting)
            .and_then(|w| w.pci())
    }

    /// The interruption condition at `now`: the ending of the program,
    /// the program-controlled interruption of a program that waits, then
    /// the later device status, with the CCW address and count zero (p.
    /// 13-76).
    fn condition(&self, now: u64) -> Option<Completion> {
        match (self.subchannel(now), self.ending) {
            (State::Pending(c), _) => Some(c),
            (_, Some(_)) => None,
            _ if self.pci(now).is_some() => self.pci(now),
            _ => match self.device_state(now) {
                State::Pending(unit) => Some(Completion {
                    unit,
                    ..Completion::default()
                }),
                _ => None,
            },
        }
    }

    /// The program ended at `now`: its ending, and the device end that
    /// follows, become due.
    fn ended(&mut self, now: u64, started: Start) {
        self.waiting = None;
        // A program that waits with a PCI recognized has its condition
        // pending from now, from the channel's side, the earlier time kept
        // when it was not yet presented (p. 13-44, "as early as
        // immediately upon the initiation"; D164). A program that ends
        // carries a PCI not presented in its ending: one interruption.
        let pci = self.pci.take();
        let c = match started {
            Start::Waiting(w) => {
                self.waiting = Some(w);
                self.pci = w.pci().map(|_| pci.unwrap_or(now));
                self.until = self.unit.device(self.address).timer(now);
                return;
            }
            // The ending occurs when the device has committed
            // ([`Self::committed`]).
            Start::Owed(c) => {
                self.owed = Some(c);
                return;
            }
            Start::Completed(c) => c,
            // Only initial selection ends so, which a resumed program is
            // past ([`ferrite_ccw::resume`]).
            Start::Rejected { unit, channel } => Completion {
                unit,
                channel,
                ..Completion::default()
            },
            Start::Immediate {
                unit,
                channel,
                deferred,
            } => Completion {
                unit,
                channel,
                deferred,
                ..Completion::default()
            },
        };
        let at = now + c.delay;
        self.ending = Some((at, c));
        self.device_end = c.deferred.map(|(later, unit)| (at + later, unit));
    }

    /// The device committed what the program whose ending is owed did,
    /// with `failed` as its unit status if it could not: the ending
    /// occurs at `now`.
    fn committed(&mut self, now: u64, failed: Option<u8>) {
        if let Some(mut c) = self.owed.take() {
            c.unit |= failed.unwrap_or(0);
            self.ended(now, Start::Completed(c));
        }
    }

    /// The I/O-system reset of the subchannel: no condition, no program.
    /// The commit of a program whose ending was owed is not undone: the
    /// device has its outcome when it is next used.
    fn reset(&mut self) {
        self.ending = None;
        self.device_end = None;
        self.waiting = None;
        self.owed = None;
        self.pci = None;
    }

    /// Clears the condition presented. The program-controlled
    /// interruption of a program that waits is cleared, and the program
    /// goes on without it: its ending does not carry it (p. 13-44).
    fn clear(&mut self, now: u64) {
        if matches!(self.subchannel(now), State::Pending(_)) {
            self.ending = None;
        } else if self.pci(now).is_some() {
            self.pci = None;
            if let Some(w) = self.waiting.as_mut() {
                w.pci_presented();
            }
        } else {
            self.device_end = None;
        }
    }
}

/// A channel and its devices by unit address.
struct Channel {
    kind: ChannelType,
    devices: BTreeMap<u8, Attached>,
}

/// The channels of a channel set by channel number: the frontend's state
/// of the set, behind the set's lock.
#[derive(Default)]
struct ChannelSet {
    channels: BTreeMap<u8, Channel>,
}

impl ChannelSet {
    /// The device at an I/O address.
    fn device(&mut self, address: u16) -> Option<&mut Attached> {
        self.channels
            .get_mut(&((address >> 8) as u8))
            .and_then(|c| c.devices.get_mut(&(address as u8)))
    }
}

/// A configuration: its channel sets, and what the CPUs look at before
/// each instruction without borrowing them.
struct Shared {
    /// The channel sets, each behind a lock of its own.
    sets: [Mutex<ChannelSet>; CHANNEL_SETS as usize],
    /// The I/O addresses whose devices are traced when attached.
    trace: Mutex<std::collections::BTreeSet<u16>>,
    /// Some I/O address is traced.
    tracing: AtomicBool,
    /// The control units of the devices attached, each once.
    units: Mutex<Vec<Arc<ControlUnit>>>,
    /// For each channel set: a device may have status of its own to
    /// present (see [`Io::signal`]), and the set's devices were not asked
    /// since.
    signalled: [AtomicBool; CHANNEL_SETS as usize],
    /// For each channel set, the earliest timer of the programs that wait
    /// for their devices ([`Device::timer`]), or [`NOT_DUE`]: then the
    /// devices are asked, whatever the CPU's masks. It may be earlier than
    /// any, after a program stopped waiting; the devices are then asked
    /// once more.
    timers: [AtomicU64; CHANNEL_SETS as usize],
    /// Counts the changes of the subchannels' and devices' conditions, so
    /// that a CPU can keep what it last found ([`IoSummary`]).
    generation: AtomicU64,
    /// For each channel set, the address of the CPU it is connected to, or
    /// [`NOT_CONNECTED`] (pp. 2-6, 4-43, 4-44).
    connections: [AtomicU32; CHANNEL_SETS as usize],
    /// The number of CPUs: channel set k has CPU k as its home CPU if k is
    /// less (D51).
    cpus: AtomicU32,
    /// The channels have 24-bit IDAWs, the standard facility
    /// `31-bit-idaws` removed (D137); else 31-bit IDAWs.
    idaws24: AtomicBool,
    /// The thread of each CPU that runs on one (by CPU address), to wake
    /// it when something is pending for it.
    threads: Mutex<Vec<Option<std::thread::Thread>>>,
    /// By CPU address: the CPU was woken since its thread last asked
    /// ([`Io::woken`]).
    woken: [AtomicBool; crate::mp::MAX_CPUS as usize],
    /// The devices take their mechanical times (feed cycles, print and
    /// carriage motion, seeks, rewinds) before device end: in virtual
    /// time, not in the real-time mode ([`Io::untimed`]).
    timed: AtomicBool,
    /// The disks keep their rotation in virtual time: a channel program
    /// starts where the time base puts the disk's track under its heads
    /// (D232 Q1 (b)). Off unless the configuration asks for it
    /// ([`Io::rotate`]); without the devices' times ([`Io::untimed`])
    /// the disks do not rotate.
    rotating: AtomicBool,
    /// The host time from which [`Self::write_back_due`] counts.
    epoch: Instant,
    /// When the devices' changes are next to be written back, in
    /// nanoseconds after `epoch`; [`NOT_DUE`] if none can be held.
    write_back_due: AtomicU64,
    /// There may be a change that no write-back has tried to write: a
    /// channel program ran since the last write-back of everything began,
    /// or that one left something whose write did not fail. Without, what
    /// is left are writes that failed: they are tried again when they are
    /// due, not at every wait of a CPU.
    untried: AtomicBool,
    /// The devices' compactors were taken ([`Io::compactors`]): writers
    /// pack what the devices wrote to their media unpacked, and the CPUs
    /// leave that to them.
    writers: AtomicBool,
    /// The channel programs started at each I/O address, by channel set
    /// and address, kept from its first device on ([`Io::starts`]).
    starts: Mutex<BTreeMap<(u16, u16), Arc<AtomicU64>>>,
    /// Those of all ([`Io::io_starts`]).
    io_starts: AtomicU64,
}

/// A uniprocessor's configuration: no channels yet, channel set 0
/// connected to CPU 0, the other sets disconnected.
impl Default for Shared {
    fn default() -> Self {
        Self {
            sets: std::array::from_fn(|_| Mutex::default()),
            trace: Mutex::default(),
            tracing: AtomicBool::new(false),
            units: Mutex::default(),
            signalled: std::array::from_fn(|_| AtomicBool::new(false)),
            timers: std::array::from_fn(|_| AtomicU64::new(NOT_DUE)),
            generation: AtomicU64::new(0),
            connections: std::array::from_fn(|k| {
                AtomicU32::new(if k == 0 { 0 } else { NOT_CONNECTED })
            }),
            cpus: AtomicU32::new(1),
            idaws24: AtomicBool::new(false),
            threads: Mutex::default(),
            woken: [const { AtomicBool::new(false) }; crate::mp::MAX_CPUS as usize],
            timed: AtomicBool::new(true),
            rotating: AtomicBool::new(false),
            epoch: Instant::now(),
            write_back_due: AtomicU64::new(NOT_DUE),
            untried: AtomicBool::new(false),
            writers: AtomicBool::new(false),
            starts: Mutex::default(),
            io_starts: AtomicU64::new(0),
        }
    }
}

/// What a CPU last found when it looked for an I/O interruption
/// condition: none for the channels it was enabled for, as of a
/// generation of the configuration and the CPU's masks (EC mode, system
/// mask, CR2), until a time. While they hold, the CPU need not look again.
/// It is a cache and takes no part in comparisons of CPU states.
#[derive(Clone, Debug)]
pub struct IoSummary {
    generation: Cell<u64>,
    masks: Cell<u64>,
    next: Cell<u64>,
}

impl Default for IoSummary {
    /// Nothing found yet: no generation matches.
    fn default() -> Self {
        Self {
            generation: Cell::new(u64::MAX),
            masks: Cell::new(0),
            next: Cell::new(0),
        }
    }
}

impl PartialEq for IoSummary {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for IoSummary {}

/// The index of `31-bit-idaws` in the facility catalogue.
static IDAWS_31: std::sync::LazyLock<Option<u8>> = std::sync::LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "31-bit-idaws")
        .map(|f| f.index)
});

/// The format of the channels' IDAWs with the facilities `facilities`:
/// 31-bit with `31-bit-idaws` installed, else 24-bit (GA22-7000-10, pp.
/// 13-45, 13-46; D137).
pub(crate) fn idaws_of(facilities: &crate::FacilitySet) -> Idaws {
    if IDAWS_31.is_some_and(|i| facilities.contains(i)) {
        Idaws::Bits31
    } else {
        Idaws::Bits24
    }
}

/// The io compares of the CPU on whose thread a channel program runs
/// (D218 Q2, Q4 (b)): its copy's ([`crate::compare::Local`]), every io
/// compare's number and absolute address, whatever CPU it names; none
/// while no io compare is set, and the channel then looks at nothing.
#[derive(Clone, Copy)]
pub(crate) struct IoCompares<'a>(Option<(&'a Configuration, &'a [(usize, u32)])>);

impl<'a> IoCompares<'a> {
    /// No io compares.
    #[cfg(test)]
    pub(crate) const NONE: Self = Self(None);

    /// The io compares of the CPU `cpu`'s copy.
    pub(crate) fn of(cpu: &'a Cpu) -> Self {
        Self((!cpu.tests.io.is_empty()).then_some((&cpu.config, cpu.tests.io.as_slice())))
    }

    /// What looks at the references of the program of the device at the
    /// I/O address `address` of the channel set `set`, if a compare is
    /// set.
    fn watch(self, set: u16, address: u16) -> Option<IoWatch<'a>> {
        self.0.map(|(config, compares)| IoWatch {
            config,
            compares,
            source: Source::Device { set, address },
        })
    }
}

/// The references of a device's channel program compared with the io
/// compares (D218 Q2): a compare matches a reference that includes its
/// byte, and the configuration takes the match
/// ([`Configuration::io_matched`]).
struct IoWatch<'a> {
    config: &'a Configuration,
    compares: &'a [(usize, u32)],
    /// The device whose program it is.
    source: Source,
}

impl ferrite_ccw::Watch for IoWatch<'_> {
    fn referenced(&self, at: u32, len: u32, access: Access) {
        for &(n, address) in self.compares {
            if address.wrapping_sub(at) < len {
                let referenced = match access {
                    Access::Store => Referenced::IoRead,
                    Access::Fetch => Referenced::IoWrite,
                    Access::Ccw => Referenced::Ccw,
                    Access::Idaw => Referenced::Idaw,
                };
                self.config.io_matched(n, self.source, referenced, address);
            }
        }
    }
}

/// The watch of `watch`, as the channel takes it.
fn watching<'w>(watch: &'w Option<IoWatch<'_>>) -> Option<&'w dyn ferrite_ccw::Watch> {
    watch.as_ref().map(|w| w as &dyn ferrite_ccw::Watch)
}

/// The I/O configuration of a CPU, shared by the CPUs of a configuration.
#[derive(Clone, Default)]
pub struct Io(Arc<Shared>);

impl fmt::Debug for Io {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list: Vec<((u16, u8), Vec<u8>)> = Vec::new();
        for set in 0..CHANNEL_SETS {
            let config = self.set(set);
            for (n, c) in &config.channels {
                list.push(((set, *n), c.devices.keys().copied().collect()));
            }
        }
        f.debug_tuple("Io").field(&list).finish()
    }
}

/// The configuration is shared by the CPUs, each on its thread.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<Io>();
};

/// Configurations are equal when they are the same configuration.
impl PartialEq for Io {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Io {}

impl Io {
    /// The channels of the channel set `set`, locked. A panic while they
    /// were locked leaves them as they were. No other set is locked
    /// meanwhile.
    fn set(&self, set: u16) -> MutexGuard<'_, ChannelSet> {
        self.0.sets[usize::from(set)]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The control units, locked.
    fn units(&self) -> MutexGuard<'_, Vec<Arc<ControlUnit>>> {
        self.0.units.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The control units of the devices attached, each once, in the order
    /// in which their first devices were attached.
    pub fn control_units(&self) -> Vec<Arc<ControlUnit>> {
        self.units().clone()
    }

    /// Attaches `device` with the I/O address `address` (channel number in
    /// bits 0-7, unit address in bits 8-15) in channel set 0; the channel is
    /// created with the given type if it does not exist. The device has a
    /// control unit of its own ([`Self::attach_to`] gives it one with
    /// others).
    pub fn attach(&self, address: u16, kind: ChannelType, device: Box<dyn Device>) {
        self.attach_in(0, address, kind, device);
    }

    /// Attaches `device` with the I/O address `address` in the channel set
    /// `set` (0 to 3), as [`Self::attach`] does in set 0.
    ///
    /// # Panics
    ///
    /// If the set does not exist.
    pub fn attach_in(&self, set: u16, address: u16, kind: ChannelType, device: Box<dyn Device>) {
        self.attach_to(set, address, kind, &ControlUnit::new(None), device);
    }

    /// Attaches `device` with the I/O address `address` in the channel set
    /// `set`, as [`Self::attach_in`] does, as a device of the control unit
    /// `control` at the unit address of `address`. The devices of one
    /// control unit are worked with one at a time.
    ///
    /// # Panics
    ///
    /// If the set does not exist.
    pub fn attach_to(
        &self,
        set: u16,
        address: u16,
        kind: ChannelType,
        control: &Arc<ControlUnit>,
        device: Box<dyn Device>,
    ) {
        assert!(set < CHANNEL_SETS, "channel sets 0 to {}", CHANNEL_SETS - 1);
        let (channel, unit) = ((address >> 8) as u8, address as u8);
        let device: Box<dyn Device> = if self.traced(address) {
            Box::new(ferrite_ccw::Trace { address, device })
        } else {
            device
        };
        let mut config = self.set(set);
        self.changed();
        let devices = &mut config
            .channels
            .entry(channel)
            .or_insert_with(|| Channel {
                kind,
                devices: BTreeMap::new(),
            })
            .devices;
        // A device attached where one is replaces it: that one leaves its
        // control unit.
        if let Some(old) = devices.remove(&unit) {
            old.unit.detach(old.address);
        }
        control.attach(unit, device);
        // A device attached anew at the address goes on with its count.
        let starts = Arc::clone(
            self.0
                .starts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry((set, address))
                .or_default(),
        );
        devices.insert(
            unit,
            Attached {
                unit: Arc::clone(control),
                address: unit,
                ending: None,
                device_end: None,
                waiting: None,
                owed: None,
                until: None,
                failing: false,
                pci: None,
                starts,
            },
        );
        let mut units = self.units();
        units.retain(|u| !u.units().is_empty());
        if !units.iter().any(|u| Arc::ptr_eq(u, control)) {
            units.push(Arc::clone(control));
        }
    }

    /// The channel programs started at the I/O address `address` of the
    /// channel set `set` since the configuration was made (D249's
    /// `starts`), or none if no device was attached there. Counted: each
    /// START I/O and START I/O FAST RELEASE that found the subchannel and
    /// the device available and so selected the device to start the
    /// program, whatever came of it (condition code 0, or 1 with the
    /// status of a program that ended or was rejected at its first
    /// command); and each load from the device. Not counted: TEST I/O,
    /// HALT I/O and the like; a START I/O answered with condition code 2,
    /// with 1 and busy, or with 3; the commands a program chains.
    ///
    /// A device attached anew at the address goes on with the count of the
    /// one before. A drive of another CPC (D135) counts the programs this
    /// configuration's CPUs started on it.
    pub fn starts(&self, set: u16, address: u16) -> Option<u64> {
        self.0
            .starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(set, address))
            .map(|n| n.load(Ordering::Relaxed))
    }

    /// The channel programs started on all devices since the configuration
    /// was made (D249's `io_starts`): the sum of their
    /// [`starts`](Self::starts).
    pub fn io_starts(&self) -> u64 {
        self.0.io_starts.load(Ordering::Relaxed)
    }

    /// A channel program is started on `d` ([`Self::starts`]).
    fn started(&self, d: &Attached) {
        d.starts.fetch_add(1, Ordering::Relaxed);
        self.0.io_starts.fetch_add(1, Ordering::Relaxed);
    }

    /// The system reset of the I/O (pp. 4-34, 4-43, 4-44), as by a system
    /// reset or a load on any CPU: the I/O-system reset of all channels,
    /// whose interruption conditions are cleared and whose devices are
    /// reset, and each channel set connected to its home CPU if it has
    /// one, or else disconnected.
    pub fn reset(&self) {
        self.reset_channels(None);
        self.connect_home();
    }

    /// The I/O-system reset of the channels connected to the CPU at `cpu`,
    /// as by a program reset or an initial program reset of that CPU (pp.
    /// 4-34, 4-43); the channels of other CPUs go on.
    pub(crate) fn reset_connected(&self, cpu: u16) {
        if let Some(set) = self.set_of(cpu) {
            self.reset_channels(Some(set));
        }
    }

    /// The I/O-system reset of the channels of one channel set, or of all.
    fn reset_channels(&self, set: Option<u16>) {
        for s in (0..CHANNEL_SETS).filter(|s| set.is_none_or(|set| *s == set)) {
            let mut config = self.set(s);
            self.changed();
            for channel in config.channels.values_mut() {
                for attached in channel.devices.values_mut() {
                    attached.reset();
                    attached.unit.device(attached.address).reset();
                }
            }
        }
        // A device signalled while it had a condition pending is asked now.
        self.signal();
    }

    /// The configuration has `cpus` CPUs, with the addresses 0 to n-1;
    /// each channel set is connected to its home CPU (D51).
    pub(crate) fn set_cpus(&self, cpus: u16) {
        self.0.cpus.store(u32::from(cpus), Ordering::Relaxed);
        self.connect_home();
    }

    /// The format of the channels' IDAWs (GA22-7000-10, pp. 13-45,
    /// 13-46; D137), from the facilities of the configuration.
    pub fn set_idaws(&self, idaws: Idaws) {
        self.0
            .idaws24
            .store(idaws == Idaws::Bits24, Ordering::Relaxed);
    }

    /// The format of the channels' IDAWs.
    fn idaws(&self) -> Idaws {
        if self.0.idaws24.load(Ordering::Relaxed) {
            Idaws::Bits24
        } else {
            Idaws::Bits31
        }
    }

    /// Each channel set connected to its home CPU, or disconnected if it
    /// has none (p. 4-34, subsystem reset, item 3).
    fn connect_home(&self) {
        let cpus = self.0.cpus.load(Ordering::Relaxed);
        for (k, c) in self.0.connections.iter().enumerate() {
            let k = k as u32;
            c.store(if k < cpus { k } else { NOT_CONNECTED }, Ordering::Release);
        }
        self.changed();
    }

    /// The CPU the channel set `set` is connected to, if any.
    pub fn connected(&self, set: u16) -> Option<u16> {
        let c = self.0.connections.get(usize::from(set))?;
        match c.load(Ordering::Acquire) {
            NOT_CONNECTED => None,
            cpu => Some(cpu as u16),
        }
    }

    /// The channel set connected to the CPU at `cpu`, if any.
    pub fn channel_set(&self, cpu: u16) -> Option<u16> {
        (0..CHANNEL_SETS).find(|&set| self.connected(set) == Some(cpu))
    }

    /// The channel set connected to the CPU at `cpu`, whose channels alone
    /// it starts I/O at and takes interruptions from (p. 4-38): its home set
    /// at one look, as is the rule, another one at a search.
    #[inline]
    pub(crate) fn set_of(&self, cpu: u16) -> Option<u16> {
        match self.0.connections.get(usize::from(cpu)) {
            Some(c) if c.load(Ordering::Acquire) == u32::from(cpu) => Some(cpu),
            _ => self.channel_set(cpu),
        }
    }

    /// Connects the channel set `set` to the CPU at `cpu` unless it is
    /// connected to another CPU, whose address is the error.
    fn connect(&self, set: u16, cpu: u16) -> Result<(), u16> {
        let c = &self.0.connections[usize::from(set)];
        let result = match c.compare_exchange(
            NOT_CONNECTED,
            u32::from(cpu),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(now) if now == u32::from(cpu) => Ok(()),
            Err(other) => Err(other as u16),
        };
        self.changed();
        result
    }

    /// Disconnects the channel set `set` if it is connected to the CPU at
    /// `cpu`.
    fn disconnect(&self, set: u16, cpu: u16) {
        let _ = self.0.connections[usize::from(set)].compare_exchange(
            u32::from(cpu),
            NOT_CONNECTED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.changed();
    }

    /// Signals that a device has status of its own to present, such as
    /// attention after an operator action: before the next interruption
    /// or I/O instruction, the devices without pending status are asked
    /// ([`Device::status`]), and the status becomes an interruption
    /// condition, with the CCW address and count zero. The signal does not
    /// say which device: the devices of every channel set are asked, each
    /// set by the CPU it is connected to.
    pub fn signal(&self) {
        for set in 0..CHANNEL_SETS {
            self.0.signalled[usize::from(set)].store(true, Ordering::Release);
            if let Some(cpu) = self.connected(set) {
                self.wake(cpu);
            }
        }
    }

    /// [`Self::signal`] for a device to keep: it does not keep the I/O
    /// system, which holds the device, and signals nothing once the I/O
    /// system is gone (D211; a drive's callback for its interfaces).
    pub fn signaller(&self) -> impl Fn() + Send + Sync + 'static {
        let shared = Arc::downgrade(&self.0);
        move || {
            if let Some(shared) = shared.upgrade() {
                Io(shared).signal();
            }
        }
    }

    /// A condition of a device of the channel set `set` was cleared, or
    /// the device was reset: it may have status of its own to present, and
    /// the set's devices are asked before the next interruption or I/O
    /// instruction of the CPU the set is connected to. That CPU is the one
    /// that says so, so no CPU is woken and no other set is asked.
    fn cleared(&self, set: u16) {
        self.0.signalled[usize::from(set)].store(true, Ordering::Release);
    }

    /// The devices present their endings at once, without the mechanical
    /// times their manuals give (the real-time mode: unthrottled, D38: no
    /// throttle). Device end after channel end stays a condition of its
    /// own. In virtual time the devices take their times.
    pub fn untimed(&self) {
        self.0.timed.store(false, Ordering::Relaxed);
    }

    /// The devices take their times ([`Self::untimed`] was not asked
    /// for).
    #[inline]
    pub(crate) fn timed(&self) -> bool {
        self.0.timed.load(Ordering::Relaxed)
    }

    /// The disks rotate in virtual time (D232 Q1 (b)): each channel
    /// program starts at the time base of the CPU its channel set is
    /// connected to, where a disk has its track's position under the
    /// heads, and its searches, Set Sector and the sectors of Locate
    /// Record wait for the records to come round.
    pub fn rotate(&self) {
        self.0.rotating.store(true, Ordering::Relaxed);
    }

    /// The time base a channel program starts at for the devices that
    /// keep a position in time (D232 Q10): `now` while the disks rotate
    /// ([`Self::rotate`]) and the devices take their times
    /// ([`Self::untimed`] was not asked for); else `None`.
    #[inline]
    pub(crate) fn rotation(&self, now: u64) -> Option<u64> {
        (self.0.timed.load(Ordering::Relaxed) && self.0.rotating.load(Ordering::Relaxed))
            .then_some(now)
    }

    /// `started` as the configuration times it: unchanged in virtual time;
    /// without the delays of its ending and of a device end after it when
    /// the devices are untimed ([`Self::untimed`]).
    pub(crate) fn timing(&self, started: Start) -> Start {
        if self.0.timed.load(Ordering::Relaxed) {
            return started;
        }
        let at_once = |deferred: Option<(u64, u8)>| deferred.map(|(_, unit)| (0, unit));
        match started {
            Start::Completed(c) => Start::Completed(Completion {
                delay: 0,
                deferred: at_once(c.deferred),
                ..c
            }),
            Start::Owed(c) => Start::Owed(Completion {
                delay: 0,
                deferred: at_once(c.deferred),
                ..c
            }),
            Start::Immediate {
                unit,
                channel,
                deferred,
            } => Start::Immediate {
                unit,
                channel,
                deferred: at_once(deferred),
            },
            other => other,
        }
    }

    /// The CPU at `cpu` runs on `thread`: it sleeps there while it waits
    /// or is stopped, and [`Self::wake`] wakes it.
    pub fn set_thread(&self, cpu: u16, thread: std::thread::Thread) {
        let mut threads = self
            .0
            .threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let k = usize::from(cpu);
        if threads.len() <= k {
            threads.resize(k + 1, None);
        }
        threads[k] = Some(thread);
    }

    /// Wakes the thread of the CPU at `cpu`, if it sleeps: something may
    /// be pending for it (an I/O signal, an order of SIGNAL PROCESSOR, a
    /// request of the service element). It is made pending before the
    /// call.
    pub fn wake(&self, cpu: u16) {
        if let Some(woken) = self.0.woken.get(usize::from(cpu)) {
            woken.store(true, Ordering::Release);
        }
        let threads = self
            .0
            .threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(Some(t)) = threads.get(usize::from(cpu)) {
            t.unpark();
        }
    }

    /// Whether the CPU at `cpu` was woken since this was last asked. Its
    /// thread asks right before it sleeps, and looks again at what is
    /// pending instead if so; and right after, before that look, so that
    /// a wake-up brings one look and not two. The unpark of
    /// [`Self::wake`] does not do for that: its token is taken by any
    /// park of the thread, and the host's library may park it as well. On
    /// macOS the first use of a `LazyLock` does, while another thread is
    /// at it.
    pub fn woken(&self, cpu: u16) -> bool {
        self.0
            .woken
            .get(usize::from(cpu))
            .is_some_and(|woken| woken.swap(false, Ordering::AcqRel))
    }

    /// A device was signalled, and the devices of the channel set
    /// connected to the CPU at `cpu` were not asked yet.
    #[cfg(test)]
    #[inline]
    pub(crate) fn signalled(&self, cpu: u16) -> bool {
        self.set_of(cpu)
            .is_some_and(|set| self.0.signalled[usize::from(set)].load(Ordering::Acquire))
    }

    /// The conditions of a subchannel or device may have changed.
    fn changed(&self) {
        self.0.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Asks the devices of the channel set connected to the CPU at `cpu`
    /// for status of their own after a signal, at the time `now`; a CPU
    /// without a channel set asks none. A device with a condition pending or working is asked
    /// when its condition is cleared: presented (`Cpu::clear_io`),
    /// stored by an I/O instruction (condition code 1), or reset, each of
    /// which signals; until then the CPU need not look, and runs its
    /// instructions without stopping for it. A program that waits for its
    /// device goes on if the device no longer waits, and one whose ending
    /// is owed has its ending when the device has committed.
    /// The programs that go on are compared with the CPU's io compares,
    /// `compares`.
    #[inline]
    pub(crate) fn poll(&self, cpu: u16, mem: &MainStorage, now: u64, compares: IoCompares<'_>) {
        let Some(set) = self.set_of(cpu) else { return };
        let k = usize::from(set);
        if self.0.signalled[k].load(Ordering::Acquire)
            || now >= self.0.timers[k].load(Ordering::Acquire)
        {
            self.poll_devices(set, mem, now, compares);
        }
    }

    /// The earliest timer of a program that waits for its device in the
    /// channel set connected to the CPU at `cpu`, or [`NOT_DUE`].
    #[inline]
    pub(crate) fn timers(&self, cpu: u16) -> u64 {
        self.set_of(cpu).map_or(NOT_DUE, |set| {
            self.0.timers[usize::from(set)].load(Ordering::Acquire)
        })
    }

    /// A program in the channel set `set` began to wait with its device's
    /// timer. Called with the set locked.
    fn timer_at(&self, set: u16, at: Option<u64>) {
        if let Some(t) = at {
            self.0.timers[usize::from(set)].fetch_min(t, Ordering::AcqRel);
        }
    }

    #[inline(never)]
    fn poll_devices(&self, set: u16, mem: &MainStorage, now: u64, compares: IoCompares<'_>) {
        let mut config = self.set(set);
        // Cleared before the devices are asked: a signal from another
        // thread while they are asked (the host side of a display, a link
        // to another CPC) is for a device that may have been asked
        // already, and the next poll asks again.
        self.0.signalled[usize::from(set)].store(false, Ordering::Release);
        let mut changed = false;
        let mut timers = NOT_DUE;
        for (&number, channel) in &mut config.channels {
            for (&unit, d) in &mut channel.devices {
                if let Some(w) = d.waiting {
                    // The control unit is held for the device's part.
                    let started = {
                        let mut device = d.unit.device(d.address);
                        d.until = device.timer(now);
                        if device.waiting() {
                            None
                        } else {
                            let watch =
                                compares.watch(set, u16::from(number) << 8 | u16::from(unit));
                            Some(self.timing(ferrite_ccw::resume_watched(
                                mem,
                                w,
                                &mut *device,
                                watching(&watch),
                            )))
                        }
                    };
                    if let Some(started) = started {
                        d.ended(now, started);
                        self.programmed();
                        changed = true;
                    }
                    timers = timers.min(d.timer().unwrap_or(NOT_DUE));
                    continue;
                }
                if d.owed.is_some() {
                    // The writer of the control unit signalled: the
                    // device has the outcome of its commit, or it was
                    // another's signal.
                    let committed = d.unit.device(d.address).committed();
                    if let Some(failed) = committed {
                        d.committed(now, failed);
                        changed = true;
                    }
                    continue;
                }
                // Status a device that holds it itself presented, kept at
                // its I/O address (D161): the device may no longer hold it,
                // as the channel-to-channel adapter's attention after an
                // interface disconnect from the other side (D165).
                if let (None, Some((at, status))) = (d.ending, d.device_end)
                    && at <= now
                {
                    let mut device = d.unit.device(d.address);
                    if device.holds_status() && !device.still_holds(status) {
                        d.device_end = None;
                        changed = true;
                    }
                }
                if d.ending.is_some() || d.device_end.is_some() {
                    continue;
                }
                let (due, status) = {
                    let mut device = d.unit.device(d.address);
                    (device.status_due(now), device.status())
                };
                if let Some(unit) = status {
                    // Its condition cleared, the device is asked again.
                    d.device_end = Some((now, unit));
                    changed = true;
                } else if let Some(at) = due {
                    timers = timers.min(at);
                }
            }
        }
        // Under the set's lock, as each program that begins to wait adds
        // its timer.
        self.0.timers[usize::from(set)].store(timers, Ordering::Release);
        if changed {
            self.changed();
        }
    }

    /// Traces the devices attached from now on at these I/O addresses:
    /// their commands, data and status go to standard error.
    pub fn trace(&self, addresses: impl IntoIterator<Item = u16>) {
        let mut trace = self.0.trace.lock().unwrap_or_else(PoisonError::into_inner);
        trace.extend(addresses);
        self.0.tracing.store(!trace.is_empty(), Ordering::Release);
    }

    /// Whether the I/O address is traced.
    #[inline]
    pub(crate) fn traced(&self, address: u16) -> bool {
        self.0.tracing.load(Ordering::Acquire)
            && self
                .0
                .trace
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&address)
    }

    /// A channel program ran on a device, which may now keep changes of
    /// its medium in storage: they are written back within
    /// [`WRITE_BACK_AGE`]. A write-back that runs meanwhile begins with
    /// nothing due and only brings the time forward at its end
    /// ([`Self::flush_devices`]), so this is not lost.
    #[inline]
    fn programmed(&self) {
        self.started_one();
        if !self.0.untried.load(Ordering::Acquire) {
            self.0.untried.store(true, Ordering::Release);
        }
    }

    /// A start, also one that the device rejected at initial selection:
    /// a write-back comes within [`WRITE_BACK_AGE`]. A rejected one alone
    /// has no wait of a CPU try again what could not be written, as it
    /// changed nothing: a system may poll a device that is not ready.
    #[inline]
    fn started_one(&self) {
        if self.0.write_back_due.load(Ordering::Acquire) == NOT_DUE {
            let due = self.nanos(Instant::now() + WRITE_BACK_AGE);
            self.0.write_back_due.fetch_min(due, Ordering::AcqRel);
        }
    }

    /// Nanoseconds from the epoch to `t`.
    fn nanos(&self, t: Instant) -> u64 {
        t.saturating_duration_since(self.0.epoch).as_nanos() as u64
    }

    /// Writes all the devices keep of their media in storage to the media
    /// (D58), when a CPU waits or stops. The changes of the media's
    /// states since the last write-back, by I/O address: writes began to
    /// fail (the host's error), or work again (none).
    ///
    /// With writers ([`Self::compactors`]) a CPU that waits has nothing
    /// to write: the tracks are in their files since the end of the
    /// programs that changed them, and the writers pack them. What is
    /// left, a track whose write failed and is tried again, has its
    /// time, as after a run ([`Self::write_back_due`]). So has it without
    /// writers, while there is nothing else to write.
    pub fn write_back(&self) -> Vec<(u16, Option<Failure>)> {
        if self.0.writers.load(Ordering::Acquire) || !self.0.untried.load(Ordering::Acquire) {
            return self.write_back_due();
        }
        if self.0.write_back_due.load(Ordering::Acquire) == NOT_DUE {
            return Vec::new();
        }
        self.flush_devices(None, Instant::now()).0
    }

    /// The compactors of the devices that have one ([`Device::compactor`]:
    /// the DASD with compressed images), by control unit, each with its
    /// device's I/O address: for a writer per storage control, which
    /// packs the tracks that channel programs left unpacked in the image
    /// files. From then on the CPUs leave the packing to the writers;
    /// [`Self::flush_all`] still packs all.
    pub fn compactors(&self) -> Vec<Compactors> {
        let mut by_unit: Vec<(Arc<ControlUnit>, Compactors)> = Vec::new();
        for set in 0..CHANNEL_SETS {
            let config = self.set(set);
            for (&channel, c) in &config.channels {
                for (&unit, d) in &c.devices {
                    let Some(compactor) = d.unit.device(d.address).compactor() else {
                        continue;
                    };
                    let address = u16::from(channel) << 8 | u16::from(unit);
                    match by_unit.iter_mut().find(|(u, _)| Arc::ptr_eq(u, &d.unit)) {
                        Some((_, list)) => list.push((address, compactor)),
                        None => by_unit.push((Arc::clone(&d.unit), vec![(address, compactor)])),
                    }
                }
            }
        }
        if !by_unit.is_empty() {
            self.0.writers.store(true, Ordering::Release);
        }
        by_unit.into_iter().map(|(_, list)| list).collect()
    }

    /// After a run of instructions: writes what the devices changed more
    /// than [`WRITE_BACK_AGE`] ago to their media, if that is due, as
    /// [`Self::write_back`] does. Without anything due, one load. Where
    /// only failed writes are left, everything is written: nothing else is
    /// there to hold the CPU up, and what is left then is known to be
    /// failed writes again.
    #[inline]
    pub fn write_back_due(&self) -> Vec<(u16, Option<Failure>)> {
        let due = self.0.write_back_due.load(Ordering::Relaxed);
        if due == NOT_DUE {
            return Vec::new();
        }
        let now = Instant::now();
        if self.nanos(now) < due {
            return Vec::new();
        }
        let before = if self.0.untried.load(Ordering::Acquire) {
            now.checked_sub(WRITE_BACK_AGE)
        } else {
            None
        };
        self.flush_devices(before, now).0
    }

    /// Before the end: writes all the devices keep of their media in
    /// storage to the media, whether due or not. The media whose writes
    /// fail, by I/O address, with the host's error.
    pub fn flush_all(&self) -> Vec<(u16, String)> {
        self.flush_devices(None, Instant::now()).1
    }

    /// The run ends: the devices that send what the program wrote over a
    /// connection send it, until `until` for all of them together
    /// ([`Device::drain`]). The devices with bytes not sent then, by I/O
    /// address. No channel set is locked while they wait.
    pub fn drain_all(&self, until: Instant) -> Vec<(u16, usize)> {
        let mut unsent = Vec::new();
        for set in 0..CHANNEL_SETS {
            let devices: Vec<(u16, Arc<ControlUnit>, u8)> = {
                let config = self.set(set);
                let mut list = Vec::new();
                for (&channel, c) in &config.channels {
                    for (&unit, d) in &c.devices {
                        let address = u16::from(channel) << 8 | u16::from(unit);
                        list.push((address, Arc::clone(&d.unit), d.address));
                    }
                }
                list
            };
            for (address, control, unit) in devices {
                let Some(mut device) = control.find(unit) else {
                    continue;
                };
                let n = device.drain(until);
                if n > 0 {
                    unsent.push((address, n));
                }
            }
        }
        unsent
    }

    /// The run ends, after [`Self::flush_all`] and [`Self::drain_all`]:
    /// the devices close their media ([`Device::close`]), whatever threads
    /// of the run still hold them, as the process ends without dropping
    /// them. The media whose close fails, by I/O address, with the host's
    /// error. No channel set is locked while they close.
    pub fn close_all(&self) -> Vec<(u16, String)> {
        self.close_each(|_| {})
    }

    /// [`Self::close_all`], telling `closed` each device's I/O address
    /// once its close has returned, so that what is not closed yet can be
    /// named while a close hangs (D183).
    pub fn close_each(&self, mut closed: impl FnMut(u16)) -> Vec<(u16, String)> {
        let mut failed = Vec::new();
        for set in 0..CHANNEL_SETS {
            let devices: Vec<(u16, Arc<ControlUnit>, u8)> = {
                let config = self.set(set);
                let mut list = Vec::new();
                for (&channel, c) in &config.channels {
                    for (&unit, d) in &c.devices {
                        let address = u16::from(channel) << 8 | u16::from(unit);
                        list.push((address, Arc::clone(&d.unit), d.address));
                    }
                }
                list
            };
            for (address, control, unit) in devices {
                let Some(mut device) = control.find(unit) else {
                    continue;
                };
                if let Some(e) = device.close() {
                    failed.push((address, e));
                }
                closed(address);
            }
        }
        failed
    }

    /// Has the devices write what was changed before `before` (or all),
    /// and makes the next write-back due when the oldest change left
    /// reaches [`WRITE_BACK_AGE`]; one that is that old already (a write
    /// that failed) is tried again after that time from now. The changes
    /// of the media's states, and the media whose writes fail.
    ///
    /// A device writes with its control unit held and no channel set
    /// locked: meanwhile the CPUs go on with the devices of other
    /// control units. A CPU that asks its set's devices after a signal
    /// waits for a control unit that writes, as for any that is held.
    #[inline(never)]
    #[allow(clippy::type_complexity)]
    fn flush_devices(
        &self,
        before: Option<Instant>,
        now: Instant,
    ) -> (Vec<(u16, Option<Failure>)>, Vec<(u16, String)>) {
        // Nothing is due from here on but what a program changes
        // meanwhile ([`Self::programmed`]) and what this write-back
        // leaves.
        self.0.write_back_due.store(NOT_DUE, Ordering::Release);
        if before.is_none() {
            // All changes made until here are tried below.
            self.0.untried.swap(false, Ordering::AcqRel);
        }
        let (mut changes, mut failing) = (Vec::new(), Vec::new());
        let mut oldest: Option<Instant> = None;
        let (mut ready, mut again, mut retries_alone) = (false, false, true);
        for set in 0..CHANNEL_SETS {
            // The set's devices, as of now: its lock is not held while
            // they write.
            let devices: Vec<(u16, Arc<ControlUnit>, u8, bool)> = {
                let config = self.set(set);
                let mut list = Vec::new();
                for (&channel, c) in &config.channels {
                    for (&unit, d) in &c.devices {
                        let address = u16::from(channel) << 8 | u16::from(unit);
                        list.push((address, Arc::clone(&d.unit), d.address, d.failing));
                    }
                }
                list
            };
            let mut turned = Vec::new();
            for (address, control, unit, was) in devices {
                // A device detached meanwhile has nothing to write.
                let Some(mut device) = control.find(unit) else {
                    continue;
                };
                let f = device.flush(before);
                drop(device);
                ready |= f.ready;
                again |= f.again;
                retries_alone &= f.oldest.is_none() || f.failure.is_some();
                if f.failure.is_some() != was {
                    turned.push((address, f.failure.clone()));
                }
                if let Some(e) = f.failure {
                    failing.push((address, e.error));
                }
                oldest = match (oldest, f.oldest) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            if turned.is_empty() {
                continue;
            }
            // A medium's state changed: told once, whoever wrote.
            let mut config = self.set(set);
            for (address, failure) in turned {
                if let Some(d) = config.device(address)
                    && failure.is_some() != d.failing
                {
                    d.failing = failure.is_some();
                    changes.push((address, failure));
                }
            }
        }
        if ready {
            // Device end of a device that became ready.
            self.signal();
        }
        if let Some(t) = oldest {
            let at = t + WRITE_BACK_AGE;
            let due = self.nanos(if at > now { at } else { now + WRITE_BACK_AGE });
            if !retries_alone {
                self.0.untried.store(true, Ordering::Release);
            }
            self.0.write_back_due.fetch_min(due, Ordering::AcqRel);
        }
        if again {
            // By its time alone: a CPU that waits has nothing to write for
            // it (`untried`).
            let due = self.nanos(now + WRITE_BACK_AGE);
            self.0.write_back_due.fetch_min(due, Ordering::AcqRel);
        }
        (changes, failing)
    }

    /// Runs `f` on the device at an I/O address in channel set 0, if it
    /// exists.
    pub fn with_device<T>(&self, address: u16, f: impl FnOnce(&mut dyn Device) -> T) -> Option<T> {
        self.with_device_in(0, address, f)
    }

    /// Runs `f` on the device at an I/O address in the channel set `set`,
    /// if it exists.
    pub fn with_device_in<T>(
        &self,
        set: u16,
        address: u16,
        f: impl FnOnce(&mut dyn Device) -> T,
    ) -> Option<T> {
        if set >= CHANNEL_SETS {
            return None;
        }
        let mut channels = self.set(set);
        let attached = channels.device(address)?;
        Some(f(&mut *attached.unit.device(attached.address)))
    }
}

/// Why initial program load failed; the CPU remains in the load state
/// (p. 4-36).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IplError {
    /// The device is not operational.
    NotOperational,
    /// The channel program ended with unusual status.
    Status {
        /// Unit status.
        unit: u8,
        /// Channel status.
        channel: u8,
    },
    /// The PSW at location 0 is not valid.
    InvalidPsw,
    /// The device waits for its operator, as a console: a load from it is
    /// not modelled, and the program is halted.
    Waits,
}

/// How long a load from a drive of another CPC waits for its server's
/// answers in all (N50).
const SERVED_LOAD: Duration = Duration::from_secs(10);

/// The load's program on a drive of another CPC (D135): its first command
/// is answered at once, the others and the program's ending through the
/// channel's path of a device that waits, a round trip each to the server.
/// The load state lasts until the program's channel end (pp. 4-35 to
/// 4-37), so the load goes on with the program as each answer comes, and
/// waits for its ending's commit. Model choice (N50): beyond
/// [`SERVED_LOAD`] in all a program that still waits fails the load as a
/// device that waits ([`IplError::Waits`]), and an ending not committed
/// gets unit check; a lost connection ends the program at once, the drive
/// not operational (N42).
fn served_load(
    mem: &MainStorage,
    mut started: Start,
    device: &mut dyn Device,
    watch: Option<&dyn ferrite_ccw::Watch>,
) -> Start {
    let deadline = Instant::now() + SERVED_LOAD;
    loop {
        started = match started {
            Start::Waiting(w) if !device.waiting() => {
                ferrite_ccw::resume_watched(mem, w, device, watch)
            }
            Start::Owed(mut c) => match device.committed() {
                Some(failed) => {
                    c.unit |= failed.unwrap_or(0);
                    return Start::Completed(c);
                }
                None if Instant::now() >= deadline => {
                    c.unit |= ferrite_ccw::unit::UNIT_CHECK;
                    return Start::Completed(c);
                }
                None => {
                    std::thread::sleep(Duration::from_millis(1));
                    Start::Owed(c)
                }
            },
            Start::Waiting(w) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
                Start::Waiting(w)
            }
            other => return other,
        };
    }
}

/// The outcome of an I/O instruction for the CSW: the full CSW, its status
/// portion, or nothing.
enum Stored {
    Nothing,
    Status(u8, u8),
    Full(u64),
}

impl Cpu {
    /// SIO, SIOF, TIO, CLRIO, HIO, HDV, TCH, CLRCH (`op` X'9C00' to
    /// X'9F01') and STIDC (X'B203'), privileged. The I/O address is bits
    /// 16-31 of the second-operand address: the channel number in bits
    /// 16-23, the unit address in bits 24-31.
    pub(crate) fn io_instruction(&mut self, mem: &MainStorage, op: u16, addr: u32) -> Exec {
        // All I/O instructions serialize (p. 5-33).
        self.serialize();
        // A channel program may take long by the host's clock: no CPU
        // waits for this one meanwhile, until its next run begins
        // (`lead.rs`).
        self.lead_off();
        let result = self.io_operation(mem, op, addr);
        self.serialize();
        result
    }

    fn io_operation(&mut self, mem: &MainStorage, op: u16, addr: u32) -> Exec {
        let (channel, unit) = ((addr >> 8) as u8, addr as u8);
        let now = self.tod.base;
        self.io
            .poll(self.cpu_address, mem, now, IoCompares::of(self));
        let block = self.cr[0] & CR0_BLOCK_MULTIPLEXING != 0;
        // Without block multiplexing, CLRIO is TEST I/O (p. 13-17).
        let op = if op == 0x9D01 && !block { 0x9D00 } else { op };
        // The channel set connected to this CPU is locked for the
        // instruction; a CPU without one finds no channel.
        let set = self.io.set_of(self.cpu_address);
        let mut config = set.map(|set| self.io.set(set));
        if config.is_some() {
            self.io.changed();
        }
        let ch = config.as_mut().and_then(|c| c.channels.get_mut(&channel));
        // The channel's type, for STIDC.
        let kind = ch.as_ref().map(|ch| ch.kind as u32);
        let (cc, stored) = {
            match (set, ch) {
                (None, _) | (_, None) => (3, Stored::Nothing),
                (Some(set), Some(ch)) => match op {
                    0x9F00 => {
                        let pending = ch
                            .devices
                            .values()
                            .any(|d| matches!(d.subchannel(now), State::Pending(_)));
                        (u8::from(pending), Stored::Nothing)
                    }
                    // CLRCH: an I/O-system reset of the channel.
                    0x9F01 => {
                        for d in ch.devices.values_mut() {
                            d.reset();
                            d.unit.device(d.address).reset();
                        }
                        self.io.cleared(set);
                        (0, Stored::Nothing)
                    }
                    0xB203 => (0, Stored::Nothing),
                    _ => match ch.devices.get_mut(&unit) {
                        None => (3, Stored::Nothing),
                        Some(d) => {
                            let watch = IoCompares::of(self)
                                .watch(set, u16::from(channel) << 8 | u16::from(unit));
                            let caw = || self.caw(mem);
                            let at = Instruction {
                                op,
                                caw: &caw,
                                now,
                                watch: watching(&watch),
                            };
                            device_instruction(mem, &self.io, set, at, d)
                        }
                    },
                },
            }
        };
        drop(config);
        if cc == 1
            && let Some(set) = set
        {
            // Status stored is cleared: the device may present its own.
            self.io.cleared(set);
        }
        match stored {
            Stored::Nothing => {}
            Stored::Status(u, c) => self.store_csw_status(mem, u, c)?,
            Stored::Full(csw) => self
                .store_implicit(mem, 64, &csw.to_be_bytes())
                .map_err(|w| self.unimplemented(w))?,
        }
        if op == 0xB203 && cc == 0 {
            let kind = kind.expect("a channel answered");
            self.store_implicit(mem, 168, &(kind << 28).to_be_bytes())
                .map_err(|w| self.unimplemented(w))?;
        }
        if self.io.traced(addr as u16) {
            let csw = match stored {
                Stored::Nothing => String::new(),
                _ => format!(
                    ", CSW {:016X}",
                    mem.read_u64(self.absolute(64)).unwrap_or(0)
                ),
            };
            ferrite_ccw::trace_line(format_args!(
                "trace {:03X}: instruction {op:04X} cc {cc}{csw}",
                addr as u16 & 0xFFF
            ));
        }
        self.psw.cc = cc;
        if crate::signal_log::enabled() && self.io.traced(addr as u16) {
            let csw = match stored {
                Stored::Nothing => None,
                _ => Some(mem.read_u64(self.absolute(64)).unwrap_or(0)),
            };
            crate::signal_log::io_instruction(self, op, addr as u16 & 0xFFF, csw);
        }
        // A START I/O or START I/O FAST RELEASE that was accepted: where
        // the devices present their endings at once, the CPU takes no
        // I/O interruption for a while (D97, [`Self::io_hold`]). The
        // count of this instruction itself leaves [`IO_HOLD`].
        if cc == 0 && op & 0xFF00 == 0x9C00 && !self.io.timed() {
            self.io_hold = crate::cpu::IO_HOLD + 1;
            // And from the problem state until a time has passed (D139,
            // [`Self::io_hold_until`]).
            self.io_hold_until = self.tod.base.saturating_add(crate::cpu::IO_HOLD_TIME);
            crate::stats::count(crate::stats::Counter::IoHolds, 1);
        }
        Ok(())
    }

    /// Initial program load from the device at an I/O address, as by the
    /// load-normal key (pp. 4-31, 4-35 to 4-37): an initial CPU reset and
    /// an I/O-system reset, then the implied channel program. When its
    /// channel end comes without unusual status, the PSW is loaded from
    /// location 0 and the I/O address stored at 186-187 in the EC mode
    /// (zero at 185) or at 2-3 in the BC mode; there is no I/O
    /// interruption for that channel end. A device end the device presents
    /// later becomes an interruption condition. The load from a drive of
    /// another CPC waits for its server (`served_load`); a device that
    /// waits for its operator, as a console, is not loaded from
    /// ([`IplError::Waits`]). The rate control is at the process position:
    /// the CPU enters the operating state.
    pub fn ipl(&mut self, mem: &MainStorage, address: u16) -> Result<(), IplError> {
        self.ipl_at(mem, address, RateControl::Process)
    }

    /// Initial program load as [`Self::ipl`], with the rate control at
    /// `rate`: at the instruction-step position the CPU enters the stopped
    /// state when the PSW has been loaded (load and stop, D179; p. 4-36),
    /// after the whole IPL, also after a served drive's wait (N50). A
    /// device end presented after the channel end stays pending until the
    /// CPU is started. A load that fails leaves the CPU in the load state
    /// at either position.
    pub fn ipl_at(
        &mut self,
        mem: &MainStorage,
        address: u16,
        rate: RateControl,
    ) -> Result<(), IplError> {
        use ferrite_ccw::unit;
        self.reset(Reset::InitialCpu);
        self.io.reset();
        // A load is a system reset: X'75' closes its sockets.
        self.config.reset_tcpip();
        // The compares set since the CPU last took them apply to the
        // load's channel program as well (D218).
        if self.config.orders(self.cpu_address) & crate::mp::order::TESTS != 0 {
            self.take_tests(mem);
        }
        self.state = RunState::Load;
        self.publish();
        let now = self.tod.base;
        {
            let set = self
                .io
                .set_of(self.cpu_address)
                .ok_or(IplError::NotOperational)?;
            let mut config = self.io.set(set);
            self.io.changed();
            let d = config.device(address).ok_or(IplError::NotOperational)?;
            self.io.started(d);
            let loaded = {
                let watch = IoCompares::of(self).watch(set, address);
                let mut device = d.unit.device(d.address);
                let loaded = ferrite_ccw::initial_program_load_watched(
                    mem,
                    &mut *device,
                    self.io.idaws(),
                    watching(&watch),
                    self.io.rotation(now),
                );
                // A drive of another CPC (D135) answers every command
                // after the first through the channel's path of a device
                // that waits: the load waits for its server (N50).
                if d.unit.shared() {
                    served_load(mem, loaded, &mut *device, watching(&watch))
                } else {
                    loaded
                }
            };
            match self.io.timing(loaded) {
                Start::Completed(c)
                    if c.unit & unit::CHANNEL_END != 0
                        && c.unit & !(unit::CHANNEL_END | unit::DEVICE_END) == 0
                        && c.channel & !ferrite_ccw::channel::PCI == 0 =>
                {
                    let at = now + c.delay;
                    d.device_end = c.deferred.map(|(later, unit)| (at + later, unit));
                }
                Start::Completed(c) => {
                    return Err(IplError::Status {
                        unit: c.unit,
                        channel: c.channel,
                    });
                }
                Start::Rejected { unit, channel } => {
                    return Err(IplError::Status { unit, channel });
                }
                Start::Immediate { unit, channel, .. } => {
                    return Err(IplError::Status { unit, channel });
                }
                Start::Waiting(w) => {
                    ferrite_ccw::halt(w, &mut *d.unit.device(d.address));
                    return Err(IplError::Waits);
                }
                Start::Owed(_) => unreachable!("the load's program commits at its end"),
            }
        }
        let [hi, lo] = address.to_be_bytes();
        let mut psw = [0u8; 8];
        mem.read(0, &mut psw).map_err(|_| IplError::InvalidPsw)?;
        let ec = psw[1] & 0x08 != 0;
        if ec {
            let _ = mem.write(185, &[0, hi, lo]);
        } else {
            let _ = mem.write(2, &[hi, lo]);
            psw[2..4].copy_from_slice(&[hi, lo]);
        }
        self.end_load_checked(Psw::from_bytes(psw), rate)
    }

    /// The channel-address word at real location 72, fetched where START
    /// I/O or START I/O FAST RELEASE starts a device: an implicit fetch,
    /// which the storage compares see (D218).
    fn caw(&self, mem: &MainStorage) -> u32 {
        let at = self.absolute(72);
        self.implicit_referenced(at, 4, Referenced::ImplicitFetch);
        mem.read_u32(at).unwrap_or(0)
    }

    /// Stores the status portion of the CSW, real locations 68-69.
    fn store_csw_status(&self, mem: &MainStorage, unit: u8, channel: u8) -> Exec {
        self.store_implicit(mem, 68, &[unit, channel])
            .map_err(|w| self.unimplemented(w))
    }

    /// The I/O interruption condition of highest priority for which the
    /// CPU is enabled, and its I/O address (p. 13-60). Masking: in the EC
    /// mode PSW bit 6 and CR2 bit n for channel n; in the BC mode PSW bits
    /// 0-5 for channels 0-5, PSW bit 6 and CR2 bit n for the others
    /// (pp. 6-13, 6-14). Channels without a CR2 bit are masked by PSW bit
    /// 6 alone.
    #[inline]
    pub(crate) fn io_condition(&self) -> Option<(u16, Completion)> {
        // After a START I/O of its own the CPU takes no I/O interruption
        // while it stays in the supervisor state and does not wait (D97,
        // [`Self::io_hold`]). The PSW is tested here, where the condition
        // is asked for, and not where runs begin: a CPU that loads a wait
        // PSW must find its interruption now, as nothing would wake it
        // for a condition that was pending before it waited.
        if self.io_hold != 0 && !self.psw.problem && !self.psw.wait {
            return None;
        }
        // In the problem state, until the time of [`Self::io_hold_until`]
        // has passed (D139). The answer comes before the summary is
        // brought up to date, as for D97's count: a run ends at the
        // hold's end (`run_general`'s deadline), and the look of the run
        // or step that follows brings the summary up to date.
        if self.io_hold_end().is_some() {
            return None;
        }
        let set = self.io.set_of(self.cpu_address)?;
        let now = self.tod.base;
        // Disabled for every channel: no condition, and the summary made
        // with the masks before stays, for when they are the masks again.
        let masks = self.io_masks()?;
        self.io_condition_by(set, now, masks)
    }

    /// Whether CP's dispatcher would be interrupted for I/O where it opens
    /// its window for interruptions: by control register 2 and a system
    /// mask that enables every channel, in the supervisor state, so not
    /// while the count after a START I/O lasts (D97). The CP assist asks,
    /// whose CPU is disabled then (`cpa.rs`, DSP1 and DSP2). The devices
    /// are as the last poll found them: an ending after it is one that
    /// comes after the dispatch.
    pub(crate) fn io_in_window(&self) -> bool {
        if self.io_hold != 0 {
            return false;
        }
        let channels = if self.psw.ec { 0x02 } else { 0xFE };
        self.io.set_of(self.cpu_address).is_some_and(|set| {
            self.io_condition_by(set, self.tod.base, self.io_masks_of(channels))
                .is_some()
        })
    }

    /// The condition of highest priority in the channel set `set` at `now`
    /// for a CPU enabled as `masks` says ([`Self::io_masks`]), whatever
    /// its PSW and the holds.
    #[inline]
    fn io_condition_by(&self, set: u16, now: u64, masks: u64) -> Option<(u16, Completion)> {
        let generation = self.io.0.generation.load(Ordering::Relaxed);
        let summary = &self.io_summary;
        if summary.generation.get() == generation
            && summary.masks.get() == masks
            && summary.next.get() > now
        {
            return None;
        }
        self.io_condition_scan(set, now, masks, generation)
    }

    /// The end of the hold of D139 ([`Self::io_hold_until`]) where it
    /// holds now: in the problem state, not waiting, before the end. A
    /// clock set back by SET CLOCK after the START I/O ends the hold
    /// rather than drawing it out: it holds only while its end is at most
    /// [`crate::cpu::IO_HOLD_TIME`] ahead of the clock.
    #[inline]
    pub(crate) fn io_hold_end(&self) -> Option<u64> {
        if !self.psw.problem || self.psw.wait {
            return None;
        }
        let left = self.io_hold_until.wrapping_sub(self.tod.base);
        (left != 0 && left <= crate::cpu::IO_HOLD_TIME).then_some(self.io_hold_until)
    }

    /// The time of the next I/O interruption condition for which the CPU
    /// is enabled, as of the last [`Self::io_condition`] that found none
    /// (`u64::MAX` for none); the summary must be current. A CPU without a
    /// channel set has none: its runs of instructions are not bounded by
    /// the devices' events.
    #[inline]
    pub(crate) fn io_summary_next(&self) -> u64 {
        if self.io.set_of(self.cpu_address).is_none() || self.io_masks().is_none() {
            return u64::MAX;
        }
        self.io_summary.next.get()
    }

    /// What the CPU is enabled for I/O interruptions by, as one value:
    /// the mode, the bits of the system mask that mask channels (bit 6 in
    /// the EC mode, bits 0-6 in the BC mode) and CR2. `None` where every
    /// one of those bits of the system mask is zero: the CPU is enabled
    /// for no channel ([`Self::io_enabled`]). The other bits of the
    /// system mask are not part of it, so that a program that changes
    /// them, or disables the CPU and enables it as before, finds the
    /// summary of [`Self::io_condition`] as it left it.
    #[inline]
    fn io_masks(&self) -> Option<u64> {
        let channels = self.psw.system_mask & if self.psw.ec { 0x02 } else { 0xFE };
        (channels != 0).then(|| self.io_masks_of(channels))
    }

    /// [`Self::io_masks`]' value with the bits `channels` of a system mask.
    #[inline]
    fn io_masks_of(&self, channels: u8) -> u64 {
        u64::from(self.psw.ec) << 40 | u64::from(channels) << 32 | u64::from(self.cr[2])
    }

    /// [`Self::io_condition`] when the summary does not answer: the
    /// channels and devices are looked at, and the summary made.
    #[inline(never)]
    fn io_condition_scan(
        &self,
        set: u16,
        now: u64,
        masks: u64,
        generation: u64,
    ) -> Option<(u16, Completion)> {
        crate::stats::count(crate::stats::Counter::IoScans, 1);
        let summary = &self.io_summary;
        let config = self.io.set(set);
        let mut next: Option<u64> = None;
        for (&n, channel) in &config.channels {
            if !enabled_by(masks, n) {
                continue;
            }
            for (&u, d) in &channel.devices {
                if let Some(c) = d.condition(now) {
                    return Some((u16::from(n) << 8 | u16::from(u), c));
                }
                if let Some(t) = d.next_event(now) {
                    next = Some(next.map_or(t, |m| m.min(t)));
                }
            }
        }
        summary.generation.set(generation);
        summary.masks.set(masks);
        summary.next.set(next.unwrap_or(u64::MAX));
        None
    }

    /// TOD-clock units until the next I/O interruption condition for which
    /// the CPU is enabled arises, if any.
    pub(crate) fn next_io_event(&self) -> Option<u64> {
        let now = self.tod.base;
        // The timers of the devices of this CPU's channel set, whatever
        // the masks.
        let timers = Some(self.io.timers(self.cpu_address)).filter(|&t| t != NOT_DUE && t > now);
        let set = self.io.set_of(self.cpu_address);
        let events = set.and_then(|set| {
            let config = self.io.set(set);
            config
                .channels
                .iter()
                .filter(|(n, _)| self.io_enabled(**n))
                .flat_map(|(_, c)| c.devices.values())
                .filter_map(|d| d.next_event(now))
                .min()
        });
        [timers, events]
            .into_iter()
            .flatten()
            .min()
            .map(|t| t - now)
    }

    fn io_enabled(&self, channel: u8) -> bool {
        self.io_masks()
            .is_some_and(|masks| enabled_by(masks, channel))
    }

    /// Clears the interruption condition of a device of this CPU's channel
    /// set when it is presented.
    pub(crate) fn clear_io(&self, address: u16) {
        let now = self.tod.base;
        let Some(set) = self.io.set_of(self.cpu_address) else {
            return;
        };
        let mut config = self.io.set(set);
        self.io.changed();
        if let Some(d) = config.device(address) {
            d.clear(now);
        }
        // The device may have status of its own to present now that its
        // condition is cleared, such as the attention after a read
        // partition query.
        self.io.cleared(set);
    }

    /// CONNECT CHANNEL SET (pp. 10-4, 10-5): the channel set connected to
    /// this CPU is disconnected at once unless it is the one addressed, by
    /// bits 16-31 of the second-operand address. The addressed set is then
    /// connected (cc 0) unless it is connected to another CPU (cc 1) or not
    /// operational (cc 3). An interruption pending in the set connected is
    /// recognized at the end of the instruction, if the CPU is enabled.
    pub(crate) fn connect_channel_set(&mut self, addr: u32) -> Exec {
        let set = addr as u16;
        let me = self.cpu_address;
        if let Some(current) = self.io.channel_set(me).filter(|&c| c != set) {
            self.io.disconnect(current, me);
        }
        self.psw.cc = if set >= CHANNEL_SETS {
            3
        } else if self.io.connect(set, me).is_ok() {
            0
        } else {
            1
        };
        Ok(())
    }

    /// DISCONNECT CHANNEL SET (pp. 10-5, 10-6): the addressed channel set
    /// is disconnected if it is connected to this CPU, or to another CPU
    /// in the stopped or the check-stop state (cc 0; D118); a set
    /// connected to no CPU stays so (cc 0). A set connected to another CPU
    /// that is operating gives cc 1, a set that is not operational cc
    /// 3. An interruption pending in a disconnected set stays pending in
    /// its channel.
    pub(crate) fn disconnect_channel_set(&mut self, addr: u32) -> Exec {
        let set = addr as u16;
        let me = self.cpu_address;
        self.psw.cc = if set >= CHANNEL_SETS {
            3
        } else {
            match self.io.connected(set) {
                None => 0,
                Some(cpu) if cpu == me => {
                    self.io.disconnect(set, me);
                    0
                }
                Some(other)
                    if matches!(
                        self.config.state(other),
                        Some(RunState::Stopped | RunState::CheckStop)
                    ) =>
                {
                    self.io.disconnect(set, other);
                    0
                }
                Some(_) => 1,
            }
        };
        Ok(())
    }
}

/// An I/O instruction for a device ([`device_instruction`]).
struct Instruction<'w> {
    op: u16,
    /// Fetches the CAW, which is fetched only where a device is started
    /// (an implicit reference, D218).
    caw: &'w dyn Fn() -> u32,
    /// The time of the instruction.
    now: u64,
    /// What looks at the references of the program that SIO or SIOF
    /// starts (D218's io compares).
    watch: Option<&'w dyn ferrite_ccw::Watch>,
}

/// Whether a CPU enabled as `masks` says ([`Cpu::io_masks`]) is enabled
/// for the channel (pp. 6-13, 6-14): [`Cpu::io_condition`] has the rule.
#[inline]
fn enabled_by(masks: u64, channel: u8) -> bool {
    let ec = masks >> 40 != 0;
    let (system_mask, cr2) = ((masks >> 32) as u8, masks as u32);
    if !ec && channel < 6 {
        system_mask & (0x80 >> channel) != 0
    } else {
        system_mask & 0x02 != 0 && (channel >= 32 || cr2 & (0x8000_0000 >> channel) != 0)
    }
}

/// SIO, SIOF, TIO, CLRIO, HIO, HDV for an existing device of the channel
/// set `set`, which is locked: the condition code and what is stored in
/// the CSW (p. 13-13; SIO, SIOF pp. 13-27 to 13-31; TIO pp. 13-34 to
/// 13-36; CLRIO pp. 13-17 to 13-19; HIO, HDV pp. 13-19 to 13-25).
fn device_instruction(
    mem: &MainStorage,
    io: &Io,
    set: u16,
    at: Instruction<'_>,
    d: &mut Attached,
) -> (u8, Stored) {
    use ferrite_ccw::unit::BUSY;
    let Instruction {
        op,
        caw,
        now,
        watch,
    } = at;
    let status_only = |unit: u8| u64::from(unit) << 24;
    let start = op & 0xFF00 == 0x9C00;
    let test = op == 0x9D00;
    // HIO, HDV while the program waits, on a device that refuses the halt
    // signal (Hercules' CTCT; H49): cc 2, nothing stored, and the program
    // goes on waiting.
    if op & 0xFF00 == 0x9E00 && d.waiting.is_some() && d.unit.device(d.address).refuses_halt() {
        return (2, Stored::Nothing);
    }
    // HIO, HDV while the program waits for its device (a console read for
    // the operator's input): the device takes the halt signal and ends the
    // command. The condition code is 1 with the status portion of the CSW
    // zero, and the ending of the program becomes pending (pp. 13-21,
    // 13-24, 13-25; for the 3215, GA24-3557-3 p. 47).
    if op & 0xFF00 == 0x9E00
        && let Some(w) = d.waiting.take()
    {
        let c = ferrite_ccw::halt(w, &mut *d.unit.device(d.address));
        d.ending = Some((now, c));
        // A PCI not yet presented is in the ending (D164).
        d.pci = None;
        return (1, Stored::Status(0, 0));
    }
    // CLRIO (with block-multiplexing control; otherwise it is TIO): the
    // channel discontinues the program that waits and stores its CSW, cc 1;
    // the subchannel is available, and no interruption follows (pp. 13-17
    // to 13-19, the figure on p. 13-19: subchannel working with the
    // addressed device).
    if op == 0x9D01
        && let Some(w) = d.waiting.take()
    {
        let c = ferrite_ccw::clear(w, &mut *d.unit.device(d.address));
        // CLEAR I/O clears a PCI not yet presented with the rest; the CSW
        // has it (p. 13-44; D164).
        d.pci = None;
        return (1, Stored::Full(c.csw()));
    }
    // CLRIO, HIO, HDV: whether the device holds the status it presents on
    // its own itself, rather than the channel accepting it into the
    // subchannel (D161; the channel-to-channel adapter).
    let holds = matches!(op, 0x9D01 | 0x9E00 | 0x9E01)
        && matches!(d.device_state(now), State::Pending(_))
        && d.unit.device(d.address).holds_status();
    // TIO, HIO, HDV on a device that another interface holds (D135:
    // another CPC's program runs on it, or it is reserved to another CPC):
    // the device is working for this channel, and owes it a device end.
    // On one whose control unit is busy to this channel (D217: a storage
    // director's contingent connection), TIO stores busy and status
    // modifier (p. 13-34 case 2; the figure on p. 13-66, "CU working"),
    // and a control-unit end is owed. SIO learns either from the first
    // command's status.
    let mut device = d.device_state(now);
    let mut busy = BUSY;
    if (test || op & 0xFF00 == 0x9E00)
        && d.unit.shared()
        && matches!(device, State::Available)
        && matches!(d.subchannel(now), State::Available)
    {
        let mut held = d.unit.device(d.address);
        // A device of another CPC whose server cannot be reached (D135).
        if !held.operational() {
            return (3, Stored::Nothing);
        }
        let status = held.busy_elsewhere();
        if status != 0 {
            device = State::Working;
            busy = status;
        }
    }
    match (d.subchannel(now), device) {
        // SIO, SIOF: busy while the subchannel is working or has a
        // condition pending after the channel part concluded; a working
        // device answers busy, a device with status pending busy and that
        // status, which is cleared.
        (State::Working | State::Pending(_), _) if start => (2, Stored::Nothing),
        (_, State::Working) if start => (1, Stored::Status(BUSY, 0)),
        (_, State::Pending(unit)) if start => {
            d.device_end = None;
            (1, Stored::Status(BUSY | unit, 0))
        }
        (_, State::Available) if start => {
            // The control unit is held while the program runs.
            let mut held = d.unit.device(d.address);
            if d.unit.shared() && !held.operational() {
                return (3, Stored::Nothing);
            }
            io.started(d);
            let started = ferrite_ccw::start_watched(
                mem,
                caw(),
                &mut *held,
                io.idaws(),
                watch,
                io.rotation(now),
            );
            drop(held);
            let started = io.timing(started);
            match started {
                Start::Rejected { .. } => io.started_one(),
                _ => io.programmed(),
            }
            match started {
                Start::Rejected { unit, channel } => (1, Stored::Status(unit, channel)),
                // The status stored has the PCI of the CCW: no interruption
                // condition is generated (pp. 13-29 item 3, 13-41, 13-44;
                // D164).
                Start::Immediate {
                    unit,
                    channel,
                    deferred,
                } => {
                    d.device_end = deferred.map(|(later, unit)| (now + later, unit));
                    (1, Stored::Status(unit, channel))
                }
                started => {
                    d.ended(now, started);
                    io.timer_at(set, d.timer());
                    (0, Stored::Nothing)
                }
            }
        }
        // TIO, CLRIO: a condition pending in the subchannel is cleared and
        // its CSW stored. TIO also gives the device's busy or pending
        // status, with the other CSW fields zero.
        (State::Working, _) if op & 0xFF00 == 0x9D00 => (2, Stored::Nothing),
        (State::Pending(c), _) if op & 0xFF00 == 0x9D00 => {
            d.ending = None;
            (1, Stored::Full(c.csw()))
        }
        (_, State::Working) if test => (1, Stored::Full(status_only(busy))),
        // TIO: the device's own status, cleared, with the key, the CCW
        // address and the count zero and busy zero (p. 13-34). CLRIO the
        // same for status the channel has accepted into the subchannel
        // (D161; p. 13-66, "asynchronous status"); a device that holds its
        // status itself is not selected by CLRIO.
        (_, State::Pending(unit)) if test || (op == 0x9D01 && !holds) => {
            d.device_end = None;
            (1, Stored::Full(status_only(unit)))
        }
        _ if op & 0xFF00 == 0x9D00 => (0, Stored::Nothing),
        // HIO, HDV: a condition pending in the subchannel, the program's
        // ending or the device's own status that the channel accepted
        // (D161), is left as it is: cc 0 (pp. 13-22, 13-24, 13-25).
        // Otherwise the device is selected and signalled: cc 1 with the
        // status field zero (pp. 13-21, 13-24; no busy, p. 13-66). A device
        // that works on its own after its channel end goes on to its device
        // end (p. 13-22), and one that holds its status keeps it (p. 13-25).
        (State::Pending(_), _) => (0, Stored::Nothing),
        (_, State::Pending(_)) if !holds => (0, Stored::Nothing),
        _ => {
            // The device gets the halt signal with no command of it
            // working. The channel asks it again: a device that holds its
            // status may no longer hold what its I/O address keeps for it
            // (the channel-to-channel adapter's interface disconnect
            // resets its attention, GA22-6983-0 pp. 11, 13, 14; D165), and
            // status it presents for the halt comes as its own. Another
            // device keeps a pending condition (p. 13-22).
            d.unit.device(d.address).halted();
            io.cleared(set);
            (1, Stored::Status(0, 0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Psw, Step};
    use ferrite_ccw::loopback::Loopback;
    use ferrite_ccw::unit;

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// A CPU at X'1000' with a loopback device at I/O address X'00E' and
    /// another at X'610', the I/O new PSW (EC, disabled) at X'2000', and
    /// the CAW designating a read of 80 bytes to X'3000' at X'800'.
    fn setup(code: &[u8]) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(120, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(80)),
        );
        cpu.io.attach(
            0x610,
            ChannelType::BlockMultiplexer,
            Box::new(Loopback::new(80)),
        );
        (cpu, mem)
    }

    fn run(cpu: &mut Cpu, mem: &MainStorage, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                assert_eq!(cpu.step(mem), Step::Executed);
                cpu.psw.cc
            })
            .collect()
    }

    /// A device that answers every command with its tag as unit status.
    struct Tag(u8);

    impl Device for Tag {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            self.0
        }
    }

    /// A transfer of no data.
    struct Nothing;

    impl ferrite_ccw::DataTransfer for Nothing {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, _: &[u8]) -> usize {
            0
        }
    }

    /// The tag of the device at an I/O address of channel set 0.
    fn tag(io: &Io, address: u16) -> Option<u8> {
        io.with_device(address, |d| d.execute(0x03, &mut Nothing))
    }

    #[test]
    fn devices_have_their_control_units() {
        let io = Io::default();
        let kind = ChannelType::BlockMultiplexer;
        // Two drives of one control unit, and a device by itself.
        let control = ControlUnit::new(Some(0x011));
        io.attach_to(0, 0x150, kind, &control, Box::new(Tag(1)));
        io.attach_to(0, 0x151, kind, &control, Box::new(Tag(2)));
        io.attach(0x00E, ChannelType::ByteMultiplexer, Box::new(Tag(3)));
        let units = io.control_units();
        assert_eq!(units.len(), 2);
        assert!(Arc::ptr_eq(&units[0], &control));
        assert_eq!(units[0].units(), [0x50, 0x51]);
        assert_eq!((units[1].number(), units[1].units()), (None, vec![0x0E]));
        assert_eq!(
            [tag(&io, 0x150), tag(&io, 0x151), tag(&io, 0x00E)],
            [Some(1), Some(2), Some(3)]
        );
        // A device attached where one is replaces it: the first leaves
        // its control unit, and a control unit without devices is gone.
        io.attach_to(
            0,
            0x00E,
            ChannelType::ByteMultiplexer,
            &control,
            Box::new(Tag(4)),
        );
        let units = io.control_units();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].units(), [0x0E, 0x50, 0x51]);
        assert_eq!(tag(&io, 0x00E), Some(4));
        io.attach(0x150, kind, Box::new(Tag(5)));
        assert_eq!(control.units(), [0x0E, 0x51]);
        assert_eq!(io.control_units().len(), 2);
        assert_eq!([tag(&io, 0x150), tag(&io, 0x151)], [Some(5), Some(2)]);
    }

    /// Who works with a device holds its control unit: while it is held
    /// elsewhere, a device of another control unit is worked with, and
    /// one of the same control unit is waited for.
    #[test]
    fn a_control_unit_held_makes_its_devices_wait() {
        use std::sync::mpsc;
        let io = Io::default();
        let kind = ChannelType::BlockMultiplexer;
        let control = ControlUnit::new(Some(0x011));
        io.attach_to(0, 0x150, kind, &control, Box::new(Tag(1)));
        io.attach_to(0, 0x151, kind, &control, Box::new(Tag(2)));
        io.attach(0x250, kind, Box::new(Tag(3)));
        let held = control.device(0x50);
        assert_eq!(tag(&io, 0x250), Some(3));
        let (told, hears) = mpsc::channel();
        let other = io.clone();
        let waiter = std::thread::spawn(move || told.send(tag(&other, 0x151)).unwrap());
        assert!(hears.recv_timeout(Duration::from_millis(100)).is_err());
        drop(held);
        assert_eq!(hears.recv_timeout(Duration::from_secs(10)), Ok(Some(2)));
        waiter.join().unwrap();
    }

    #[test]
    fn start_io_and_the_interruption() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        pending: cc 2
            0x9D, 0x00, 0x00, 0x0F, // TIO   X'00F'        no device: cc 3
            0x9F, 0x00, 0x00, 0x00, // TCH   X'000'        pending: cc 1
        ]);
        assert_eq!(run(&mut cpu, &mem, 4), [0, 2, 3, 1]);
        // Enabled in the EC mode by PSW bit 6 and CR2 bit 0.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        assert_eq!(mem.read_u32(184).unwrap(), 0x0000_000E);
        assert_eq!(mem.read_u64(56).unwrap(), 0x0208_1000_0000_1010);
        assert_eq!(cpu.psw.address, 0x2000);
    }

    #[test]
    fn test_io_clears_the_condition() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1, CSW
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 0
            0x9E, 0x00, 0x00, 0x0E, // HIO   X'00E'        available: cc 1
            0x9D, 0x01, 0x00, 0x0E, // CLRIO X'00E'        as TIO: cc 0
            0xB2, 0x03, 0x06, 0x00, // STIDC X'600'        block multiplexer
        ]);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 4), [0, 1, 0, 0]);
        // HIO stored a zero status portion.
        assert_eq!(mem.read_u16(68).unwrap(), 0);
        assert_eq!(mem.read_u32(168).unwrap(), 0x2000_0000);
    }

    #[test]
    fn immediate_and_rejected_commands() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        no-op: cc 1
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        reject: cc 1
        ]);
        mem.write(0x800, &[0x03, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u16(68).unwrap(), u16::from(END) << 8);
        mem.write(0x800, &[0x0B, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u16(68).unwrap(), u16::from(unit::UNIT_CHECK) << 8);
        // No interruption is pending.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0xFFFF_FFFF;
        assert!(cpu.io_condition().is_none());
    }

    /// A loopback device that keeps a change of its medium in storage
    /// after each command: it records the flushes, its writes fail while
    /// `fail` is set, and its changes are two seconds old while `old` is.
    #[derive(Default)]
    struct Cached {
        device: Loopback,
        changed: Option<Instant>,
        flushes: Arc<Mutex<Vec<Option<Instant>>>>,
        fail: Arc<AtomicBool>,
        old: Arc<AtomicBool>,
    }

    /// Writes to a medium fail.
    fn disk_full() -> Failure {
        Failure {
            error: "disk full".to_owned(),
            effect: ferrite_ccw::Effect::EquipmentCheck,
        }
    }

    /// A printer that the next flush makes ready.
    struct NotReady {
        ready: bool,
        status: Option<u8>,
    }

    impl Device for NotReady {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            unit::UNIT_CHECK
        }
        fn status(&mut self) -> Option<u8> {
            self.status.take()
        }
        fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
            let ready = !std::mem::replace(&mut self.ready, true);
            if ready {
                self.status = Some(unit::DEVICE_END);
            }
            ferrite_ccw::Flushed {
                ready,
                ..ferrite_ccw::Flushed::default()
            }
        }
    }

    /// A device that a write-back makes ready has its device end asked for
    /// without another signal, though no failure was told of before.
    #[test]
    fn a_device_that_a_flush_makes_ready_presents_device_end() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        cc 1, not ready
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 0
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1, device end
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 0
        ]);
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(NotReady {
                ready: false,
                status: None,
            }),
        );
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u8(0x44).unwrap(), unit::UNIT_CHECK);
        // The signal that attaching the device left is used up, so that the
        // flush's own is what the next TIO finds.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(io.flush_all().is_empty());
        assert_eq!(run(&mut cpu, &mem, 2), [1, 0]);
        assert_eq!(mem.read_u8(0x44).unwrap(), unit::DEVICE_END);
    }

    impl Device for Cached {
        fn execute(&mut self, command: u8, data: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            let now = Instant::now();
            let at = if self.old.load(Ordering::SeqCst) {
                now.checked_sub(2 * WRITE_BACK_AGE).unwrap_or(now)
            } else {
                now
            };
            self.changed.get_or_insert(at);
            self.device.execute(command, data)
        }
        fn flush(&mut self, before: Option<Instant>) -> ferrite_ccw::Flushed {
            self.flushes.lock().unwrap().push(before);
            let failure = self.fail.load(Ordering::SeqCst).then(disk_full);
            if failure.is_none() && self.changed.is_some_and(|t| before.is_none_or(|b| t < b)) {
                self.changed = None;
            }
            ferrite_ccw::Flushed {
                oldest: self.changed,
                failure,
                ready: false,
                again: false,
            }
        }
    }

    #[test]
    fn what_devices_keep_of_their_media_is_written_back() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
            0x9D, 0x00, 0x06, 0x10, // TIO   X'610'        cc 1, cleared
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
        ]);
        let flushes = Arc::new(Mutex::new(Vec::new()));
        let fail = Arc::new(AtomicBool::new(false));
        let old = Arc::new(AtomicBool::new(false));
        cpu.io.attach(
            0x610,
            ChannelType::BlockMultiplexer,
            Box::new(Cached {
                device: Loopback::new(80),
                flushes: Arc::clone(&flushes),
                fail: Arc::clone(&fail),
                old: Arc::clone(&old),
                ..Cached::default()
            }),
        );
        let io = cpu.io.clone();
        // No channel program yet: nothing is due, no device is asked.
        assert!(io.write_back().is_empty());
        assert!(io.write_back_due().is_empty());
        assert!(flushes.lock().unwrap().is_empty());
        // After SIO: due in a second, not before.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let due = io.0.write_back_due.load(Ordering::Relaxed);
        assert!(due >= io.nanos(Instant::now()));
        assert!(due <= io.nanos(Instant::now() + WRITE_BACK_AGE));
        assert!(io.write_back_due().is_empty());
        assert!(flushes.lock().unwrap().is_empty());
        // Due: the devices write what was changed a second ago; the
        // change of the SIO is younger and stays, due when it is a second
        // old.
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert!(io.write_back_due().is_empty());
        let before = flushes.lock().unwrap().pop().unwrap().unwrap();
        assert!(before + WRITE_BACK_AGE <= Instant::now());
        assert_ne!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
        // A CPU waits: all is written, nothing more is due.
        assert!(io.write_back().is_empty());
        assert_eq!(flushes.lock().unwrap().pop(), Some(None));
        assert_eq!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
        assert!(io.write_back().is_empty());
        assert!(flushes.lock().unwrap().is_empty());
        // Writes fail: reported once, and a change older than a second
        // is tried again a second later, not at once.
        fail.store(true, Ordering::SeqCst);
        old.store(true, Ordering::SeqCst);
        assert_eq!(run(&mut cpu, &mem, 2), [1, 0]);
        let failed = vec![(0x610, Some(disk_full()))];
        assert_eq!(io.write_back(), failed);
        let retry = io.0.write_back_due.load(Ordering::Relaxed);
        assert!(retry >= io.nanos(Instant::now() + WRITE_BACK_AGE / 2));
        // Nor at the next wait of a CPU: no device is asked before it is
        // due.
        flushes.lock().unwrap().clear();
        assert!(io.write_back().is_empty());
        assert!(flushes.lock().unwrap().is_empty());
        // A channel program may have changed something else: the next wait
        // writes it.
        io.programmed();
        assert!(io.write_back().is_empty());
        assert_eq!(flushes.lock().unwrap().pop(), Some(None));
        assert_eq!(io.flush_all(), vec![(0x610, "disk full".to_owned())]);
        // They work again: reported once.
        fail.store(false, Ordering::SeqCst);
        assert!(io.write_back().is_empty());
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert_eq!(io.write_back(), vec![(0x610, None)]);
        assert!(io.flush_all().is_empty());
    }

    /// A device that waits for something of the host's, with its flushes.
    struct Waiting(Arc<Mutex<u32>>, Arc<AtomicBool>);

    impl Device for Waiting {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }

        fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
            *self.0.lock().unwrap() += 1;
            ferrite_ccw::Flushed {
                again: self.1.load(Ordering::SeqCst),
                ..ferrite_ccw::Flushed::default()
            }
        }
    }

    /// A device that wants to be asked again is asked each second, without
    /// a channel program, and not at each wait of a CPU.
    #[test]
    fn a_device_that_waits_is_asked_again_by_time_alone() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
            0x9D, 0x00, 0x06, 0x10, // TIO   X'610'        cc 1, cleared
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
        ]);
        let flushes = Arc::new(Mutex::new(0));
        let again = Arc::new(AtomicBool::new(true));
        cpu.io.attach(
            0x610,
            ChannelType::BlockMultiplexer,
            Box::new(Waiting(Arc::clone(&flushes), Arc::clone(&again))),
        );
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(io.write_back().is_empty());
        assert_eq!(*flushes.lock().unwrap(), 1);
        for asked in 1..5 {
            // Not at a wait before the time.
            io.0.write_back_due.store(
                io.nanos(Instant::now() + 3600 * WRITE_BACK_AGE),
                Ordering::Relaxed,
            );
            assert!(io.write_back().is_empty());
            assert_eq!(*flushes.lock().unwrap(), asked);
            // After it, and then it is due again.
            io.0.write_back_due.store(0, Ordering::Relaxed);
            assert!(io.write_back().is_empty());
            assert_eq!(*flushes.lock().unwrap(), asked + 1);
            assert_ne!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
        }
        again.store(false, Ordering::SeqCst);
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert!(io.write_back().is_empty());
        assert_eq!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
    }

    /// A printer whose file cannot be written: not ready, its output kept.
    struct Stuck(Arc<std::sync::atomic::AtomicU32>);

    impl Device for Stuck {
        fn execute(&mut self, command: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            // Sense is taken.
            if command == 0x04 {
                END
            } else {
                unit::UNIT_CHECK
            }
        }
        fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
            self.0.fetch_add(1, Ordering::SeqCst);
            ferrite_ccw::Flushed {
                oldest: Instant::now().checked_sub(2 * WRITE_BACK_AGE),
                failure: Some(disk_full()),
                ready: false,
                again: false,
            }
        }
    }

    /// Output that cannot be written is tried again when it is due, and not
    /// at the next wait after a start that the device rejected.
    #[test]
    fn a_rejected_start_brings_no_retry() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'        cc 0
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        cc 1, not ready
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        cc 1, not ready
        ]);
        let tries = Arc::new(std::sync::atomic::AtomicU32::new(0));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Stuck(Arc::clone(&tries))),
        );
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(io.write_back().len(), 1);
        io.write_back();
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        for _ in 0..2 {
            assert_eq!(run(&mut cpu, &mem, 1), [1]);
            io.write_back();
            assert_eq!(tries.load(Ordering::SeqCst), 1);
        }
        io.0.write_back_due.store(0, Ordering::Relaxed);
        io.write_back();
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }

    /// A rejected start alone has a write-back come, when it is due.
    #[test]
    fn a_rejected_start_alone_is_followed_by_a_write_back() {
        let (mut cpu, mem) = setup(&[0x9C, 0x00, 0x00, 0x0E]); // SIO X'00E'
        let tries = Arc::new(std::sync::atomic::AtomicU32::new(0));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Stuck(Arc::clone(&tries))),
        );
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert!(io.write_back().is_empty());
        assert_eq!(tries.load(Ordering::SeqCst), 0);
        assert_ne!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert_eq!(io.write_back().len(), 1);
    }

    /// A device whose write waits in the middle: what else happens then.
    struct Halting {
        begun: std::sync::mpsc::Sender<()>,
        go: std::sync::mpsc::Receiver<ferrite_ccw::Flushed>,
    }

    impl Device for Halting {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
            self.begun.send(()).unwrap();
            self.go.recv().unwrap()
        }
    }

    /// Of two write-backs at once, neither the time nor the end of the
    /// other counts as a channel program: what failed is tried again when it
    /// is due. A program that ran meanwhile does count, for the next wait.
    #[test]
    fn two_write_backs_at_once_and_a_program_between() {
        for program in [false, true] {
            let (begun, waits) = std::sync::mpsc::channel();
            let (go, held) = std::sync::mpsc::channel();
            let io = Io::default();
            io.attach(
                0x610,
                ChannelType::BlockMultiplexer,
                Box::new(Halting { begun, go: held }),
            );
            io.programmed();
            let first = std::thread::spawn({
                let io = io.clone();
                move || io.write_back()
            });
            waits.recv().unwrap();
            // The time that another write-back sets for its failed writes,
            // or a program's.
            io.0.write_back_due
                .store(io.nanos(Instant::now() + WRITE_BACK_AGE), Ordering::Release);
            if program {
                io.programmed();
            }
            go.send(ferrite_ccw::Flushed {
                oldest: Instant::now().checked_sub(2 * WRITE_BACK_AGE),
                failure: Some(disk_full()),
                ready: false,
                again: false,
            })
            .unwrap();
            assert_eq!(first.join().unwrap().len(), 1);
            // The next wait: the device is asked for the program alone.
            go.send(ferrite_ccw::Flushed::default()).unwrap();
            io.write_back();
            assert_eq!(waits.try_recv().is_ok(), program);
        }
    }

    /// A device that notes what it is to write, and has nothing left.
    struct Noted(Arc<Mutex<Vec<Option<Instant>>>>);

    impl Device for Noted {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn flush(&mut self, before: Option<Instant>) -> ferrite_ccw::Flushed {
            self.0.lock().unwrap().push(before);
            ferrite_ccw::Flushed::default()
        }
    }

    /// While a device's writes fail, the others are asked to write all they
    /// have at the next wait after a write-back of what is old, and with
    /// each retry.
    #[test]
    fn everything_is_written_while_another_output_fails() {
        let (mut cpu, mem) = setup(&[0x9C, 0x00, 0x06, 0x10]); // SIO X'610'
        let kind = ChannelType::BlockMultiplexer;
        let old = Instant::now().checked_sub(2 * WRITE_BACK_AGE);
        cpu.io.attach(
            0x610,
            kind,
            Box::new(Cached {
                changed: old,
                fail: Arc::new(AtomicBool::new(true)),
                ..Cached::default()
            }),
        );
        let flushes = Arc::new(Mutex::new(Vec::new()));
        cpu.io
            .attach(0x650, kind, Box::new(Noted(Arc::clone(&flushes))));
        let taken = || std::mem::take(&mut *flushes.lock().unwrap());
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(io.write_back(), vec![(0x610, Some(disk_full()))]);
        assert_eq!(taken(), [None]);
        // The time comes on a busy CPU after a channel program: only what
        // is old is written.
        io.programmed();
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert!(io.write_back_due().is_empty());
        assert!(matches!(taken()[..], [Some(_)]));
        // The next wait makes up for it, and the one after has nothing.
        assert!(io.write_back().is_empty());
        assert_eq!(taken(), [None]);
        assert!(io.write_back().is_empty());
        assert!(taken().is_empty());
        // The retry is one of everything, also after a run.
        io.0.write_back_due.store(0, Ordering::Relaxed);
        assert!(io.write_back_due().is_empty());
        assert_eq!(taken(), [None]);
        assert!(io.write_back().is_empty());
        assert!(taken().is_empty());
    }

    /// A device with something to pack: its compactor counts its passes.
    struct Packed {
        flushes: Arc<Mutex<Vec<Option<Instant>>>>,
        passes: Arc<std::sync::atomic::AtomicU32>,
    }

    struct Passes(Arc<std::sync::atomic::AtomicU32>);

    impl Compact for Passes {
        fn compact(&self, _: Option<Instant>) -> ferrite_ccw::Compacted {
            self.0.fetch_add(1, Ordering::SeqCst);
            ferrite_ccw::Compacted::default()
        }
    }

    impl Device for Packed {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn flush(&mut self, before: Option<Instant>) -> ferrite_ccw::Flushed {
            self.flushes.lock().unwrap().push(before);
            ferrite_ccw::Flushed::default()
        }
        fn compactor(&mut self) -> Option<Arc<dyn Compact>> {
            Some(Arc::new(Passes(Arc::clone(&self.passes))))
        }
    }

    /// The compactors of the devices that have one, by control unit; once
    /// they are taken, a CPU that waits leaves the packing to the writers
    /// and writes back as after a run, before a time.
    #[test]
    fn the_compactors_are_for_the_writers() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x01, 0x50, // SIO   X'150'
            0x9D, 0x00, 0x01, 0x50, // TIO   X'150'        cc 1, cleared
            0x9C, 0x00, 0x01, 0x50, // SIO   X'150'
        ]);
        let io = cpu.io.clone();
        // Devices without a compactor: none, and nothing changes.
        assert!(io.compactors().is_empty());
        assert!(!io.0.writers.load(Ordering::Acquire));
        let flushes = Arc::new(Mutex::new(Vec::new()));
        let passes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let drive = || {
            Box::new(Packed {
                flushes: Arc::clone(&flushes),
                passes: Arc::clone(&passes),
            })
        };
        let kind = ChannelType::BlockMultiplexer;
        let control = ControlUnit::new(Some(0x011));
        io.attach_to(0, 0x150, kind, &control, drive());
        io.attach_to(0, 0x151, kind, &control, drive());
        io.attach_in(1, 0x250, kind, drive());
        // Without writers a CPU that waits has everything written.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(io.write_back().is_empty());
        assert_eq!(*flushes.lock().unwrap(), [None, None, None]);
        flushes.lock().unwrap().clear();
        // Two drives of one storage control, and one of another.
        let groups = io.compactors();
        let addresses: Vec<Vec<u16>> = groups
            .iter()
            .map(|g| g.iter().map(|(a, _)| *a).collect())
            .collect();
        assert_eq!(addresses, [vec![0x150, 0x151], vec![0x250]]);
        for (_, c) in groups.iter().flatten() {
            assert_eq!(c.compact(None), ferrite_ccw::Compacted::default());
        }
        assert_eq!(passes.load(Ordering::SeqCst), 3);
        // With writers a CPU that waits has nothing to write: it asks
        // the devices when that is due, as after a run, for what was
        // changed a second ago.
        assert_eq!(run(&mut cpu, &mem, 2), [1, 0]);
        assert!(io.write_back().is_empty());
        assert!(flushes.lock().unwrap().is_empty());
        io.0.write_back_due.store(0, Ordering::Relaxed);
        let now = Instant::now();
        assert!(io.write_back().is_empty());
        let before = std::mem::take(&mut *flushes.lock().unwrap());
        assert_eq!(before.len(), 3);
        for b in before {
            let b = b.expect("before a time");
            assert!(b + WRITE_BACK_AGE <= Instant::now());
            assert!(b + WRITE_BACK_AGE + Duration::from_millis(500) >= now);
        }
        // At the end everything is written, writers or not.
        assert!(io.flush_all().is_empty());
        assert_eq!(*flushes.lock().unwrap(), [None, None, None]);
    }

    /// A loopback device that has attention of its own to present once
    /// the host side says so.
    struct Attention {
        device: Loopback,
        attention: Arc<AtomicBool>,
    }

    impl Device for Attention {
        fn execute(&mut self, command: u8, data: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            self.device.execute(command, data)
        }
        fn status(&mut self) -> Option<u8> {
            self.attention
                .swap(false, Ordering::SeqCst)
                .then_some(unit::ATTENTION)
        }
    }

    /// A signal while the devices are asked is not lost: here the device
    /// asked last stands for another thread whose event, for the device
    /// asked first, comes during the poll; the next poll asks again, and
    /// the attention is presented.
    #[test]
    fn a_signal_while_the_devices_are_asked() {
        struct Late {
            io: Io,
            event: Arc<AtomicBool>,
            done: bool,
        }
        impl Device for Late {
            fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
                unit::CHANNEL_END | unit::DEVICE_END
            }
            fn status(&mut self) -> Option<u8> {
                if !std::mem::replace(&mut self.done, true) {
                    self.event.store(true, Ordering::SeqCst);
                    self.io.0.signalled[0].store(true, Ordering::Release);
                }
                None
            }
        }
        let (mut cpu, mem) = setup(&[
            0x18, 0x11, // LR    1,1
            0x18, 0x22, // LR    2,2
        ]);
        let attention = Arc::new(AtomicBool::new(false));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Attention {
                device: Loopback::new(80),
                attention: Arc::clone(&attention),
            }),
        );
        let io = cpu.io.clone();
        cpu.io.attach(
            0x10E,
            ChannelType::Selector,
            Box::new(Late {
                io,
                event: Arc::clone(&attention),
                done: false,
            }),
        );
        cpu.io.signal();
        run(&mut cpu, &mem, 1);
        assert!(attention.load(Ordering::SeqCst));
        assert!(cpu.io.signalled(0));
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
    }

    /// A device whose attention is due at a time ([`Device::status_due`]).
    struct Due {
        at: u64,
        now: u64,
        presented: bool,
    }

    impl Device for Due {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn status_due(&mut self, now: u64) -> Option<u64> {
            self.now = now;
            (now < self.at && !self.presented).then_some(self.at)
        }
        fn status(&mut self) -> Option<u8> {
            if self.now < self.at || self.presented {
                return None;
            }
            self.presented = true;
            Some(unit::ATTENTION)
        }
    }

    /// Status that a device presents from some time on: the channel asks
    /// again at that time without another signal, also a CPU that waits,
    /// and through a trace; then no more.
    #[test]
    fn a_device_is_asked_again_when_its_status_is_due() {
        for traced in [false, true] {
            let (mut cpu, mem) = setup(&[]);
            if traced {
                cpu.io.trace([0x00F]);
            }
            let start = cpu.tod.base;
            let at = start + 50_000;
            cpu.io.attach(
                0x00F,
                ChannelType::ByteMultiplexer,
                Box::new(Due {
                    at,
                    now: 0,
                    presented: false,
                }),
            );
            cpu.io.signal();
            let compares = IoCompares::of(&cpu);
            cpu.io.poll(0, &mem, start, compares);
            assert_eq!(cpu.io.timers(0), at, "{traced}");
            assert!(!cpu.io.signalled(0));
            assert_eq!(cpu.next_io_event(), Some(50_000));
            cpu.io.poll(0, &mem, at - 1, IoCompares::of(&cpu));
            cpu.psw.system_mask = 0x02;
            cpu.cr[2] = 0x8000_0000;
            assert_eq!(cpu.io_condition(), None);
            cpu.io.poll(0, &mem, at, IoCompares::of(&cpu));
            assert_eq!(cpu.io.timers(0), NOT_DUE);
            cpu.tod.base = at;
            assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00F));
            assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
        }
    }

    #[test]
    fn a_signal_waits_for_the_pending_condition_to_be_cleared() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x18, 0x11, //             LR    1,1
            0x18, 0x22, //             LR    2,2
        ]);
        let attention = Arc::new(AtomicBool::new(false));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Attention {
                device: Loopback::new(80),
                attention: Arc::clone(&attention),
            }),
        );
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        // The host side signals while channel end and device end are
        // pending: the device is not asked, and the CPU, disabled, does
        // not stop to look again after each instruction.
        attention.store(true, Ordering::SeqCst);
        cpu.io.signal();
        run(&mut cpu, &mem, 1);
        assert!(!cpu.io.signalled(0));
        assert!(attention.load(Ordering::SeqCst));
        run(&mut cpu, &mem, 1);
        // The ending is presented; then the device is asked, and its
        // attention follows, with the CCW address and count zero.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        assert!(cpu.io.signalled(0));
        cpu.psw.system_mask = 0x02;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
        assert!(!attention.load(Ordering::SeqCst));
    }

    /// Each channel set has a lock of its own: while another set is
    /// locked, as by the CPU that works in it, this CPU starts I/O,
    /// tests it, asks its devices and looks for its next event.
    #[test]
    fn a_channel_set_locked_does_not_hold_up_another() {
        use std::sync::mpsc;
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1, cleared
        ]);
        cpu.io.attach_in(
            1,
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(80)),
        );
        let io = cpu.io.clone();
        let (held, holds) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        // Set 1 is held until this CPU is through, ten seconds at most.
        let holder = std::thread::spawn(move || {
            let set = io.set(1);
            held.send(()).unwrap();
            let in_time = released.recv_timeout(Duration::from_secs(10)).is_ok();
            drop(set);
            in_time
        });
        holds.recv().unwrap();
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        cpu.io.signal();
        cpu.io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        assert!(!cpu.io.signalled(0));
        assert_eq!(cpu.next_io_event(), None);
        release.send(()).unwrap();
        assert!(holder.join().unwrap(), "the CPU waited for the other set");
        // The set that was locked was not asked: its signal stands.
        assert!(cpu.io.0.signalled[1].load(Ordering::Acquire));
    }

    /// A CPU asks the devices of the channel set connected to it. A
    /// signal is for every set, as it does not say which device; the
    /// devices of a set connected to no CPU are asked when a CPU is
    /// connected to it.
    #[test]
    fn the_devices_of_a_channel_set_are_asked_by_its_cpu() {
        let (mut cpu, mem) = setup(&[
            0xB2, 0x00, 0x00, 0x01, // CONCS X'001'
        ]);
        let attention = Arc::new(AtomicBool::new(false));
        cpu.io.attach_in(
            1,
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Attention {
                device: Loopback::new(80),
                attention: Arc::clone(&attention),
            }),
        );
        let io = cpu.io.clone();
        attention.store(true, Ordering::SeqCst);
        io.signal();
        // A CPU without a channel set asks none.
        assert!(!io.signalled(1));
        io.poll(1, &mem, cpu.tod.value, IoCompares::NONE);
        assert!(io.signalled(0));
        assert!(attention.load(Ordering::SeqCst));
        // CPU 0 asks set 0: the device of set 1 keeps its attention.
        io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        assert!(!io.signalled(0));
        assert!(attention.load(Ordering::SeqCst));
        assert!(io.0.signalled[1].load(Ordering::Acquire));
        // No device of a set that does not exist.
        assert!(io.with_device_in(1, 0x00E, |_| ()).is_some());
        assert!(io.with_device_in(CHANNEL_SETS, 0x00E, |_| ()).is_none());
        // Set 1 connected to CPU 0: its devices are asked, and the
        // attention is an interruption condition.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(io.channel_set(0), Some(1));
        assert!(io.signalled(0));
        io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        assert!(!attention.load(Ordering::SeqCst));
        assert!(!io.signalled(0));
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0xFFFF_FFFF;
        let (address, c) = cpu.io_condition().unwrap();
        assert_eq!((address, c.unit), (0x00E, unit::ATTENTION));
        // Presented, it is cleared, and the set's devices are asked
        // again.
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert!(io.0.signalled[1].load(Ordering::Acquire));
        assert!(!io.0.signalled[0].load(Ordering::Acquire));
        assert!(cpu.io_condition().is_none());
        // So they are when an I/O instruction stores status (cc 1), and
        // after CLEAR CHANNEL; no other set is.
        mem.write(
            0x2000,
            &[
                0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
                0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1
                0x9F, 0x01, 0x00, 0x00, // CLRCH X'000'
            ],
        )
        .unwrap();
        io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(!io.0.signalled[1].load(Ordering::Acquire));
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert!(io.0.signalled[1].load(Ordering::Acquire));
        io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        assert!(!io.0.signalled[1].load(Ordering::Acquire));
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(io.0.signalled[1].load(Ordering::Acquire));
        assert!(!io.0.signalled[0].load(Ordering::Acquire));
        // The timers of the programs that wait are the set's too.
        io.poll(0, &mem, cpu.tod.value, IoCompares::NONE);
        io.timer_at(0, Some(999));
        assert_eq!(io.timers(0), NOT_DUE);
        io.timer_at(1, Some(777));
        assert_eq!(io.timers(0), 777);
        assert_eq!(io.timers(1), NOT_DUE);
        // Before the timer the devices are not asked. At it those of
        // this CPU's set are: none of its programs waits, so no timer is
        // left there; the other set's stays.
        io.poll(0, &mem, 776, IoCompares::NONE);
        assert_eq!(io.timers(0), 777);
        io.poll(0, &mem, 777, IoCompares::NONE);
        assert_eq!(io.timers(0), NOT_DUE);
        io.disconnect(1, 0);
        assert_eq!(io.timers(0), NOT_DUE);
        io.connect(0, 0).unwrap();
        assert_eq!(io.timers(0), 999);
    }

    /// What a CPU last found does not hold after an I/O instruction: a
    /// program started while the CPU is enabled interrupts. The events
    /// of a channel the CPU is not enabled for do not count for its next
    /// event.
    #[test]
    fn a_program_started_while_the_cpu_is_enabled() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x11, // SIO   X'611'
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
        ]);
        // The programs write; X'611' presents its device end later.
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        let mut later = Loopback::new(80);
        later.device_end_after = Some(10_000);
        cpu.io
            .attach(0x611, ChannelType::BlockMultiplexer, Box::new(later));
        // Enabled for channel 0 alone.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert!(cpu.io_condition().is_none());
        // Channel 6: its ending is pending and its device end is to
        // come, and neither counts.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.next_io_event(), None);
        // Enabled for it, the device end is the next event.
        cpu.cr[2] = 0x8200_0000;
        assert!(matches!(cpu.next_io_event(), Some(t) if t <= 10_000));
        cpu.cr[2] = 0x8000_0000;
        // Channel 0: the ending interrupts.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
    }

    /// STOSM turns on masks of channels in a run (D126). The program, at
    /// X'1000' (R11): SIO and TIO of `device`, a write whose device end
    /// comes 10,000 units after its ending, which TIO stores; BCT 8 in a
    /// loop, disabled; STOSM X'900',`or`; AR 7,5 and BCT 9 in a loop; LPSW
    /// of a disabled wait. A unit of time an instruction. With `first`,
    /// the CPU begins at X'FFC' enabled as STOSM will enable it, so that
    /// it has found the conditions for these masks before, and STNSM
    /// X'900',X'00' there disables it. In steps, in runs of varying length
    /// and in long runs: the same steps, last step, PSW, registers, clock
    /// and storage. The steps made, the last, R7 and the I/O old PSW's
    /// instruction address.
    fn stosm_enables_io(
        ec: bool,
        device: u16,
        (or, first): (u8, bool),
        cr2: u32,
        (r8, r9): (u32, u32),
    ) -> (u64, Step, u32, u32) {
        let [hi, lo] = device.to_be_bytes();
        let machine = || {
            let (mut cpu, mem) = setup(&[
                0x9C, 0x00, hi, lo, //   SIO   device
                0x9D, 0x00, hi, lo, //   TIO   device
                0x46, 0x80, 0xB0, 0x08, // BCT   8,8(0,11)
                0xAD, or, 0x09, 0x00, // STOSM X'900',or
                0x1A, 0x75, //             AR    7,5
                0x46, 0x90, 0xB0, 0x10, // BCT   9,X'10'(0,11)
                0x82, 0x00, 0xB0, 0xF0, // LPSW  X'F0'(11)
            ]);
            mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
            // A write of 80 bytes.
            mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
                .unwrap();
            let mut later = Loopback::new(80);
            later.device_end_after = Some(10_000);
            cpu.io
                .attach(device, ChannelType::BlockMultiplexer, Box::new(later));
            cpu.psw = Psw::from_bytes([0, if ec { 0x08 } else { 0 }, 0, 0, 0, 0, 0x10, 0]);
            if first {
                mem.write(0xFFC, &[0xAC, 0x00, 0x09, 0x00]).unwrap();
                cpu.psw.address = 0xFFC;
                cpu.psw.system_mask = or;
            }
            cpu.time_per_instruction = 1;
            cpu.cr[2] = cr2;
            cpu.gpr[5] = 1;
            (cpu.gpr[8], cpu.gpr[9], cpu.gpr[11]) = (r8, r9, 0x1000);
            (cpu, mem)
        };
        let told = |cpu: &Cpu, mem: &MainStorage| {
            let mut all = vec![0u8; 64 * 1024];
            mem.read(0, &mut all).unwrap();
            (cpu.psw, *cpu.gpr, cpu.tod.value, all)
        };
        let (mut cpu, mem) = machine();
        let mut n = 0;
        let step = loop {
            n += 1;
            match cpu.step(&mem) {
                Step::Executed => assert!(n < 1_000_000, "no end"),
                step => break step,
            }
        };
        let expected = told(&cpu, &mem);
        for long in [false, true] {
            let (mut other, mem) = machine();
            let mut m = 0;
            let last = loop {
                let (k, step) = other.run(&mem, if long { 1_000_000 } else { 1 + m % 997 });
                m += k;
                if step != Step::Executed {
                    break step;
                }
                assert!(m < 1_000_000, "no end");
            };
            let what = format!(
                "EC {ec}, {device:03X}, STOSM {or:02X} {first}, CR2 {cr2:08X}, long {long}"
            );
            assert_eq!((m, &last), (n, &step), "{what}");
            assert!(told(&other, &mem) == expected, "{what}");
        }
        (n, step, cpu.gpr[7], mem.read_u32(60).unwrap() & 0x00FF_FFFF)
    }

    /// D126, Q3 and Q6: an I/O interruption condition that STOSM enables
    /// in a run is taken as in steps: pending at the STOSM (due after
    /// the run began, while the CPU was disabled), it is taken before
    /// the next instruction; due later, the run ends before it is due.
    /// The masks as `io_condition` has them: in the EC mode PSW bit 6
    /// with CR2; in the BC mode bits 0-5 for channels 0-5, bit 6 with
    /// CR2 for the others (GA22-7000-10, pp. 4-6, 4-8).
    #[test]
    fn stosm_enables_an_io_interruption_in_a_run() {
        let io = |a: u16| Step::IoInterruption(a);
        let (pending, later) = ((20_000, 100), (100, 50_000));
        // The EC mode: STOSM X'02' with channel 6 enabled by CR2. Pending:
        // taken after the STOSM, before AR.
        let (n, step, r7, at) = stosm_enables_io(true, 0x611, (0x02, false), 0x8200_0000, pending);
        assert_eq!((n, step, r7, at), (20_004, io(0x611), 0, 0x1010));
        // Due later: in the loop after it.
        let (_, step, r7, _) = stosm_enables_io(true, 0x611, (0x02, false), 0x8200_0000, later);
        assert_eq!(step, io(0x611));
        assert!(r7 > 4_000 && r7 < 6_000, "{r7}");
        // Channel 6 masked by CR2, or the external mask turned on alone:
        // no interruption, the wait.
        for (or, cr2) in [(0x02, 0x8000_0000), (0x01, 0x8200_0000)] {
            for case in [pending, later] {
                let (_, step, r7, _) = stosm_enables_io(true, 0x611, (or, false), cr2, case);
                assert_eq!((step, r7), (Step::Wait, case.1), "{or:02X} {cr2:08X}");
            }
        }
        // The BC mode, channel 6: bit 6 with CR2's bit 6, off, then on.
        for case in [pending, later] {
            let (_, step, ..) = stosm_enables_io(false, 0x611, (0x02, false), 0x8000_0000, case);
            assert_eq!(step, Step::Wait);
        }
        let (n, step, r7, at) = stosm_enables_io(false, 0x611, (0x02, false), 0x8200_0000, pending);
        assert_eq!((n, step, r7, at), (20_004, io(0x611), 0, 0x1010));
        let (_, step, r7, _) = stosm_enables_io(false, 0x611, (0x02, false), 0x8200_0000, later);
        assert_eq!(step, io(0x611));
        assert!(r7 > 4_000 && r7 < 6_000, "{r7}");
        // The BC mode, channel 5: bit 5 (X'04') enables it whatever CR2
        // has, bit 6 does not.
        let (n, step, r7, at) = stosm_enables_io(false, 0x511, (0x04, false), 0, pending);
        assert_eq!((n, step, r7, at), (20_004, io(0x511), 0, 0x1010));
        let (_, step, r7, _) = stosm_enables_io(false, 0x511, (0x04, false), 0, later);
        assert_eq!(step, io(0x511));
        assert!(r7 > 4_000 && r7 < 6_000, "{r7}");
        let (_, step, ..) = stosm_enables_io(false, 0x511, (0x02, false), 0xFFFF_FFFF, pending);
        assert_eq!(step, Step::Wait);
        // Enabled before as STOSM enables it: what the CPU found then, with
        // these masks, was before the START I/O. Pending at the STOSM, or
        // due later.
        for (ec, device, or, cr2) in [
            (true, 0x611, 0x02, 0x8200_0000),
            (false, 0x611, 0x02, 0x8200_0000),
            (false, 0x511, 0x04, 0),
        ] {
            let (n, step, r7, at) = stosm_enables_io(ec, device, (or, true), cr2, pending);
            assert_eq!((n, step, r7, at), (20_005, io(device), 0, 0x1010));
            let (_, step, r7, _) = stosm_enables_io(ec, device, (or, true), cr2, later);
            assert_eq!(step, io(device));
            assert!(r7 > 4_000 && r7 < 6_000, "{r7}");
        }
    }

    /// [`setup`] with the devices' endings at once, as the real-time
    /// mode has them, and the CPU enabled for channel 0; register 1
    /// addresses the program.
    fn untimed(code: &[u8]) -> (Cpu, MainStorage) {
        let (mut cpu, mem) = setup(code);
        cpu.io.untimed();
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        cpu.gpr[1] = 0x1000;
        (cpu, mem)
    }

    const SIO: [u8; 4] = [0x9C, 0x00, 0x00, 0x0E]; // SIO   X'00E'
    const AGAIN: [u8; 4] = [0x47, 0xF0, 0x10, 0x04]; // B     4(,1)

    /// After a START I/O the CPU takes no I/O interruption for
    /// [`crate::cpu::IO_HOLD`] instructions in the supervisor state, and
    /// then the one that was pending all the while (D97).
    #[test]
    fn a_cpu_that_started_io_is_not_interrupted_at_once() {
        use crate::cpu::IO_HOLD;
        let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.io_hold, IO_HOLD);
        // The ending is pending in the subchannel, as ever.
        assert!(cpu.next_io_event().is_none());
        for n in 0..IO_HOLD {
            assert_eq!(cpu.step(&mem), Step::Executed, "instruction {n}");
        }
        assert_eq!(cpu.io_hold, 0);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        // Runs end where the hold does: the same steps, and the same
        // interruption after them.
        let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
        assert_eq!(
            cpu.run(&mem, 3 * IO_HOLD),
            (IO_HOLD + 2, Step::IoInterruption(0x00E))
        );
    }

    /// START I/O FAST RELEASE holds as START I/O does.
    #[test]
    fn start_io_fast_release_holds_too() {
        let (mut cpu, mem) = untimed(&[[0x9C, 0x01, 0x00, 0x0E], AGAIN].concat());
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        assert_eq!(cpu.io_hold, crate::cpu::IO_HOLD - 1);
    }

    /// A CPU that waits is not held: it takes the interruption of the
    /// program it started as soon as it has loaded the wait PSW. Nothing
    /// would wake it for a condition that was pending before it waited.
    #[test]
    fn a_cpu_that_waits_after_start_io_takes_the_interruption() {
        let (mut cpu, mem) = untimed(&[SIO, [0x82, 0x00, 0x09, 0x00]].concat()); // LPSW X'900'
        // Enabled for I/O, in the wait state.
        mem.write(0x900, &[0x02, 0x0A, 0, 0, 0, 0, 0x10, 0x08])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        assert!(cpu.psw.wait);
        // Nothing is left of the hold for when the CPU waits no more.
        assert_eq!(cpu.io_hold, 0);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        // The old PSW is the wait PSW.
        assert_eq!(mem.read_u64(56).unwrap(), 0x020A_0000_0000_1008);
    }

    /// In the problem state the count holds nothing: what is left of it
    /// goes when the supervisor returns to the program. The time of
    /// D139 holds there instead, and once it has passed the program has
    /// its interruption before its next instruction. And the count does
    /// not come back with the supervisor state.
    #[test]
    fn a_cpu_that_leaves_the_supervisor_state_takes_the_interruption() {
        let (mut cpu, mem) = untimed(&[SIO, [0x82, 0x00, 0x09, 0x00]].concat()); // LPSW X'900'
        // Enabled for I/O, in the problem state.
        mem.write(0x900, &[0x02, 0x09, 0, 0, 0, 0, 0x10, 0x08])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        // Still in the supervisor state: nothing to take.
        assert!(cpu.io_condition().is_none());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(cpu.psw.problem);
        assert_eq!(cpu.io_hold, 0);
        // The time has not passed yet (D139).
        assert!(cpu.io_condition().is_none());
        cpu.tod.base = cpu.io_hold_until;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(56).unwrap(), 0x0209_0000_0000_1008);
        // The I/O new PSW is in the supervisor state: no hold is left
        // for the next condition.
        assert!(!cpu.psw.problem);
        assert_eq!(cpu.io_hold, 0);
    }

    /// A CPU in the problem state takes the ending of its own START I/O
    /// once its TOD clock has passed the instruction's by
    /// [`crate::cpu::IO_HOLD_TIME`], and executes on until then (D139).
    /// A run ends where the time does, after as many instructions as
    /// steps: here a quarter of a microsecond each.
    #[test]
    fn the_problem_state_holds_for_a_time() {
        use crate::cpu::IO_HOLD_TIME;
        let code = [SIO, [0x82, 0x00, 0x09, 0x00]].concat(); // LPSW X'900'
        let program = [0x47, 0xF0, 0x10, 0x08]; // X'1008': B *
        let start = |cpu: &mut Cpu, mem: &MainStorage| {
            mem.write(0x1008, &program).unwrap();
            // Enabled for I/O, in the problem state, at X'1008'.
            mem.write(0x900, &[0x02, 0x09, 0, 0, 0, 0, 0x10, 0x08])
                .unwrap();
            assert_eq!(run(cpu, mem, 1), [0]);
            assert_eq!(
                cpu.io_hold_until,
                cpu.tod.value - cpu.time_per_instruction + IO_HOLD_TIME
            );
        };
        let (mut cpu, mem) = untimed(&code);
        start(&mut cpu, &mem);
        let mut steps = 0u64;
        let step = loop {
            match cpu.step(&mem) {
                Step::Executed => steps += 1,
                other => break other,
            }
        };
        assert_eq!(step, Step::IoInterruption(0x00E));
        // The LPSW and the branches, until the time has passed: the
        // START I/O's own time counts towards it.
        assert_eq!(steps, IO_HOLD_TIME / cpu.time_per_instruction - 1);
        assert_eq!(mem.read_u64(56).unwrap(), 0x0209_0000_0000_1008);
        let (mut cpu, mem) = untimed(&code);
        start(&mut cpu, &mem);
        assert_eq!(
            cpu.run(&mem, 10 * steps),
            (steps + 1, Step::IoInterruption(0x00E))
        );
    }

    /// Only the problem state holds for the time: a CPU that waits takes
    /// the ending at once, also with the problem bit on, and a reset ends
    /// the hold.
    #[test]
    fn the_time_holds_in_the_problem_state_alone() {
        let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(cpu.io_hold_until > cpu.tod.value);
        cpu.io_hold = 0;
        // The supervisor state, the count spent: the condition.
        assert!(cpu.io_condition().is_some());
        cpu.psw.problem = true;
        assert!(cpu.io_condition().is_none());
        cpu.psw.wait = true;
        assert!(cpu.io_condition().is_some());
        cpu.psw.wait = false;
        cpu.reset(Reset::Cpu);
        assert_eq!(cpu.io_hold_until, 0);
    }

    /// With a host clock (the real-time mode) the run that begins after
    /// the clock has passed the hold's end takes the interruption at its
    /// first instruction, as a run finds a timer that is due; the CPU's
    /// thread lets the clock's time pass before each slice. Before the
    /// end, the loop goes to its limit (D139).
    #[test]
    fn with_a_host_clock_the_run_after_the_end_takes_it() {
        use crate::cpu::IO_HOLD_TIME;
        use std::cell::Cell;
        use std::rc::Rc;
        let (mut cpu, mem) = untimed(&[SIO, [0x82, 0x00, 0x09, 0x00]].concat()); // LPSW X'900'
        mem.write(0x1008, &[0x47, 0xF0, 0x10, 0x08]).unwrap(); // B *
        mem.write(0x900, &[0x02, 0x09, 0, 0, 0, 0, 0x10, 0x08])
            .unwrap();
        let host = Rc::new(Cell::new(0u64));
        let now = Rc::clone(&host);
        cpu.host_clock = Some(crate::HostClock::new(move || now.get()));
        cpu.virtual_wait = false;
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        assert!(cpu.psw.problem);
        let end = cpu.io_hold_until;
        host.set(IO_HOLD_TIME - 1);
        cpu.sync_time(&mem);
        assert!(cpu.tod.value < end);
        assert_eq!(cpu.run(&mem, 1000), (1000, Step::Executed));
        host.set(IO_HOLD_TIME);
        cpu.sync_time(&mem);
        assert_eq!(cpu.run(&mem, 1000), (1, Step::IoInterruption(0x00E)));
    }

    /// Each accepted START I/O sets the end anew from its own time: two
    /// in a row hold until the second's time and H (D139).
    #[test]
    fn the_last_start_io_sets_the_end() {
        use crate::cpu::IO_HOLD_TIME;
        let (mut cpu, mem) = untimed(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
        ]);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let first = cpu.io_hold_until;
        let at = cpu.tod.value;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.io_hold_until, at + IO_HOLD_TIME);
        assert!(cpu.io_hold_until > first);
    }

    /// The two holds do not pass into each other: a CPU that leaves the
    /// problem state for the supervisor state within the time has no
    /// count there (the count went with the problem state), and so takes
    /// its interruption; back in the problem state within the time, it is
    /// held again, to the same end (D97, D139).
    #[test]
    fn the_count_and_the_time_stay_apart() {
        let (mut cpu, mem) = untimed(&[SIO, [0x82, 0x00, 0x09, 0x00]].concat()); // LPSW X'900'
        mem.write(0x900, &[0x02, 0x09, 0, 0, 0, 0, 0x10, 0x08])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        assert!(cpu.psw.problem);
        assert_eq!(cpu.io_hold, 0);
        let end = cpu.io_hold_until;
        assert!(cpu.io_condition().is_none());
        cpu.psw.problem = false;
        assert!(cpu.io_condition().is_some());
        assert_eq!(cpu.io_hold, 0);
        cpu.psw.problem = true;
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.io_hold_until, end);
    }

    /// The hold of D139 is on the CPU's time base, which SET CLOCK does
    /// not move (D124): a clock set far forward and then far back after
    /// the START I/O neither ends the hold nor draws it out.
    #[test]
    fn set_clock_moves_no_hold() {
        const SCK: [u8; 8] = [0xB2, 0x04, 0x02, 0x00, 0xB2, 0x04, 0x02, 0x08];
        let (mut cpu, mem) = untimed(&[&SIO[..], &SCK, &AGAIN].concat());
        mem.write_u64(0x200, 1 << 60).unwrap();
        mem.write_u64(0x208, 0x100).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let until = cpu.io_hold_until;
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        assert_eq!(cpu.tod.value, 0x100 + cpu.instruction_time());
        assert_eq!(cpu.io_hold_until, until);
        cpu.io_hold = 0;
        cpu.psw.problem = true;
        assert!(cpu.io_condition().is_none());
        cpu.tod.base = until - 1;
        assert!(cpu.io_condition().is_none());
        cpu.tod.base = until;
        assert!(cpu.io_condition().is_some());
    }

    /// With devices that take their times nothing is held, neither by
    /// the count nor by the time (D97, D139).
    #[test]
    fn timed_devices_set_no_hold() {
        let (mut cpu, mem) = setup(&[SIO, AGAIN].concat());
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        cpu.gpr[1] = 0x1000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.io_hold, 0);
        assert_eq!(cpu.io_hold_until, 0);
    }

    /// The hold is where the condition is asked for, by the PSW as it
    /// is then: with what is left of the count unchanged, a CPU in the
    /// wait state has its condition, one in the supervisor state has
    /// none, and one in the problem state has it once the time of D139
    /// has passed.
    #[test]
    fn the_hold_goes_by_the_psw_where_the_condition_is_asked_for() {
        let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let left = cpu.io_hold;
        assert!(cpu.io_condition().is_none());
        cpu.psw.wait = true;
        assert!(cpu.io_condition().is_some());
        cpu.psw.wait = false;
        cpu.psw.problem = true;
        assert!(cpu.io_condition().is_none());
        let now = cpu.tod.base;
        cpu.tod.base = cpu.io_hold_until;
        assert!(cpu.io_condition().is_some());
        cpu.tod.base = now;
        cpu.psw.problem = false;
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.io_hold, left);
    }

    /// An interruption whose new PSW is in the problem state ends a
    /// hold as an instruction does: the external one, at a point where
    /// no instruction is counted, and the supervisor call's.
    #[test]
    fn a_new_psw_in_the_problem_state_ends_the_hold() {
        let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
        mem.write(88, &[0x00, 0x09, 0, 0, 0, 0, 0x11, 0x00])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        // The interrupt key, with its mask in CR0 and the external mask.
        cpu.psw.system_mask |= 0x01;
        cpu.cr[0] |= 0x0000_0040;
        cpu.interrupt_key_pending = true;
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x0040));
        assert!(cpu.psw.problem);
        assert_eq!(cpu.io_hold, 0);
        // SVC 0, with a new PSW in the problem state at X'1100'.
        let (mut cpu, mem) = untimed(&[SIO, [0x0A, 0x00, 0x00, 0x00]].concat());
        mem.write(96, &[0x00, 0x09, 0, 0, 0, 0, 0x11, 0x00])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_ne!(cpu.io_hold, 0);
        assert_eq!(cpu.step(&mem), Step::SupervisorCall(0));
        assert!(cpu.psw.problem);
        assert_eq!(cpu.io_hold, 0);
    }

    /// Only a START I/O that was accepted holds, and each one anew:
    /// condition codes 1, 2 and 3 leave what is left of the count.
    #[test]
    fn each_accepted_start_io_holds_anew() {
        use crate::cpu::IO_HOLD;
        let (mut cpu, mem) = untimed(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        pending: cc 2
            0x9C, 0x00, 0x00, 0x0F, // SIO   X'00F'        no device: cc 3
            0x9D, 0x00, 0x06, 0x10, // TIO   X'610'        available: cc 0
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'        a no-op: cc 1
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
        ]);
        // Another I/O instruction with condition code 0 is no START I/O.
        assert_eq!(run(&mut cpu, &mem, 4), [0, 2, 3, 0]);
        assert_eq!(cpu.io_hold, IO_HOLD - 3);
        mem.write(0x800, &[0x03, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(cpu.io_hold, IO_HOLD - 4);
        mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.io_hold, IO_HOLD);
    }

    /// Nothing is held in the subchannel: TEST I/O stores the ending
    /// while the CPU takes no interruption, and none follows.
    #[test]
    fn test_io_has_the_ending_while_the_cpu_holds() {
        let (mut cpu, mem) = untimed(
            &[
                SIO,
                [0x9D, 0x00, 0x00, 0x0E], // TIO   X'00E'        cc 1
                [0x47, 0xF0, 0x10, 0x08], // B     8(,1)
            ]
            .concat(),
        );
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        let (n, step) = cpu.run(&mem, 2 * crate::cpu::IO_HOLD);
        assert_eq!((n, step), (2 * crate::cpu::IO_HOLD, Step::Executed));
    }

    /// With devices that take their times there is no hold: virtual
    /// time and the deterministic mode are as they were, and the CPU
    /// takes the interruption at the instruction after the START I/O.
    #[test]
    fn devices_with_their_times_hold_nothing() {
        let (mut cpu, mem) = setup(&[SIO, AGAIN].concat());
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        cpu.gpr[1] = 0x1000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(cpu.io_hold, 0);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
    }

    /// A reset ends a hold.
    #[test]
    fn a_reset_ends_the_hold() {
        for kind in [crate::cpu::Reset::Cpu, crate::cpu::Reset::InitialCpu] {
            let (mut cpu, mem) = untimed(&[SIO, AGAIN].concat());
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            assert_ne!(cpu.io_hold, 0);
            cpu.reset(kind);
            assert_eq!(cpu.io_hold, 0);
        }
    }

    /// A CPU disabled for every channel has no condition and no next
    /// event, and what it found with the masks it had stays: enabled as
    /// before, it does not look at the devices again, nor where a bit of
    /// the system mask changed that masks no channel. With other masks
    /// it looks, and what became pending meanwhile is found.
    #[test]
    fn a_cpu_disabled_and_enabled_as_before() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
        ]);
        // What a CPU that looked at the devices would have found anew.
        const MARK: u64 = u64::MAX - 1;
        // The EC mode, enabled for channel 0.
        cpu.psw.system_mask = 0x03;
        cpu.cr[2] = 0x8000_0000;
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.io_summary_next(), u64::MAX);
        cpu.io_summary.next.set(MARK);
        // Disabled, with the external mask and without.
        for mask in [0x01, 0x00, 0x04] {
            cpu.psw.system_mask = mask;
            assert!(cpu.io_condition().is_none());
            assert_eq!(cpu.io_summary_next(), u64::MAX, "{mask:02X}");
        }
        // Enabled again, with other bits beside the I/O mask.
        for mask in [0x02, 0x06, 0x03] {
            cpu.psw.system_mask = mask;
            assert!(cpu.io_condition().is_none());
            assert_eq!(cpu.io_summary_next(), MARK, "{mask:02X}");
        }
        // For another channel too: looked at.
        cpu.cr[2] = 0x8200_0000;
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.io_summary_next(), u64::MAX);
        // The BC mode: bits 0-5 mask channels 0-5, bit 6 the others.
        cpu.psw.ec = false;
        cpu.psw.system_mask = 0x80;
        assert!(cpu.io_condition().is_none());
        cpu.io_summary.next.set(MARK);
        for mask in [0x81, 0x00, 0x01, 0x80] {
            cpu.psw.system_mask = mask;
            assert!(cpu.io_condition().is_none());
            let next = if mask & 0x80 == 0 { u64::MAX } else { MARK };
            assert_eq!(cpu.io_summary_next(), next, "{mask:02X}");
        }
        cpu.psw.system_mask = 0x40;
        assert!(cpu.io_condition().is_none());
        assert_eq!(cpu.io_summary_next(), u64::MAX);
        // A program of channel 6 ends while the CPU is disabled: with bit
        // 6 alone the CPU is enabled for it.
        cpu.io_summary.next.set(MARK);
        cpu.psw.system_mask = 0x00;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(cpu.io_condition().is_none());
        cpu.psw.system_mask = 0x40;
        assert!(cpu.io_condition().is_none());
        cpu.psw.system_mask = 0x02;
        assert_eq!(cpu.io_condition().map(|(a, _)| a), Some(0x610));
        // In the EC mode again, a program of channel 0 ends while the CPU
        // is disabled: what it found before does not hold.
        cpu.psw.ec = true;
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert!(cpu.io_condition().is_none());
        cpu.psw.system_mask = 0x00;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(cpu.io_condition().is_none());
        cpu.psw.system_mask = 0x02;
        assert_eq!(cpu.io_condition().map(|(a, _)| a), Some(0x00E));
        // The mode is part of what the summary is good for: bit 6 alone
        // masks channel 0 in the EC mode, and not in the BC mode.
        cpu.psw.ec = false;
        assert!(cpu.io_condition().is_none());
        cpu.psw.ec = true;
        assert_eq!(cpu.io_condition().map(|(a, _)| a), Some(0x00E));
    }

    /// A CPU without a channel set has no device to load from: the load
    /// connects each set to its home CPU, and CPU 4 is none's.
    #[test]
    fn a_cpu_without_a_channel_set_cannot_load() {
        let config = crate::mp::Configuration::new(5);
        let mut cpu = config.cpu(4);
        let mem = MainStorage::new(64 * 1024);
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(80)),
        );
        assert_eq!(cpu.ipl(&mem, 0x00E), Err(IplError::NotOperational));
        assert_eq!(cpu.io.channel_set(4), None);
    }

    /// The I/O addresses traced are those named.
    #[test]
    fn the_addresses_traced() {
        let io = Io::default();
        assert!(!io.traced(0x00E));
        io.trace([0x00E, 0x150]);
        assert!(io.traced(0x00E));
        assert!(io.traced(0x150));
        assert!(!io.traced(0x00F));
    }

    /// A device that keeps the time base each of its programs starts at
    /// (D232 Q10).
    struct Clocked(Arc<Mutex<Vec<Option<u64>>>>);

    impl Device for Clocked {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn started(&mut self, now: Option<u64>) {
            self.0.lock().unwrap().push(now);
        }
    }

    /// START I/O starts its device at the CPU's time base while the disks
    /// rotate and the devices take their times (D232 Q1 (b), Q10), through
    /// a trace as well; otherwise, and by default, without one.
    #[test]
    fn a_program_starts_its_device_at_the_time_base() {
        let base = 0x1234_5000;
        for (rotate, untimed, traced, rotating) in [
            (false, false, false, false),
            (true, false, false, true),
            (true, true, false, false),
            (true, false, true, true),
        ] {
            let (mut cpu, mem) = setup(&[0x9C, 0x00, 0x00, 0x0F]);
            if rotate {
                cpu.io.rotate();
            }
            if untimed {
                cpu.io.untimed();
            }
            if traced {
                cpu.io.trace([0x00F]);
            }
            let starts = Arc::new(Mutex::new(Vec::new()));
            cpu.io.attach(
                0x00F,
                ChannelType::ByteMultiplexer,
                Box::new(Clocked(Arc::clone(&starts))),
            );
            cpu.tod.base = base;
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            let expected = vec![rotating.then_some(base)];
            assert_eq!(
                *starts.lock().unwrap(),
                expected,
                "{rotate} {untimed} {traced}"
            );
        }
    }

    /// A device whose write-back takes until the test says so, ten
    /// seconds at most (`late`), and which keeps a change that is due far
    /// in the future.
    struct Slow {
        entered: std::sync::mpsc::Sender<()>,
        go: std::sync::mpsc::Receiver<()>,
        late: Arc<AtomicBool>,
    }

    impl Device for Slow {
        fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            END
        }
        fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
            self.entered.send(()).unwrap();
            if self.go.recv_timeout(Duration::from_secs(10)).is_err() {
                self.late.store(true, Ordering::SeqCst);
            }
            ferrite_ccw::Flushed {
                oldest: Some(Instant::now() + 60 * WRITE_BACK_AGE),
                failure: None,
                ready: false,
                again: false,
            }
        }
    }

    /// A device writes its changes back with its control unit held and no
    /// channel set locked: meanwhile the CPU works with a device of
    /// another control unit. A program that runs meanwhile makes a
    /// write-back due in a second, whatever the write-back that runs
    /// finds.
    #[test]
    fn a_write_back_holds_up_only_its_control_unit() {
        use std::sync::mpsc;
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9C, 0x00, 0x00, 0x0F, // SIO   X'00F'
        ]);
        cpu.io.attach(
            0x00F,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(80)),
        );
        let (entered, enters) = mpsc::channel();
        let (go, goes) = mpsc::channel();
        let late = Arc::new(AtomicBool::new(false));
        cpu.io.attach(
            0x610,
            ChannelType::BlockMultiplexer,
            Box::new(Slow {
                entered,
                go: goes,
                late: Arc::clone(&late),
            }),
        );
        let io = cpu.io.clone();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let writer = std::thread::spawn({
            let io = io.clone();
            move || io.write_back()
        });
        // The writer is in the write-back of X'610': nothing is due but
        // what comes from here on.
        enters.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(io.0.write_back_due.load(Ordering::Relaxed), NOT_DUE);
        // The CPU goes on with X'00F'. (Were its devices to be asked
        // after a signal, it would wait for the control unit that
        // writes, as for any that is held.)
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        // A device of the control unit that writes is waited for.
        let (told, hears) = mpsc::channel();
        let waiter = std::thread::spawn({
            let io = io.clone();
            move || told.send(io.with_device(0x610, |_| ())).unwrap()
        });
        assert!(hears.recv_timeout(Duration::from_millis(100)).is_err());
        go.send(()).unwrap();
        assert!(writer.join().unwrap().is_empty());
        assert!(
            !late.load(Ordering::SeqCst),
            "the CPU waited for the writer"
        );
        assert_eq!(hears.recv_timeout(Duration::from_secs(10)), Ok(Some(())));
        waiter.join().unwrap();
        // The SIO that ran meanwhile is due in a second, not when the
        // write-back's own finding is.
        let due = io.0.write_back_due.load(Ordering::Relaxed);
        assert!(due <= io.nanos(Instant::now() + WRITE_BACK_AGE));
    }

    /// Two write-backs at once tell a medium's change of state once.
    #[test]
    fn two_write_backs_tell_a_failure_once() {
        use std::sync::mpsc;
        struct Fails {
            entered: mpsc::Sender<()>,
            go: Arc<(Mutex<bool>, std::sync::Condvar)>,
        }
        impl Device for Fails {
            fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
                END
            }
            fn flush(&mut self, _: Option<Instant>) -> ferrite_ccw::Flushed {
                let _ = self.entered.send(());
                let (open, cv) = &*self.go;
                let mut open = open.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
                ferrite_ccw::Flushed {
                    oldest: None,
                    failure: Some(disk_full()),
                    ready: false,
                    again: false,
                }
            }
        }
        let io = Io::default();
        let (entered, enters) = mpsc::channel();
        let go = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        io.attach(
            0x150,
            ChannelType::BlockMultiplexer,
            Box::new(Fails {
                entered,
                go: Arc::clone(&go),
            }),
        );
        let writers: Vec<_> = (0..2)
            .map(|_| {
                let io = io.clone();
                std::thread::spawn(move || io.flush_devices(None, Instant::now()))
            })
            .collect();
        // One writes; the other has the device's state as it was and
        // waits for the control unit.
        enters.recv_timeout(Duration::from_secs(10)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        *go.0.lock().unwrap() = true;
        go.1.notify_all();
        let (mut changes, mut failing) = (Vec::new(), Vec::new());
        for w in writers {
            let (c, f) = w.join().unwrap();
            changes.extend(c);
            failing.extend(f);
        }
        assert_eq!(changes, [(0x150, Some(disk_full()))]);
        assert_eq!(failing.len(), 2);
    }

    #[test]
    fn bc_mode_masks_and_channel_sets() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x06, 0x10, // SIO   X'610'
            0xB2, 0x01, 0x00, 0x00, // DISCS X'000'
            0x9D, 0x00, 0x06, 0x10, // TIO   X'610'        not connected: cc 3
            0xB2, 0x00, 0x00, 0x00, // CONCS X'000'
        ]);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        assert_eq!(run(&mut cpu, &mem, 4), [0, 0, 3, 0]);
        // Channel 6: PSW bit 6 and CR2 bit 6; channel masks 0-5 do not
        // apply.
        cpu.psw.system_mask = 0xFC;
        cpu.cr[2] = 0xFFFF_FFFF;
        assert!(cpu.io_condition().is_none());
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x0200_0000;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x610));
        // BC mode: the I/O address in the old PSW.
        assert_eq!(mem.read_u16(58).unwrap(), 0x0610);
    }

    #[test]
    fn clear_channel_and_program_reset() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
            0x9F, 0x01, 0x00, 0x00, // CLRCH X'000'
            0x9F, 0x00, 0x00, 0x00, // TCH   X'000'        cc 0
        ]);
        assert_eq!(run(&mut cpu, &mem, 3), [0, 0, 0]);
    }
    /// A device of another CPC (D135), on a control unit marked shared:
    /// held there, TEST I/O and HALT I/O find it working (cc 1; TEST I/O
    /// stores busy); its control unit busy to this channel (D217), TEST
    /// I/O stores busy and status modifier; its server out of reach, it is
    /// not operational to START I/O, TEST I/O and HALT I/O (cc 3); free,
    /// TEST I/O finds it available. On a control unit not shared the
    /// device is not asked: the path before D135.
    #[test]
    fn a_device_held_by_another_cpc_or_out_of_reach() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU8, Ordering};
        /// 0 free, 1 held by another interface, 2 out of reach, 3 its
        /// control unit busy.
        struct Shared(Arc<AtomicU8>);
        impl Device for Shared {
            fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
                END
            }
            fn busy_elsewhere(&mut self) -> u8 {
                match self.0.load(Ordering::Relaxed) {
                    1 => unit::BUSY,
                    3 => unit::BUSY | unit::STATUS_MODIFIER,
                    _ => 0,
                }
            }
            fn operational(&mut self) -> bool {
                self.0.load(Ordering::Relaxed) != 2
            }
        }
        let (mut cpu, mem) = setup(&[
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1, busy
            0x9E, 0x00, 0x00, 0x0E, // HIO   X'00E'        cc 1, busy
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 1, busy, SM
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 3
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        cc 3
            0x9E, 0x00, 0x00, 0x0E, // HIO   X'00E'        cc 3
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 0
        ]);
        let state = Arc::new(AtomicU8::new(1));
        let control = ControlUnit::new(None);
        control.share();
        cpu.io.attach_to(
            0,
            0x00E,
            ChannelType::ByteMultiplexer,
            &control,
            Box::new(Shared(state.clone())),
        );
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_1000_0000);
        mem.write(64, &[0; 8]).unwrap();
        // HALT I/O answers as for a device working here: cc 1, with a
        // working device's status.
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        state.store(3, Ordering::Relaxed);
        mem.write(64, &[0; 8]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_5000_0000);
        state.store(2, Ordering::Relaxed);
        assert_eq!(run(&mut cpu, &mem, 3), [3, 3, 3]);
        state.store(0, Ordering::Relaxed);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        // Not shared: not asked, so not out of reach.
        let (mut cpu, mem) = setup(&[
            0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'        cc 0
            0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'        cc 0
        ]);
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Shared(Arc::new(AtomicU8::new(2)))),
        );
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
    }
}

#[cfg(test)]
mod waiting_tests {
    use super::*;
    use crate::{Psw, Step};
    use ferrite_ccw::loopback::Loopback;
    use ferrite_ccw::{DataTransfer, channel, unit};
    use std::sync::Mutex;

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// A loopback device that the test types lines at.
    struct Typed(Arc<Mutex<Loopback>>);

    impl Device for Typed {
        fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
            self.0.lock().unwrap().execute(command, data)
        }
        fn chain_end(&mut self) {
            self.0.lock().unwrap().chain_end();
        }
        fn waiting(&mut self) -> bool {
            self.0.lock().unwrap().waiting()
        }
        fn halt(&mut self) -> u8 {
            self.0.lock().unwrap().halt()
        }
        fn reset(&mut self) {
            self.0.lock().unwrap().reset();
        }
        fn deferred(&mut self) -> Option<(u64, u8)> {
            self.0.lock().unwrap().deferred()
        }
    }

    /// A CPU at X'1000' with the code, the I/O new PSW (EC, disabled) at
    /// X'2000', and at X'00E' a device whose read X'0A' of 10 bytes to
    /// X'3000' (the CAW at X'800') waits for a line.
    fn setup(code: &[u8]) -> (Cpu, MainStorage, Arc<Mutex<Loopback>>) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(120, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x0A, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x0A])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        let dev = Arc::new(Mutex::new(Loopback::new(10)));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Typed(Arc::clone(&dev))),
        );
        (cpu, mem, dev)
    }

    fn run(cpu: &mut Cpu, mem: &MainStorage, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                assert_eq!(cpu.step(mem), Step::Executed);
                cpu.psw.cc
            })
            .collect()
    }

    const SIO: [u8; 4] = [0x9C, 0x00, 0x00, 0x0E];
    const TIO: [u8; 4] = [0x9D, 0x00, 0x00, 0x0E];
    const HIO: [u8; 4] = [0x9E, 0x00, 0x00, 0x0E];
    const NOP: [u8; 4] = [0x47, 0x00, 0x00, 0x00];

    /// A device whose command waits up to `limit` TOD-clock units after
    /// it began, or after the test pokes it, as a line's timer between
    /// characters, and then ends with unit check.
    struct Timer {
        limit: u64,
        poked: Arc<std::sync::atomic::AtomicU8>,
        deadline: Option<u64>,
        expired: bool,
    }

    /// The test pokes the [`Timer`]: its timer starts again.
    const POKE: u8 = 1;
    /// The test pokes the [`Timer`]: its command ends normally.
    const DONE: u8 = 2;

    impl Device for Timer {
        fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
            if self.expired {
                END | unit::UNIT_CHECK
            } else if self.poked.load(Ordering::SeqCst) == DONE {
                END
            } else {
                0
            }
        }
        fn waiting(&mut self) -> bool {
            !self.expired && self.poked.load(Ordering::SeqCst) != DONE
        }
        fn timer(&mut self, now: u64) -> Option<u64> {
            if self
                .poked
                .compare_exchange(POKE, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
                || self.deadline.is_none()
            {
                self.deadline = Some(now + self.limit);
            }
            self.expired |= self.deadline.is_some_and(|t| now >= t);
            if self.expired { None } else { self.deadline }
        }
    }

    /// The CPU of [`setup`], enabled for I/O on channel 0, with a
    /// [`Timer`] at X'00F' and the code; the poke.
    fn timed(limit: u64, code: &[u8]) -> (Cpu, MainStorage, Arc<std::sync::atomic::AtomicU8>) {
        let (mut cpu, mem, _) = setup(code);
        let poked = Arc::new(std::sync::atomic::AtomicU8::new(0));
        cpu.io.attach(
            0x00F,
            ChannelType::ByteMultiplexer,
            Box::new(Timer {
                limit,
                poked: Arc::clone(&poked),
                deadline: None,
                expired: false,
            }),
        );
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        (cpu, mem, poked)
    }

    const SIO_F: [u8; 4] = [0x9C, 0x00, 0x00, 0x0F];
    /// B 4(1), at X'1004' with GR1 X'1000': a loop.
    const LOOP: [u8; 4] = [0x47, 0xF0, 0x10, 0x04];

    #[test]
    fn a_device_timer_ends_the_command_in_an_enabled_wait() {
        let limit = 1_000_000;
        let (mut cpu, mem, _) = timed(limit, &SIO_F);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let t0 = cpu.tod.value;
        // Waiting, virtual time passes to the device's timer.
        cpu.psw.wait = true;
        let mut steps = 0;
        let step = loop {
            steps += 1;
            match cpu.step(&mem) {
                Step::Wait if steps < 10 => {}
                other => break other,
            }
        };
        assert_eq!(step, Step::IoInterruption(0x00F));
        assert!(cpu.tod.value >= t0 + limit - cpu.instruction_time());
        assert!(cpu.tod.value < t0 + limit + 10 * cpu.instruction_time());
        assert_eq!(
            mem.read_u16(68).unwrap() >> 8,
            u16::from(END | unit::UNIT_CHECK)
        );
        // The program ended: no timer is left.
        assert_eq!(cpu.io.timers(0), NOT_DUE);
    }

    /// A device whose command waits until the test pokes it [`DONE`], and
    /// that refuses the halt signal, as Hercules' CTCT Read (H49).
    struct Stubborn(Arc<std::sync::atomic::AtomicU8>);

    impl Device for Stubborn {
        fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
            if self.0.load(Ordering::SeqCst) == DONE {
                END
            } else {
                0
            }
        }
        fn waiting(&mut self) -> bool {
            self.0.load(Ordering::SeqCst) != DONE
        }
        fn refuses_halt(&mut self) -> bool {
            true
        }
    }

    #[test]
    fn a_device_that_refuses_the_halt_goes_on_waiting() {
        const SIO_D: [u8; 4] = [0x9C, 0x00, 0x00, 0x0D];
        const HIO_D: [u8; 4] = [0x9E, 0x00, 0x00, 0x0D];
        const HDV_D: [u8; 4] = [0x9E, 0x01, 0x00, 0x0D];
        const TIO_D: [u8; 4] = [0x9D, 0x00, 0x00, 0x0D];
        let (mut cpu, mem, _) = setup(&[SIO_D, HIO_D, HDV_D, TIO_D].concat());
        let poked = Arc::new(std::sync::atomic::AtomicU8::new(0));
        cpu.io.attach(
            0x00D,
            ChannelType::ByteMultiplexer,
            Box::new(Stubborn(Arc::clone(&poked))),
        );
        mem.write(64, &[0xFF; 8]).unwrap();
        // HIO and HDV: cc 2, no CSW stored; the program still works.
        assert_eq!(run(&mut cpu, &mem, 4), [0, 2, 2, 2]);
        assert_eq!(mem.read_u64(64).unwrap(), u64::MAX);
        // It ends when the device no longer waits.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        poked.store(DONE, Ordering::SeqCst);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00D));
        assert_eq!(mem.read_u16(68).unwrap() >> 8, u16::from(END));
    }

    #[test]
    fn a_command_that_ends_before_its_timer_leaves_none() {
        let limit = 1_000_000;
        let (mut cpu, mem, poked) = timed(limit, &[SIO_F, LOOP].concat());
        cpu.gpr[1] = 0x1000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_ne!(cpu.io.timers(0), NOT_DUE);
        poked.store(DONE, Ordering::SeqCst);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00F));
        assert_eq!(mem.read_u16(68).unwrap() >> 8, u16::from(END));
        assert_eq!(cpu.io.timers(0), NOT_DUE);
    }

    /// A device's timer is on the time base of the CPU whose channel set
    /// it is in, which SET CLOCK does not move (D124): with the clock set
    /// far forward and then far back while the command waits, the device
    /// ends when it would have without.
    #[test]
    fn set_clock_moves_no_device_timer() {
        const SCK: [u8; 8] = [0xB2, 0x04, 0x02, 0x00, 0xB2, 0x04, 0x02, 0x08];
        let limit = 1_000_000;
        let (mut cpu, mem, _) = timed(limit, &[&SIO_F[..], &SCK, &LOOP].concat());
        mem.write_u64(0x200, 1 << 60).unwrap();
        mem.write_u64(0x208, 0x100).unwrap();
        cpu.gpr[1] = 0x1008;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let t0 = cpu.tod.base;
        assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
        let step = loop {
            match cpu.step(&mem) {
                Step::Executed => {}
                other => break other,
            }
        };
        assert_eq!(step, Step::IoInterruption(0x00F));
        assert!(cpu.tod.base >= t0 + limit - cpu.instruction_time());
        assert!(cpu.tod.base <= t0 + limit + 2 * cpu.instruction_time());
        // The clock was set back meanwhile.
        assert!(cpu.tod.value < cpu.tod.base);
    }

    #[test]
    fn a_timer_already_due_is_no_next_event() {
        let (mut cpu, _mem, _) = timed(1, &SIO_F);
        cpu.psw.system_mask = 0;
        cpu.tod.base = 1000;
        assert_eq!(cpu.next_io_event(), None);
        cpu.io.timer_at(0, Some(999));
        assert_eq!(cpu.next_io_event(), None);
        cpu.io.timer_at(0, Some(800));
        assert_eq!(cpu.next_io_event(), None);
        cpu.io.0.timers[0].store(1500, Ordering::Release);
        assert_eq!(cpu.next_io_event(), Some(500));
    }

    #[test]
    fn a_device_timer_ends_the_command_while_the_cpu_runs() {
        let limit = 1_000_000;
        let (mut cpu, mem, poked) = timed(limit, &[SIO_F, LOOP].concat());
        cpu.gpr[1] = 0x1000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let t0 = cpu.tod.value;
        let until = |cpu: &mut Cpu, mem: &MainStorage, t: u64| {
            while cpu.tod.value < t {
                assert_eq!(cpu.step(mem), Step::Executed, "at {}", cpu.tod.value);
            }
        };
        // Halfway, the device starts its timer again (a character came).
        until(&mut cpu, &mem, t0 + limit / 2);
        let t1 = cpu.tod.value;
        poked.store(POKE, Ordering::SeqCst);
        cpu.io.signal();
        until(&mut cpu, &mem, t0 + limit + limit / 4);
        let step = loop {
            match cpu.step(&mem) {
                Step::Executed => {}
                other => break other,
            }
        };
        assert_eq!(step, Step::IoInterruption(0x00F));
        assert!(cpu.tod.value >= t1 + limit);
        assert!(cpu.tod.value <= t1 + limit + 2 * cpu.instruction_time());
    }

    /// With a host clock no run is bounded by a device's timer: the timer
    /// that is due is found where a run begins, as a step finds it, also
    /// in a program that makes no step, because all its instructions
    /// are a run's (the loop by itself, and with an STOSM that ends each
    /// run).
    #[test]
    fn a_device_timer_due_where_a_run_begins() {
        use std::cell::Cell;
        use std::rc::Rc;
        let limit = 1_000_000;
        // STOSM X'300',X'00'; B 4(1)
        let with_stosm = [SIO_F, [0xAD, 0x00, 0x03, 0x00], LOOP].concat();
        for code in [[SIO_F, LOOP].concat(), with_stosm] {
            let (mut cpu, mem, _) = timed(limit, &code);
            cpu.gpr[1] = 0x1000;
            let host = Rc::new(Cell::new(0u64));
            let now = Rc::clone(&host);
            cpu.host_clock = Some(crate::HostClock::new(move || now.get()));
            cpu.virtual_wait = false;
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            // Before the timer the loop goes to its limit.
            host.set(limit / 2);
            cpu.sync_time(&mem);
            assert_eq!(cpu.run(&mem, 1000), (1000, Step::Executed));
            // After it, the run that begins asks the device, whose
            // command ends with the timer's unit check.
            host.set(2 * limit);
            cpu.sync_time(&mem);
            let (n, step) = cpu.run(&mem, 1000);
            assert_eq!((n, step), (1, Step::IoInterruption(0x00F)));
            assert_eq!(
                mem.read_u16(68).unwrap() >> 8,
                u16::from(END | unit::UNIT_CHECK)
            );
        }
    }

    #[test]
    fn a_device_timer_bounds_a_run_of_instructions() {
        let limit = 1_000_000;
        let (mut cpu, mem, _) = timed(limit, &[SIO_F, LOOP].concat());
        cpu.gpr[1] = 0x1000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let t0 = cpu.tod.value;
        let (_, step) = cpu.run(&mem, 10 * limit);
        assert_eq!(step, Step::IoInterruption(0x00F));
        // The timer began at the SIO, an instruction before t0.
        assert!(cpu.tod.value + cpu.instruction_time() >= t0 + limit);
        assert!(cpu.tod.value <= t0 + limit + 2 * cpu.instruction_time());
    }

    #[test]
    fn a_run_goes_on_after_an_io_interruption() {
        let limit = 1_000_000;
        let start = || {
            let (mut cpu, mem, _) = timed(limit, &[SIO_F, LOOP].concat());
            cpu.gpr[1] = 0x1000;
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            (cpu, mem)
        };
        // The steps up to the interruption and with it.
        let (mut cpu, mem) = start();
        let (n, step) = cpu.run(&mem, 10 * limit);
        assert_eq!(step, Step::IoInterruption(0x00F));
        // With an I/O new PSW that leads back to the loop, disabled, the
        // run goes on after it.
        let (mut cpu, mem) = start();
        mem.write(120, &[0, 0, 0, 0, 0, 0, 0x10, 0x04]).unwrap();
        assert_eq!(cpu.run_on(&mem, n + 5), (n + 5, Step::Executed));
        // The interruption was taken: the device's address is stored
        // (EC mode, locations 186 and 187).
        assert_eq!(mem.read_u32(184).unwrap() & 0xFFFF, 0x000F);
    }

    #[test]
    fn a_device_timer_runs_while_the_cpu_is_disabled() {
        // The program polls with TEST I/O, disabled for interruptions.
        let limit = 1_000_000;
        let tio: [u8; 4] = [0x9D, 0x00, 0x00, 0x0F];
        let bc2: [u8; 4] = [0x47, 0x20, 0x10, 0x04];
        let (mut cpu, mem, _) = timed(limit, &[SIO_F, tio, bc2].concat());
        cpu.gpr[1] = 0x1000;
        cpu.psw.system_mask = 0;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let t0 = cpu.tod.value;
        let mut n = 0;
        while cpu.psw.address != 0x100C {
            assert_eq!(cpu.step(&mem), Step::Executed);
            n += 1;
            assert!(n < 10_000_000, "TIO never ends the loop");
        }
        assert!(cpu.tod.value + cpu.instruction_time() >= t0 + limit);
        assert_eq!(cpu.psw.cc, 1);
        assert_eq!(
            mem.read_u16(68).unwrap() >> 8,
            u16::from(END | unit::UNIT_CHECK)
        );
    }

    #[test]
    fn the_subchannel_works_while_the_read_waits() {
        let (mut cpu, mem, dev) = setup(&[SIO, TIO, SIO, NOP, NOP].concat());
        // Accepted; then working: TIO and SIO give cc 2.
        assert_eq!(run(&mut cpu, &mem, 3), [0, 2, 2]);
        // Enabled, but nothing to present while it waits, and the waiting
        // device does not keep the CPU looking.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        assert_eq!(run(&mut cpu, &mem, 1), [2]);
        assert!(!cpu.io.signalled(0));
        // A line typed: the read goes on and ends.
        dev.lock().unwrap().line = Some(vec![0xC8, 0xC9]);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        // CE DE, incorrect length, 8 bytes left.
        let csw = u64::from(END) << 24 | u64::from(channel::INCORRECT_LENGTH) << 16 | 8;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_0000 | csw);
        assert_eq!(mem.read_u16(0x3000).unwrap(), 0xC8C9);
        assert_eq!(dev.lock().unwrap().chains, 1);
    }

    /// An io compare at `address` with `action`, for every CPU.
    fn io_compare(address: u32, action: crate::compare::Action) -> crate::compare::Compare {
        crate::compare::Compare {
            reference: crate::compare::Reference::Io,
            address,
            space: crate::compare::Space::Absolute,
            action,
            cpu: None,
        }
    }

    /// D218's io compare: a read into the compare's byte stops the CPU at
    /// the end of the START I/O whose program made it (Q4 (b)), a byte
    /// beside the data does not match, and the CCW's fetch is traced.
    #[test]
    fn an_io_compare_stops_at_the_end_of_start_io() {
        use crate::compare::{Action, Referenced, Source, Stop};
        let (mut cpu, mem, dev) = setup(&[SIO, NOP, NOP].concat());
        dev.lock().unwrap().line = Some(vec![0xC8, 0xC9]);
        let config = cpu.config.clone();
        assert_eq!(config.set_compare(io_compare(0x3001, Action::Stop)), Ok(1));
        assert_eq!(config.set_compare(io_compare(0x3002, Action::Stop)), Ok(2));
        assert_eq!(config.set_compare(io_compare(0x804, Action::Trace)), Ok(3));
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(mem.read_u16(0x3000).unwrap(), 0xC8C9);
        cpu.step(&mem);
        assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1004));
        let device = Source::Device {
            set: 0,
            address: 0x00E,
        };
        assert_eq!(
            config.stops().kept,
            [Stop {
                compare: 1,
                source: device,
                referenced: Referenced::IoRead,
                address: 0x3001,
                psw: None,
            }]
        );
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        assert_eq!(
            (
                trace[0].compare,
                trace[0].source,
                trace[0].referenced,
                trace[0].address,
                trace[0].psw
            ),
            (3, device, Referenced::Ccw, 0x804, None)
        );
        assert_eq!((config.hits(1), config.hits(2), config.hits(3)), (1, 0, 1));
    }

    /// A program that goes on when its device has its data is compared
    /// with the io compares of the CPU that asks the device.
    #[test]
    fn an_io_compare_sees_a_program_that_goes_on() {
        use crate::compare::{Action, Referenced};
        let (mut cpu, mem, dev) = setup(&[SIO, NOP, NOP].concat());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let config = cpu.config.clone();
        config
            .set_compare(io_compare(0x3000, Action::Trace))
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert!(config.trace(None).is_empty());
        dev.lock().unwrap().line = Some(vec![0xC8]);
        cpu.io.signal();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        assert_eq!(
            (trace[0].referenced, trace[0].address),
            (Referenced::IoRead, 0x3000)
        );
    }

    /// A compare set while the CPU is stopped, which it has not taken yet,
    /// applies to the load's channel program: the load's reset keeps the
    /// order to take it, and the load takes it (D218).
    #[test]
    fn a_load_takes_the_compares_set_before_it() {
        use crate::compare::{Action, Referenced};
        use crate::mp::order;
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = Cpu::new();
        let mut dev = Loopback::new(24);
        dev.record[0..8].copy_from_slice(&[0x00, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
        dev.record[8..16].copy_from_slice(&[0x01, 0, 0, 0, 0x20, 0, 0, 0x04]);
        cpu.io
            .attach(0x00E, ChannelType::ByteMultiplexer, Box::new(dev));
        let config = cpu.config.clone();
        assert_eq!(config.set_compare(io_compare(0x8, Action::Trace)), Ok(1));
        assert_ne!(config.orders(0) & order::TESTS, 0);
        cpu.ipl_at(&mem, 0x00E, RateControl::Process).unwrap();
        assert_eq!(config.orders(0) & order::TESTS, 0);
        let seen: Vec<_> = config
            .trace(None)
            .iter()
            .map(|e| (e.compare, e.referenced, e.address))
            .collect();
        assert!(seen.contains(&(1, Referenced::IoRead, 0x8)), "{seen:?}");
        assert!(seen.contains(&(1, Referenced::Ccw, 0x8)), "{seen:?}");
    }

    #[test]
    fn untimed_a_read_that_waited_has_its_device_end_at_once() {
        for timed in [true, false] {
            let (mut cpu, mem, dev) = setup(&[SIO, NOP, TIO].concat());
            // The read chained (with SLI) to a write of a byte, whose device
            // end comes after its channel end.
            mem.write(0x800, &[0x0A, 0x00, 0x30, 0x00, 0x60, 0x00, 0x00, 0x0A])
                .unwrap();
            mem.write(0x808, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x01])
                .unwrap();
            dev.lock().unwrap().device_end_after = Some(10_000);
            if !timed {
                cpu.io.untimed();
            }
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            // A line typed: the read goes on, and the program ends with the
            // write's channel end; device end comes 10000 units later, or at
            // once without the devices' times. TIO clears the channel end;
            // the next finds the device working, or its device end.
            dev.lock().unwrap().line = Some(vec![0xC8]);
            cpu.io.signal();
            assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
            assert_eq!(mem.read_u16(68).unwrap() >> 8, u16::from(unit::CHANNEL_END));
            cpu.psw.address = 0x1008;
            assert_eq!(run(&mut cpu, &mem, 1), [1]);
            let status = if timed { unit::BUSY } else { unit::DEVICE_END };
            assert_eq!(
                mem.read_u16(68).unwrap() >> 8,
                u16::from(status),
                "timed {timed}"
            );
        }
    }

    #[test]
    fn halt_io_ends_the_read_that_waits() {
        let (mut cpu, mem, dev) = setup(&[SIO, HIO, TIO].concat());
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        // HIO: cc 1 with the status portion zero; then the ending is
        // pending and TIO stores it: CE DE, incorrect length, the count.
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(mem.read_u16(68).unwrap(), 0);
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        let csw = u64::from(END) << 24 | u64::from(channel::INCORRECT_LENGTH) << 16 | 10;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_0000 | csw);
        assert_eq!(
            {
                let d = dev.lock().unwrap();
                (d.halts, d.chains)
            },
            (1, 1)
        );
    }

    #[test]
    fn clear_io_discontinues_the_read_that_waits() {
        const CLRIO: [u8; 4] = [0x9D, 0x01, 0x00, 0x0E];
        // Without block-multiplexing control, CLRIO is TIO: cc 2.
        let (mut cpu, mem, _) = setup(&[SIO, CLRIO].concat());
        assert_eq!(run(&mut cpu, &mem, 2), [0, 2]);
        // With it: cc 1, the CSW of the read with status zero and its
        // count; then nothing is pending.
        let (mut cpu, mem, dev) = setup(&[SIO, CLRIO, TIO].concat());
        cpu.cr[0] |= 0x8000_0000;
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_000A);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(
            {
                let d = dev.lock().unwrap();
                (d.halts, d.chains)
            },
            (1, 1)
        );
    }

    #[test]
    fn a_reset_ends_the_wait() {
        let (mut cpu, mem, dev) = setup(&[SIO, TIO].concat());
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        cpu.io.reset();
        assert!(!dev.lock().unwrap().waits);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
    }

    /// The read of [`setup`] with the PCI flag.
    fn with_pci(mem: &MainStorage) {
        mem.write(0x800, &[0x0A, 0x00, 0x30, 0x00, 0x08, 0x00, 0x00, 0x0A])
            .unwrap();
    }

    /// Enabled for channel 0 in the EC mode.
    fn enable(cpu: &mut Cpu) {
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
    }

    /// A read that stores its bytes as they arrive and waits between
    /// them, as a start/stop line's (D168).
    struct Arriving(Arc<Mutex<(Vec<u8>, bool)>>);

    impl Device for Arriving {
        fn execute(&mut self, _: u8, data: &mut dyn DataTransfer) -> u8 {
            let mut a = self.0.lock().unwrap();
            let bytes = std::mem::take(&mut a.0);
            data.store(&bytes);
            if a.1 { END } else { 0 }
        }
        fn waiting(&mut self) -> bool {
            let a = self.0.lock().unwrap();
            !a.1 && a.0.is_empty()
        }
        fn moves_while_waiting(&mut self) -> bool {
            true
        }
    }

    #[test]
    fn a_pci_reached_by_data_chaining_while_waiting_is_presented_at_once() {
        // TCAM's read (D168): one byte with CD, then a buffer with
        // CD+SLI+PCI, then a CCW the program fills on the PCI.
        let (mut cpu, mem, _) = setup(&SIO);
        let dev = Arc::new(Mutex::new((Vec::new(), false)));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Arriving(Arc::clone(&dev))),
        );
        mem.write(0x800, &[0x0A, 0x00, 0x30, 0x00, 0x80, 0x00, 0x00, 0x01])
            .unwrap();
        mem.write(0x808, &[0x00, 0x00, 0x30, 0x01, 0xA8, 0x00, 0x00, 0x04])
            .unwrap();
        mem.write(0x810, &[0x88, 0x00, 0x00, 0x02, 0x01, 0x10, 0xD4, 0xC0])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
        // Two bytes: the second takes the buffer's CCW, its PCI pending at
        // once while the read waits.
        dev.lock().unwrap().0 = vec![0xC1, 0xC2];
        cpu.io.signal();
        enable(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0810_0080_0000);
        // The program fills the next CCW; the rest of the line goes into
        // it, and the ending has no PCI.
        mem.write(0x810, &[0x00, 0x00, 0x31, 0x00, 0x20, 0x00, 0x00, 0x08])
            .unwrap();
        *dev.lock().unwrap() = (vec![0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8], true);
        cpu.io.signal();
        enable(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        let csw = u64::from(END) << 24 | 5;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0818_0000_0000 | csw);
        assert_eq!(mem.read_u8(0x3100).unwrap(), 0xC6);
    }

    #[test]
    fn a_read_that_waits_presents_its_pci_at_once() {
        let (mut cpu, mem, dev) = setup(&[SIO, TIO].concat());
        with_pci(&mem);
        // Working: TEST I/O gives cc 2 and does not clear the PCI (p.
        // 13-36, PN 2).
        assert_eq!(run(&mut cpu, &mem, 2), [0, 2]);
        enable(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        // The read's address + 8, status zero, PCI, count zero (p. 13-44;
        // D164).
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0080_0000);
        // Presented once: the subchannel still works, nothing pending.
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
        mem.write(0x2000, &TIO).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [2]);
        // The line: the ending, without the PCI.
        dev.lock().unwrap().line = Some(vec![0xC8, 0xC9]);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        let csw = u64::from(END) << 24 | u64::from(channel::INCORRECT_LENGTH) << 16 | 8;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_0000 | csw);
        assert_eq!(dev.lock().unwrap().chains, 1);
    }

    #[test]
    fn a_pci_not_presented_goes_with_the_ending() {
        let (mut cpu, mem, dev) = setup(&[SIO, TIO, NOP, NOP].concat());
        with_pci(&mem);
        assert_eq!(run(&mut cpu, &mem, 2), [0, 2]);
        // The channel masked by CR2 in the EC mode: the PCI stays pending.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x4000_0000;
        assert!(cpu.io_condition().is_none());
        assert_eq!(run(&mut cpu, &mem, 1), [2]);
        // The ending comes first: one interruption, with the PCI (p.
        // 13-44: one or two, by the model; N74).
        dev.lock().unwrap().line = Some(vec![0xC8, 0xC9]);
        cpu.io.signal();
        assert_eq!(run(&mut cpu, &mem, 1), [2]);
        cpu.cr[2] = 0x8000_0000;
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        let status = channel::PCI | channel::INCORRECT_LENGTH;
        let csw = u64::from(END) << 24 | u64::from(status) << 16 | 8;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_0000 | csw);
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
    }

    #[test]
    fn halt_and_clear_take_a_pci_not_presented() {
        // HALT I/O: the ending has the PCI, and nothing else is pending.
        let (mut cpu, mem, _) = setup(&[SIO, HIO, TIO, TIO].concat());
        with_pci(&mem);
        assert_eq!(run(&mut cpu, &mem, 3), [0, 1, 1]);
        let status = channel::PCI | channel::INCORRECT_LENGTH;
        let csw = u64::from(END) << 24 | u64::from(status) << 16 | 10;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0000_0000 | csw);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
        // CLEAR I/O: cc 1, the CSW with status zero, the PCI and the
        // count; nothing pending after it.
        const CLRIO: [u8; 4] = [0x9D, 0x01, 0x00, 0x0E];
        let (mut cpu, mem, _) = setup(&[SIO, CLRIO, TIO].concat());
        with_pci(&mem);
        cpu.cr[0] |= 0x8000_0000;
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0080_000A);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
    }

    #[test]
    fn a_pci_carried_by_command_chaining() {
        let (mut cpu, mem, dev) = setup(&SIO);
        // A No-op with PCI chained to the read.
        mem.write(0x800, &[0x03, 0x00, 0x30, 0x00, 0x48, 0x00, 0x00, 0x01])
            .unwrap();
        mem.write(0x808, &[0x0A, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x0A])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        enable(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        // The address of the CCW with the PCI flag + 8, as Hercules gives
        // it; p. 13-44 allows that or the read's.
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0080_0000);
        dev.lock().unwrap().line = Some(vec![0xC8]);
        cpu.io.signal();
        enable(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        let csw = u64::from(END) << 24 | u64::from(channel::INCORRECT_LENGTH) << 16 | 9;
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0810_0000_0000 | csw);
    }

    #[test]
    fn an_immediate_command_stores_its_pci() {
        let (mut cpu, mem, _) = setup(&SIO);
        mem.write(0x800, &[0x03, 0x00, 0x30, 0x00, 0x08, 0x00, 0x00, 0x01])
            .unwrap();
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        // cc 1, channel end, device end and the PCI in the status that
        // START I/O stores; no interruption condition (pp. 13-29 item 3,
        // 13-41, 13-44; D164).
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(
            mem.read_u16(68).unwrap(),
            u16::from(END) << 8 | u16::from(channel::PCI)
        );
        enable(&mut cpu);
        assert!(cpu.io_condition().is_none());
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    use crate::{Psw, Step};
    use ferrite_ccw::loopback::Loopback;
    use ferrite_ccw::unit;

    #[test]
    fn device_end_after_channel_end() {
        // SIO X'00E' (write, device end 10000 units later), TIO X'00E'
        // twice, SIO X'00E', LPSW X'F00' (enabled wait); the I/O new PSW
        // returns to the wait.
        let mem = MainStorage::new(64 * 1024);
        mem.write(
            0x1000,
            &[
                0x9C, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x00, 0x0E, 0x9C, 0x00,
                0x00, 0x0E, 0x82, 0x00, 0x0F, 0x00,
            ],
        )
        .unwrap();
        mem.write(0x0F00, &[0x80, 0x02, 0, 0, 0, 0, 0x00, 0x00])
            .unwrap();
        mem.write(120, &[0x00, 0x00, 0, 0, 0, 0, 0x10, 0x10])
            .unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        let mut dev = Loopback::new(4);
        dev.device_end_after = Some(10_000);
        cpu.io
            .attach(0x00E, ChannelType::ByteMultiplexer, Box::new(dev));
        let mut ccs = Vec::new();
        for _ in 0..4 {
            assert_eq!(cpu.step(&mem), Step::Executed);
            ccs.push(cpu.psw.cc);
        }
        // SIO; TIO clears the channel-end condition (CSW with CE); TIO of
        // the working device gives busy; SIO gives busy.
        assert_eq!(ccs, [0, 1, 1, 1]);
        assert_eq!(mem.read_u16(68).unwrap(), u16::from(unit::BUSY) << 8);
        assert_eq!(cpu.step(&mem), Step::Executed); // LPSW: enabled wait
        // Virtual time passes to the device end, due 10000 units after the
        // SIO at time zero.
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(cpu.tod.value, 10_000);
        // Device end alone, with the CCW address and count zero.
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_0400_0000);
    }

    /// TEST I/O X'00E', at X'1F00': the unit status it stores with cc 1,
    /// busy while the device works toward its device end, the device end
    /// once it is due.
    fn tio_status(cpu: &mut Cpu, mem: &MainStorage) -> u8 {
        mem.write(0x1F00, &[0x9D, 0x00, 0x00, 0x0E]).unwrap();
        cpu.state = crate::RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x1F, 0x00]);
        assert_eq!(cpu.step(mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 1);
        (mem.read_u16(68).unwrap() >> 8) as u8
    }

    /// A CPU with a loopback device at X'00E' whose device end comes
    /// 10000 units after the channel end of a write; without the devices'
    /// times if not `timed`. Its record: zeros, but at 8 a CCW that writes
    /// four bytes from location 0 with SLI (the IPL chains to it).
    fn device(timed: bool, length: usize) -> Cpu {
        let cpu = Cpu::new();
        let mut dev = Loopback::new(length);
        dev.device_end_after = Some(10_000);
        if length >= 16 {
            dev.record[8..16].copy_from_slice(&[0x01, 0, 0, 0, 0x20, 0, 0, 0x04]);
        }
        cpu.io
            .attach(0x00E, ChannelType::ByteMultiplexer, Box::new(dev));
        if !timed {
            cpu.io.untimed();
        }
        cpu
    }

    #[test]
    fn untimed_device_end_comes_at_once_and_alone() {
        // The real-time mode (D38): no feed cycle, print or seek time, but
        // device end is still a condition of its own after channel end.
        for timed in [true, false] {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x1000, &[0x9C, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x00, 0x0E])
                .unwrap();
            mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
            mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04])
                .unwrap();
            let mut cpu = device(timed, 4);
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
            // SIO; TIO clears the channel end.
            assert_eq!(cpu.step(&mem), Step::Executed);
            assert_eq!(cpu.step(&mem), Step::Executed);
            assert_eq!(mem.read_u16(68).unwrap() >> 8, u16::from(unit::CHANNEL_END));
            let status = if timed { unit::BUSY } else { unit::DEVICE_END };
            assert_eq!(tio_status(&mut cpu, &mem), status, "timed {timed}");
        }
    }

    #[test]
    fn a_load_and_stop_ends_stopped_with_the_device_end_pending() {
        // Load and stop (D179; pp. 4-3, 4-36): at the process position the
        // CPU enters the operating state when the PSW is loaded, at the
        // instruction-step position the stopped state, and either is the
        // state the other CPUs see. The PSW enables channel 0 and waits;
        // the I/O new PSW is a disabled wait.
        for rate in [RateControl::Process, RateControl::InstructionStep] {
            let mem = MainStorage::new(64 * 1024);
            let mut cpu = device(true, 24);
            cpu.ipl_at(&mem, 0x00E, rate).unwrap();
            let state = match rate {
                RateControl::Process => RunState::Operating,
                RateControl::InstructionStep => RunState::Stopped,
            };
            assert_eq!(cpu.state, state, "{rate:?}");
            assert_eq!(cpu.config.state(cpu.cpu_address), Some(state), "{rate:?}");
        }
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x78, &[0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA])
            .unwrap();
        let mut cpu = Cpu::new();
        let mut dev = Loopback::new(24);
        dev.device_end_after = Some(10_000);
        dev.record[0..8].copy_from_slice(&[0x80, 0x02, 0, 0, 0, 0, 0, 0]);
        dev.record[8..16].copy_from_slice(&[0x01, 0, 0, 0, 0x20, 0, 0, 0x04]);
        cpu.io
            .attach(0x00E, ChannelType::ByteMultiplexer, Box::new(dev));
        cpu.ipl_at(&mem, 0x00E, RateControl::InstructionStep)
            .unwrap();
        assert_eq!(cpu.psw.to_bytes(), [0x80, 0x02, 0x00, 0x0E, 0, 0, 0, 0]);
        // The device end becomes due while the CPU is stopped; the
        // stopped CPU takes no I/O interruption.
        cpu.tod.base += 1_000_000;
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(mem.read_u64(0x38).unwrap(), 0);
        // Started (p. 4-36: the separate device end is an I/O
        // interruption condition), the CPU takes it.
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u8(68).unwrap(), unit::DEVICE_END);
        assert_eq!(
            cpu.psw.to_bytes(),
            [0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA]
        );
    }

    #[test]
    fn untimed_after_an_ipl_device_end_is_due_at_once() {
        for timed in [true, false] {
            let mem = MainStorage::new(64 * 1024);
            let mut cpu = device(timed, 24);
            cpu.ipl(&mem, 0x00E).unwrap();
            let status = if timed { unit::BUSY } else { unit::DEVICE_END };
            assert_eq!(tio_status(&mut cpu, &mem), status, "timed {timed}");
        }
    }

    /// START I/O X'addr' at X'1F00', with the CAW at X'800' and there a
    /// write of four bytes: its condition code.
    fn sio(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> u8 {
        let [hi, lo] = address.to_be_bytes();
        mem.write(0x1F00, &[0x9C, 0x00, hi, lo]).unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04])
            .unwrap();
        cpu.state = crate::RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x1F, 0x00]);
        assert_eq!(cpu.step(mem), Step::Executed);
        cpu.psw.cc
    }

    /// The channel programs started (D249): a load counts one on its
    /// device, and so does a START I/O that starts a program; TEST I/O
    /// does not, nor START I/O with condition code 1 and busy, 2 or 3. A
    /// device attached anew at the address goes on with the count; the
    /// starts of all are the sum.
    #[test]
    fn the_channel_programs_started() {
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = device(true, 24);
        assert_eq!(cpu.io.starts(0, 0x00E), Some(0));
        assert_eq!(cpu.io.starts(0, 0x00F), None);
        assert_eq!(cpu.io.io_starts(), 0);
        cpu.ipl(&mem, 0x00E).unwrap();
        assert_eq!(cpu.io.starts(0, 0x00E), Some(1));
        // The device works towards its device end: TEST I/O and START I/O
        // find it busy.
        assert_eq!(tio_status(&mut cpu, &mem), unit::BUSY);
        assert_eq!(sio(&mut cpu, &mem, 0x00E), 1);
        assert_eq!(mem.read_u16(68).unwrap() >> 8, u16::from(unit::BUSY));
        assert_eq!(sio(&mut cpu, &mem, 0x00F), 3);
        assert_eq!(cpu.io.starts(0, 0x00E), Some(1));
        assert_eq!(cpu.io.io_starts(), 1);

        let mut cpu = device(false, 24);
        cpu.ipl(&mem, 0x00E).unwrap();
        // The device end the load left, taken by TEST I/O; then a program,
        // and START I/O again while its channel end is pending.
        assert_eq!(tio_status(&mut cpu, &mem), unit::DEVICE_END);
        assert_eq!(sio(&mut cpu, &mem, 0x00E), 0);
        assert_eq!(sio(&mut cpu, &mem, 0x00E), 2);
        assert_eq!(cpu.io.starts(0, 0x00E), Some(2));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(4)),
        );
        assert_eq!(cpu.io.starts(0, 0x00E), Some(2));
        assert_eq!(sio(&mut cpu, &mem, 0x00E), 0);
        assert_eq!(cpu.io.starts(0, 0x00E), Some(3));
        cpu.io.attach(
            0x00F,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(4)),
        );
        assert_eq!(sio(&mut cpu, &mem, 0x00F), 0);
        assert_eq!(cpu.io.starts(0, 0x00F), Some(1));
        assert_eq!(cpu.io.io_starts(), 4);
    }
}

#[cfg(test)]
mod owed_tests {
    use super::*;
    use crate::{Psw, Step};
    use ferrite_ccw::{DataTransfer, unit};

    /// What a drive shares with its test.
    #[derive(Default)]
    struct State {
        /// It leaves the commits of its programs for later.
        later: bool,
        /// The outcome of the commit left for later, once the writer of
        /// its control unit has done it.
        outcome: Option<Option<u8>>,
        /// The programs it ran, the commits it made itself, its resets,
        /// and how often it was asked for status of its own.
        programs: usize,
        commits: usize,
        resets: usize,
        asked: usize,
        /// What a command takes, and how long after channel end its
        /// device end comes.
        elapsed: u64,
        device_end_after: Option<u64>,
    }

    /// A drive that takes four bytes.
    struct Drive(Arc<Mutex<State>>);

    impl Device for Drive {
        fn execute(&mut self, _: u8, data: &mut dyn DataTransfer) -> u8 {
            data.fetch(&mut [0; 4]);
            let mut s = self.0.lock().unwrap();
            s.programs += 1;
            match s.device_end_after {
                Some(_) => unit::CHANNEL_END,
                None => unit::CHANNEL_END | unit::DEVICE_END,
            }
        }
        fn deferred(&mut self) -> Option<(u64, u8)> {
            let after = self.0.lock().unwrap().device_end_after;
            after.map(|n| (n, unit::DEVICE_END))
        }
        fn elapsed(&mut self) -> u64 {
            self.0.lock().unwrap().elapsed
        }
        fn commit(&mut self) -> Option<u8> {
            self.0.lock().unwrap().commits += 1;
            None
        }
        fn commit_later(&mut self) -> bool {
            self.0.lock().unwrap().later
        }
        fn committed(&mut self) -> Option<Option<u8>> {
            self.0.lock().unwrap().outcome.take()
        }
        fn status(&mut self) -> Option<u8> {
            self.0.lock().unwrap().asked += 1;
            None
        }
        fn reset(&mut self) {
            self.0.lock().unwrap().resets += 1;
        }
    }

    const SIO: [u8; 4] = [0x9C, 0x00, 0x01, 0x50];
    const TIO: [u8; 4] = [0x9D, 0x00, 0x01, 0x50];
    const CLRIO: [u8; 4] = [0x9D, 0x01, 0x01, 0x50];
    const HIO: [u8; 4] = [0x9E, 0x00, 0x01, 0x50];
    const TCH: [u8; 4] = [0x9F, 0x00, 0x01, 0x00];
    const CLRCH: [u8; 4] = [0x9F, 0x01, 0x01, 0x00];
    const SIO_OTHER: [u8; 4] = [0x9C, 0x00, 0x01, 0x51];
    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// A CPU at X'1000' with the code, disabled, and two drives of one
    /// storage control: X'150' leaves its commits for later, X'151' does
    /// not. The CAW designates a write of four bytes from X'3000', at
    /// X'800'; X'1F00' has no-operations.
    fn setup(code: &[u8]) -> (Cpu, MainStorage, [Arc<Mutex<State>>; 2]) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(0x1F00, &[0x47, 0, 0, 0].repeat(8)).unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        // CLEAR I/O is itself with block-multiplexing control.
        cpu.cr[0] |= CR0_BLOCK_MULTIPLEXING;
        let control = ControlUnit::new(Some(0x015));
        let drives: [Arc<Mutex<State>>; 2] = Default::default();
        drives[0].lock().unwrap().later = true;
        for (address, drive) in [0x150, 0x151].into_iter().zip(&drives) {
            cpu.io.attach_to(
                0,
                address,
                ChannelType::BlockMultiplexer,
                &control,
                Box::new(Drive(Arc::clone(drive))),
            );
        }
        (cpu, mem, drives)
    }

    fn run(cpu: &mut Cpu, mem: &MainStorage, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                assert_eq!(cpu.step(mem), Step::Executed);
                cpu.psw.cc
            })
            .collect()
    }

    /// The CPU goes on at X'1F00', enabled for the I/O interruptions of
    /// channel 1.
    fn enabled(cpu: &mut Cpu) {
        cpu.psw = Psw::from_bytes([0x02, 0x08, 0, 0, 0, 0, 0x1F, 0x00]);
        cpu.cr[2] = 0x4000_0000;
    }

    /// A program with the PCI flag whose ending is owed ran to its end:
    /// nothing is pending while the writer commits, and its ending
    /// carries the PCI, one interruption (p. 13-44; D164 Q3, N74). Only a
    /// program that waits at a command has its PCI at once.
    #[test]
    fn an_owed_ending_carries_its_pci() {
        let (mut cpu, mem, drives) = setup(&SIO);
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x08, 0x00, 0x00, 0x04])
            .unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        enabled(&mut cpu);
        assert!(cpu.io_condition().is_none());
        drives[0].lock().unwrap().outcome = Some(None);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x150));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C80_0000);
        enabled(&mut cpu);
        assert!(cpu.io_condition().is_none());
    }

    /// A drive that left its program's commit to the writer of its
    /// storage control owes the program's ending: the subchannel is
    /// working, the CPU goes on, and the storage control serves its
    /// other drive. The ending occurs when the writer has signalled and
    /// the drive has the outcome, with the outcome's status in it.
    #[test]
    fn the_cpu_goes_on_while_an_ending_is_owed() {
        let code = [SIO, TIO, SIO, HIO, CLRIO, TCH, SIO_OTHER, TCH].concat();
        let (mut cpu, mem, drives) = setup(&code);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        // Started; then the subchannel is working: TIO and SIO give cc
        // 2, HIO signals the device (cc 1, zero status), CLRIO gives cc
        // 2, and the channel has nothing pending.
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        let asked = drives[0].lock().unwrap().asked;
        assert_eq!(run(&mut cpu, &mem, 5), [2, 2, 1, 2, 0]);
        assert_eq!(mem.read_u16(68).unwrap(), 0);
        {
            let s = drives[0].lock().unwrap();
            assert_eq!((s.programs, s.commits), (1, 0));
        }
        // The other drive of the storage control runs its program.
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        assert_eq!(drives[1].lock().unwrap().commits, 1);
        enabled(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x151));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        // A signal that is not for it: still owed. While it owes, the
        // drive is asked for the outcome only, not for status of its
        // own, which the other drive is.
        enabled(&mut cpu);
        cpu.io.signal();
        assert_eq!(run(&mut cpu, &mem, 2).len(), 2);
        assert_eq!(drives[0].lock().unwrap().asked, asked);
        assert!(drives[1].lock().unwrap().asked > 0);
        // The writer has done it and signals: the ending, as the
        // program made it.
        drives[0].lock().unwrap().outcome = Some(None);
        cpu.io.signal();
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x150));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        // The drive takes the next program, whose commit fails: unit
        // check in its ending.
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        assert_eq!(run(&mut cpu, &mem, 2), [0, 2]);
        drives[0].lock().unwrap().outcome = Some(Some(unit::UNIT_CHECK));
        cpu.io.signal();
        enabled(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x150));
        let unit = u64::from(END | unit::UNIT_CHECK);
        assert_eq!(
            mem.read_u64(64).unwrap(),
            0x0000_0808_0000_0000 | unit << 24
        );
        assert_eq!(drives[0].lock().unwrap().commits, 0);
    }

    /// An I/O-system reset ends what is owed: the subchannel is
    /// available, and the outcome of the commit, which is not undone,
    /// brings no ending any more.
    #[test]
    fn a_reset_ends_what_is_owed() {
        for clear_channel in [true, false] {
            let (mut cpu, mem, drives) = setup(&[SIO, CLRCH, TIO, SIO, TIO].concat());
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            if clear_channel {
                assert_eq!(run(&mut cpu, &mem, 1), [0]);
            } else {
                cpu.io.reset();
                cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x08]);
            }
            assert_eq!(drives[0].lock().unwrap().resets, 1);
            assert_eq!(run(&mut cpu, &mem, 1), [0]);
            // The writer's signal finds nothing owed.
            cpu.io.signal();
            enabled(&mut cpu);
            assert_eq!(run(&mut cpu, &mem, 2).len(), 2);
            // The drive takes a program again.
            cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x0C]);
            assert_eq!(run(&mut cpu, &mem, 2), [0, 2]);
        }
    }

    /// The ending that was owed occurs when the drive has committed: in
    /// virtual time after the time its program took, with its device end
    /// later; untimed, both at once (D38).
    #[test]
    fn an_owed_ending_has_its_times_from_the_commit() {
        for timed in [true, false] {
            // SIO, then an enabled wait, to which the I/O new PSW
            // returns.
            let lpsw = [0x82, 0x00, 0x0F, 0x00];
            let (mut cpu, mem, drives) = setup(&[SIO, lpsw].concat());
            mem.write(0x1010, &lpsw).unwrap();
            mem.write(0x0F00, &[0x40, 0x02, 0, 0, 0, 0, 0x00, 0x00])
                .unwrap();
            mem.write(120, &[0x00, 0x00, 0, 0, 0, 0, 0x10, 0x10])
                .unwrap();
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
            if !timed {
                cpu.io.untimed();
            }
            {
                let mut s = drives[0].lock().unwrap();
                s.elapsed = 5_000;
                s.device_end_after = Some(10_000);
            }
            assert_eq!(run(&mut cpu, &mem, 2), [0, 0]);
            let at = cpu.tod.value;
            drives[0].lock().unwrap().outcome = Some(None);
            cpu.io.signal();
            // Channel end.
            assert_eq!(cpu.step(&mem), Step::IoInterruption(0x150), "timed {timed}");
            assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0800_0000);
            assert_eq!(cpu.tod.value - at, if timed { 5_000 } else { 0 });
            assert_eq!(cpu.step(&mem), Step::Executed);
            // Device end alone: 10000 units after the ending, or due
            // already when the CPU waits again.
            let waits = cpu.tod.value;
            assert_eq!(cpu.step(&mem), Step::IoInterruption(0x150), "timed {timed}");
            assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_0400_0000);
            assert_eq!(cpu.tod.value, if timed { at + 15_000 } else { waits });
        }
    }
}

/// D161: where the status a device presents on its own is held, and what
/// the I/O instructions answer for it.
#[cfg(test)]
mod own_status_tests {
    use super::*;
    use crate::{Psw, Step};
    use ferrite_ccw::loopback::Loopback;
    use ferrite_ccw::unit;

    const SIO: [u8; 4] = [0x9C, 0x00, 0x00, 0x0E];
    const TIO: [u8; 4] = [0x9D, 0x00, 0x00, 0x0E];
    const HIO: [u8; 4] = [0x9E, 0x00, 0x00, 0x0E];

    /// A CPU at X'1000' with the code, disabled (EC mode), the CAW
    /// designating a read of 80 bytes to X'3000' at X'800'.
    fn setup(code: &[u8]) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(120, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        (cpu, mem)
    }

    fn run(cpu: &mut Cpu, mem: &MainStorage, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                assert_eq!(cpu.step(mem), Step::Executed);
                cpu.psw.cc
            })
            .collect()
    }

    /// Enabled for I/O on channel 0 (EC mode), at X'1F00'.
    fn enabled(cpu: &mut Cpu) {
        cpu.psw = Psw::from_bytes([0x02, 0x08, 0, 0, 0, 0, 0x1F, 0x00]);
        cpu.cr[2] = 0x8000_0000;
    }

    /// A device with status of its own: attention when the host side says
    /// so; with `holds`, held at the device as its manual describes.
    struct Own {
        device: Loopback,
        attention: Arc<AtomicBool>,
        holds: bool,
    }

    impl Device for Own {
        fn execute(&mut self, command: u8, data: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
            self.device.execute(command, data)
        }
        fn status(&mut self) -> Option<u8> {
            self.attention
                .swap(false, Ordering::SeqCst)
                .then_some(unit::ATTENTION)
        }
        fn holds_status(&mut self) -> bool {
            self.holds
        }
    }

    const HDV: [u8; 4] = [0x9E, 0x01, 0x00, 0x0E];
    const CLRIO_E: [u8; 4] = [0x9D, 0x01, 0x00, 0x0E];

    /// The CPU of [`setup`], disabled, with the code, an [`Own`] device at
    /// X'00E' and block-multiplexing control on (CLRIO is CLRIO); the
    /// device's attention.
    fn own(code: &[u8], holds: bool) -> (Cpu, MainStorage, Arc<AtomicBool>) {
        let (mut cpu, mem) = setup(code);
        let attention = Arc::new(AtomicBool::new(false));
        cpu.io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Own {
                device: Loopback::new(80),
                attention: Arc::clone(&attention),
                holds,
            }),
        );
        cpu.cr[0] |= CR0_BLOCK_MULTIPLEXING;
        (cpu, mem, attention)
    }

    /// One instruction with the device's attention presented first; the
    /// condition code.
    fn with_attention(cpu: &mut Cpu, mem: &MainStorage, attention: &AtomicBool) -> u8 {
        attention.store(true, Ordering::SeqCst);
        cpu.io.signal();
        run(cpu, mem, 1)[0]
    }

    /// D161: the channel accepts the status a device presents on its own
    /// into the subchannel (GA22-7000-10, pp. 13-35, 13-60, 13-61). HALT
    /// I/O and HALT DEVICE find it there: cc 0, nothing stored, the
    /// attention left for its interruption (pp. 13-22, 13-24, 13-25). TEST
    /// I/O and CLEAR I/O store it with the key, CCW address and count zero
    /// and clear it (p. 13-34; p. 13-66, "asynchronous status"); START I/O
    /// with busy (p. 13-31, note "&").
    #[test]
    fn a_devices_own_status_is_in_the_subchannel() {
        let code = [HIO, HDV, TIO, CLRIO_E, SIO].concat();
        let (mut cpu, mem, attention) = own(&code, false);
        mem.write(64, &[0xFF; 8]).unwrap();
        assert_eq!(with_attention(&mut cpu, &mem, &attention), 0);
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(mem.read_u64(64).unwrap(), u64::MAX);
        // The attention is still there for its interruption.
        enabled(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
        // On at the TIO, disabled.
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x08]);
        // TIO and CLRIO: cc 1, the CSW of the attention, cleared.
        for _ in 0..2 {
            mem.write(64, &[0xFF; 8]).unwrap();
            assert_eq!(with_attention(&mut cpu, &mem, &attention), 1);
            assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
        }
        // SIO: cc 1, busy and the attention in the status portion, cleared;
        // the command is not started.
        mem.write(64, &[0xFF; 8]).unwrap();
        assert_eq!(with_attention(&mut cpu, &mem, &attention), 1);
        assert_eq!(
            mem.read_u64(64).unwrap(),
            0xFFFF_FFFF_9000_FFFF,
            "{:016X}",
            mem.read_u64(64).unwrap()
        );
        // Nothing is left to interrupt: the NOP at X'1F00' runs.
        mem.write(0x1F00, &[0x47, 0x00, 0x00, 0x00]).unwrap();
        enabled(&mut cpu);
        assert_eq!(cpu.step(&mem), Step::Executed);
    }

    /// D161: a device that holds its status itself, as the channel-to-
    /// channel adapter (GA22-6983-0, pp. 5, 13, 14): HALT I/O and HALT
    /// DEVICE select it, cc 1 with the status field zero, and the attention
    /// stays (p. 13-25); CLEAR I/O does not select it (p. 13-66); TEST I/O
    /// stores and clears it.
    #[test]
    fn a_device_that_holds_its_status() {
        let code = [HIO, HDV, CLRIO_E, TIO].concat();
        let (mut cpu, mem, attention) = own(&code, true);
        mem.write(64, &[0xFF; 8]).unwrap();
        assert_eq!(with_attention(&mut cpu, &mem, &attention), 1);
        assert_eq!(mem.read_u64(64).unwrap(), 0xFFFF_FFFF_0000_FFFF);
        assert_eq!(run(&mut cpu, &mem, 2), [1, 0]);
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_8000_0000);
    }

    /// D161 Q2, a device that works on its own after its channel end, as
    /// a disk's seek: HALT I/O selects it, cc 1 with the status field zero
    /// (pp. 13-21, 13-24; no busy, p. 13-66), and its device end comes all
    /// the same (p. 13-22). Once the device end is due, it is the device's
    /// own status in the subchannel: HALT I/O gives cc 0 and leaves it for
    /// TEST I/O.
    #[test]
    fn halt_io_on_a_device_that_works_after_channel_end() {
        let mem = MainStorage::new(64 * 1024);
        let code = [SIO, TIO, HIO, HIO, TIO].concat();
        mem.write(0x1000, &code).unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        let mut dev = Loopback::new(4);
        dev.device_end_after = Some(10_000);
        cpu.io
            .attach(0x00E, ChannelType::ByteMultiplexer, Box::new(dev));
        // SIO; TIO clears the channel end; HIO while the device works.
        assert_eq!(run(&mut cpu, &mem, 2), [0, 1]);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u16(68).unwrap(), 0);
        // The device end is due: HIO leaves it, TIO stores it.
        cpu.tod.base = 20_000;
        assert_eq!(run(&mut cpu, &mem, 1), [0]);
        assert_eq!(run(&mut cpu, &mem, 1), [1]);
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0000_0400_0000);
    }
}

#[cfg(test)]
mod disconnect_tests {
    use super::*;
    use crate::Psw;
    use ferrite_ccw::unit;
    use ferrite_devices::ctca;

    /// A CPU at X'1000' with the code, disabled for I/O interruptions, and
    /// the two sides of a channel-to-channel adapter, X at X'0E0' and Y at
    /// X'0E1', in compatibility mode. The CAW designates a Write of one
    /// byte at X'800'.
    fn setup(code: &[u8]) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x01, 0x00, 0x30, 0x00, 0x20, 0x00, 0x00, 0x01])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        let signal = || -> ctca::Signal {
            let io = cpu.io.clone();
            Arc::new(move || io.signal())
        };
        let (x, y) = ctca::pair(signal(), signal());
        cpu.io
            .attach(0x0E0, ChannelType::ByteMultiplexer, Box::new(x));
        cpu.io
            .attach(0x0E1, ChannelType::ByteMultiplexer, Box::new(y));
        (cpu, mem)
    }

    fn run(cpu: &mut Cpu, mem: &MainStorage, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                assert_eq!(cpu.step(mem), crate::Step::Executed);
                cpu.psw.cc
            })
            .collect()
    }

    /// X's Write waits and gives Y attention, which Y's I/O address keeps
    /// as the adapter's while the CPU is disabled (D161). HALT I/O of X is
    /// an interface disconnect: Y's attention is reset (GA22-6983-0 pp.
    /// 13, 14; D165), and TEST I/O finds Y available.
    #[test]
    fn a_halt_resets_the_other_sides_attention() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0xE0, // SIO   X'0E0'      X's Write waits
            0x47, 0x00, 0x00, 0x00, // NOP
            0x9E, 0x00, 0x00, 0xE0, // HIO   X'0E0'      cc 1
            0x9D, 0x00, 0x00, 0xE1, // TIO   X'0E1'      cc 0: no attention
        ]);
        assert_eq!(run(&mut cpu, &mem, 4), [0, 0, 1, 0]);
        // Without the halt, TIO finds the attention: the case is real.
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0xE0, // SIO   X'0E0'
            0x47, 0x00, 0x00, 0x00, // NOP
            0x9D, 0x00, 0x00, 0xE1, // TIO   X'0E1'      cc 1, attention
        ]);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 3), [0, 0, 1]);
        assert_eq!(mem.read_u8(68).unwrap(), unit::ATTENTION);
    }

    /// Y's Write gives X attention, kept at X's I/O address. HALT I/O of X,
    /// which has no command: cc 1 with zero status, X's attention reset,
    /// and in compatibility mode channel end and device end for X's
    /// channel, which TEST I/O takes (pp. 11, 12, 13; D165).
    #[test]
    fn a_halt_with_no_command_resets_its_own_attention() {
        let (mut cpu, mem) = setup(&[
            0x9C, 0x00, 0x00, 0xE1, // SIO   X'0E1'      Y's Write waits
            0x47, 0x00, 0x00, 0x00, // NOP
            0x9E, 0x00, 0x00, 0xE0, // HIO   X'0E0'      cc 1
            0x9D, 0x00, 0x00, 0xE0, // TIO   X'0E0'      cc 1, CE DE
            0x9D, 0x00, 0x00, 0xE0, // TIO   X'0E0'      cc 0
        ]);
        mem.write(68, &[0xFF, 0xFF]).unwrap();
        assert_eq!(run(&mut cpu, &mem, 3), [0, 0, 1]);
        assert_eq!(mem.read_u16(68).unwrap(), 0);
        assert_eq!(run(&mut cpu, &mem, 2), [1, 0]);
        assert_eq!(
            mem.read_u8(68).unwrap(),
            unit::CHANNEL_END | unit::DEVICE_END
        );
    }
}
