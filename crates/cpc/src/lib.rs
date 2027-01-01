//! The CPC: a machine of S/370 CPUs, their storage and devices, and the
//! real-time mode (D38): the TOD clock and the timers follow the host
//! clock, and each CPU runs unthrottled on a thread of its own (D51). A
//! CPU in a wait state, or stopped, sleeps until the next timer event or
//! until something is pending for it: an I/O signal, an order of SIGNAL
//! PROCESSOR, a request of the service element. The service element is the
//! caller's thread: it takes the events of the TN3270 sessions, the
//! operator's commands and the decks for card readers ([`Machine::next`]),
//! and has the CPUs carry out what concerns them on their threads
//! ([`Machine::with_cpu`]), where each CPU's caches stay.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ferrite_arch_s370::display::Snapshot;
use ferrite_arch_s370::{
    Answer, ChannelType, Configuration, Cpu, Diagnose8, FacilitySet, HostClock, Io, NotInstalled,
    Psw, RunState, Step, Stepped,
};
use ferrite_ccw::Failure;
use ferrite_devices::display::{ControlUnit, Display, Remote, RemoteState};
use ferrite_devices::ds3270::{Model, usable_size};
use ferrite_devices::reader::Card;
use ferrite_host::outbox;
use ferrite_host::seldom::Told;
use ferrite_host::server::{Client, Event, Unattributed, Why};
use ferrite_host::waiting::Place;
use ferrite_mem::MainStorage;

mod highest;

pub use highest::INTERVAL as RATE_INTERVAL;

/// TOD-clock units (bit 63) per microsecond: bit 51 is one microsecond.
const TOD_MICROSECOND: u64 = 1 << 12;

/// Seconds from the TOD-clock epoch, 1900-01-01, to the Unix epoch.
const EPOCH_DIFFERENCE: u64 = 2_208_988_800;

/// The instructions run between looks at the clock and the requests.
const SLICE: u64 = 10_000;

/// The longest sleep without an event due.
const IDLE: Duration = Duration::from_millis(250);

/// The time to an event below which a waiting CPU's thread sleeps for all
/// of it (D98): what a host lets a sleep of this length run over is short.
const NEAR: Duration = Duration::from_micros(200);

/// How long a waiting CPU's thread sleeps with its next event due in `due`
/// (D98): half the way, [`IDLE`] at most, while more than [`NEAR`] is
/// left, and the rest then. A host lets a timed sleep run over by a share
/// of its length (macOS by up to 10 ms of a sleep of 250 ms, and by
/// milliseconds of one of 20 ms), and with one sleep to the event a
/// waiting CPU takes its timer interruption that much late. With halves
/// the sleep that passes the event is a short one. The half is taken of
/// the whole time and limited then, so that an event due just after
/// [`IDLE`] is not slept past either.
fn nap(due: Duration) -> Duration {
    if due > NEAR { (due / 2).min(IDLE) } else { due }
}

/// The system timer's tick on which a park's timeout ends, on a host
/// where it does so (D228 Q7 (1)): Windows' waits take their timeout in
/// whole milliseconds, rounded up, and end it on the tick, 15.625 ms
/// unless the process asks for a finer one, which needs FFI. Elsewhere a
/// park's timeout is as fine as a sleep's.
const PARK_TICK: Option<Duration> = if cfg!(windows) {
    Some(Duration::from_micros(15_625))
} else {
    None
};

/// The longest sleep of a waiting CPU's thread near its event, on a host
/// with a [`PARK_TICK`] (D228 Q7 (1)): no request ends a sleep, so a
/// SIGNAL PROCESSOR order or an I/O interruption that comes then waits
/// this long at most.
const PIECE: Duration = Duration::from_millis(1);

/// How a waiting or stopped CPU's thread waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pause {
    /// Parked, until a request wakes it or the time is up.
    Park(Duration),
    /// Asleep on std's high-resolution timer, which no request ends: near
    /// an event, on a host with a [`PARK_TICK`].
    Sleep(Duration),
}

impl Pause {
    /// How long it is, unless a request ends it.
    fn length(self) -> Duration {
        match self {
            Self::Park(d) | Self::Sleep(d) => d,
        }
    }

    /// Waits as `self` says.
    fn take(self) {
        match self {
            Self::Park(d) => thread::park_timeout(d),
            Self::Sleep(d) => thread::sleep(d),
        }
    }
}

/// How a waiting CPU's thread waits for its next event, due in `due`, on
/// a host whose park ends on a timer's `tick` (D228 Q7 (1)), or on one
/// whose park is as fine as a sleep (`None`): there it parks by [`nap`],
/// as D98 has it. With a tick it parks by [`nap`] too, but ends no park
/// closer to the event than the tick and a millisecond, the rounding up
/// of the timeout, so that no park passes the event; within that it
/// sleeps in [`PIECE`]s, the last one the rest, and looks at its requests
/// after each. std's sleep is on a high-resolution timer there (Windows
/// 10 1803 and later; Ferrite needs 1809, D228 Q1).
fn pause(due: Duration, tick: Option<Duration>) -> Pause {
    let Some(tick) = tick else {
        return Pause::Park(nap(due));
    };
    match due.checked_sub(tick + Duration::from_millis(1)) {
        Some(far) if !far.is_zero() => Pause::Park(nap(due).min(far)),
        _ => Pause::Sleep(due.min(PIECE)),
    }
}

/// The time to an event due in `units` TOD-clock units, in whole
/// microseconds.
fn until(units: u64) -> Duration {
    Duration::from_micros(units / TOD_MICROSECOND)
}

/// How a waiting CPU's thread waits: with an event due in `event`
/// TOD-clock units, by [`pause`] on this host; with none, parked for
/// [`IDLE`], until it is woken.
fn wait_pause(event: Option<u64>) -> Pause {
    event.map_or(Pause::Park(IDLE), |units| pause(until(units), PARK_TICK))
}

/// The longest a CPU waits for another CPU that is running and makes no
/// progress, because the host does not run its thread (D96;
/// `ferrite_arch_s370::Configuration::bound_leads`): longer than a host
/// under load keeps a thread from running, by what was seen (5 to 10 ms),
/// and short enough that a CPU's thread which is stuck for good holds the
/// others up only once, and not for long.
const LEAD_LIMIT: Duration = Duration::from_millis(20);

/// The host's time since `epoch` in TOD units, by its monotonic clock:
/// 4.096 units a nanosecond.
fn host_units(epoch: Instant) -> u64 {
    tod_units(epoch.elapsed())
}

/// A duration in TOD units, 512/125 of its nanoseconds, rounded down. A
/// whole second is 4,096,000,000 units exactly, and a second's
/// nanoseconds times 512 fit in 64 bits: no 128-bit division, which was
/// a call of `__udivti3` at each reading of the clock.
fn tod_units(d: Duration) -> u64 {
    d.as_secs()
        .wrapping_mul(4_096_000_000)
        .wrapping_add(u64::from(d.subsec_nanos()) * 512 / 125)
}

/// The TOD-clock value of the host's time of day.
pub fn host_tod() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let micros =
        (since.as_secs() + EPOCH_DIFFERENCE) * 1_000_000 + u64::from(since.subsec_micros());
    micros * TOD_MICROSECOND
}

/// What asks `ferrite run` to end, from outside its commands (D183).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    /// Ctrl-C: the key in the window, SIGINT without it.
    CtrlC,
    /// SIGTERM.
    Terminate,
    /// SIGHUP: the terminal or its connection is gone.
    HangUp,
    /// SIGQUIT (Ctrl-\ on a terminal without the window).
    Quit,
}

impl Interrupt {
    /// Its name, as the operator knows it.
    pub fn name(self) -> &'static str {
        match self {
            Self::CtrlC => "Ctrl-C",
            Self::Terminate => "SIGTERM",
            Self::HangUp => "SIGHUP",
            Self::Quit => "SIGQUIT",
        }
    }
}

/// What reaches the service element.
#[derive(Debug)]
pub enum Input {
    /// An event of a TN3270 session.
    Session(Event),
    /// A command line of the operator from a standard input that is not
    /// a terminal.
    Operator(String),
    /// A command line of a script, given as the operator's (D71, D185).
    Script {
        /// The number of the load script that gave it; none for a script
        /// that `script` started.
        load: Option<u64>,
        /// The line.
        line: String,
    },
    /// A command line a person typed: in the window, or on a standard
    /// input that is a terminal (D183: `quit` asks once while a system is
    /// up).
    Typed(String),
    /// Ctrl-C or a signal that asks the run to end (D183).
    Interrupt(Interrupt),
    /// The operator's console has closed: no more commands come.
    ConsoleClosed,
    /// A deck from a socket was not taken.
    DeckRefused {
        /// The device number.
        device: u16,
        /// The sender and why.
        text: String,
    },
    /// What became of a deck of a card punch that sends its cards over
    /// TCP.
    Punched {
        /// The device number.
        device: u16,
        /// The deck, and what became of it.
        text: String,
        /// Taken, waiting, or not sent.
        fate: Fate,
    },
    /// A deck for the card reader at a device number, as from a socket.
    Deck {
        /// The device number.
        device: u16,
        /// The cards.
        cards: Vec<Card>,
        /// Its place among the decks on the way to the hopper, free again
        /// once it is there.
        place: Place,
    },
    /// What became of a CPU.
    Cpu {
        /// The CPU address.
        cpu: u16,
        /// It runs again, or why it no longer runs.
        report: Report,
    },
    /// A CPU executed the first instruction of a facility that is not
    /// installed.
    NotInstalled {
        /// The CPU address.
        cpu: u16,
        /// The facility, the instruction and its address.
        note: NotInstalled,
    },
    /// Writes to a device's medium began to fail, or work again.
    Medium {
        /// The I/O address.
        device: u16,
        /// The host's error, and what the device's commands get; none when
        /// writes work again.
        failure: Option<Failure>,
    },
    /// Packing the tracks of a device's image began to fail: the tracks
    /// stay in the file unpacked and are tried again.
    Packing {
        /// The I/O address.
        device: u16,
        /// The host's error.
        failure: String,
    },
    /// The file of a device's image could not be synchronized with the
    /// host's disk at its interval, which tries it again, or, a compressed
    /// one without an interval, before its first write: nothing tries that
    /// again, and the image is not closed any more.
    Unsynced {
        /// The I/O address.
        device: u16,
        /// The host's error.
        failure: String,
    },
    /// A CPU's DIAGNOSE X'008' asks for commands: the CPU waits until
    /// [`Machine::answer`].
    Diagnose {
        /// The CPU address.
        cpu: u16,
        /// The commands, and the response buffer's length.
        request: Diagnose8,
    },
    /// A device's warning for the operator: a block of a CTCI Write that
    /// is not valid.
    Notice {
        /// The device number.
        device: u16,
        /// What is wrong.
        text: String,
    },
    /// A TCP port closed a connection to make room for another, or can take
    /// none: the operator is told (D281).
    Port {
        /// Where, and what.
        text: String,
    },
    /// What a disk's Diagnostic Control did to the writes of its storage
    /// director (D194): inhibited them, or enabled them again.
    Writes {
        /// The device number.
        device: u16,
        /// Writes are inhibited; otherwise enabled again.
        inhibited: bool,
        /// What was done, from which path, on which drives.
        text: String,
    },
    /// A tape drive's message display, set by the program's Load Display
    /// (the 3480, D136).
    Display {
        /// The device number.
        device: u16,
        /// The messages.
        text: String,
    },
    /// A program's Rewind Unload took the tape off a drive: it has none
    /// until the operator mounts one.
    Unloaded {
        /// The device number.
        device: u16,
        /// The tape's file.
        file: String,
    },
    /// What happens to a CTCT address's or a CTCE side's connections
    /// (D76, D77): connected or listening, or, a warning, lost or
    /// refused.
    Connection {
        /// The device number.
        device: u16,
        /// What happened.
        text: String,
        /// A warning (lost, refused) rather than information.
        warning: bool,
    },
    /// A host shell command the service element started (`sh`) has
    /// ended.
    Shell {
        /// The service element's number of the command.
        id: u64,
        /// What it wrote to standard output and standard error.
        output: String,
        /// Its exit status (128 and the signal for one that a signal
        /// ended), or none when it could not be started: then `output`
        /// says why.
        status: Option<i32>,
    },
    /// An order of the service element waits in the queue of the CPC's
    /// control interface (D224): the thread that serves the machine takes
    /// it there, in its turn with the other inputs.
    Order,
    /// A client is connected to the device that the load at power-on of
    /// `ferrite run` waits for, or that wait is over.
    Arrived,
    /// An event for the CPC's control interface, in its order with the
    /// other inputs (D224 Q4): the integrated console's output.
    Control(ferrite_control::Event),
}

impl From<Event> for Input {
    fn from(e: Event) -> Self {
        Self::Session(e)
    }
}

/// What became of a deck that a card punch sends over TCP (D270).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The other end has taken it.
    Taken,
    /// Its connection broke, or the other end does not take or confirm it:
    /// the punch keeps it.
    Waiting,
    /// It is not sent: it is in a file, or lost if that failed.
    NotSent,
}

/// What the service element carries out ([`Machine::next`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// A command line of the operator.
    Command(String),
    /// A command line a person typed ([`Input::Typed`]).
    Typed(String),
    /// A command line of a script ([`Input::Script`]).
    Script {
        /// The number of the load script that gave it, if one did.
        load: Option<u64>,
        /// The line.
        line: String,
    },
    /// Ctrl-C or a signal ([`Input::Interrupt`]).
    Interrupt(Interrupt),
    /// A deck for the card reader at a device number.
    Deck {
        /// The device number.
        device: u16,
        /// The cards.
        cards: Vec<Card>,
        /// Its place among the decks on the way to the hopper, free again
        /// once it is there.
        place: Place,
    },
    /// What became of a CPU.
    Cpu {
        /// The CPU address.
        cpu: u16,
        /// It runs again, or why it no longer runs.
        report: Report,
    },
    /// A CPU executed the first instruction of a facility that is not
    /// installed, an operation exception: for the operator (FE0213I).
    NotInstalled {
        /// The CPU address.
        cpu: u16,
        /// The facility, the instruction and its address.
        note: NotInstalled,
    },
    /// A TN3270 client connected that is smaller than the IOCP's model of
    /// its display, or a dynamic one whose size the display could not
    /// take (D167 Q5): the operator is told.
    ClientSize {
        /// The device number.
        device: u16,
        /// The client's screen.
        client: Client,
        /// The IOCP's model of the display.
        display: Model,
    },
    /// A TN3270 client's display has no extended attributes, or the client
    /// went when it was asked: the operator is told why (D256).
    Unattributed {
        /// The device number; none for a client without a display yet.
        device: Option<u16>,
        /// The client, and why.
        client: Unattributed,
    },
    /// The client of a display or a telnet console does not read, and its
    /// session is ended: the operator is told (D267).
    Unread {
        /// The device number.
        device: u16,
        /// The client's address.
        client: Option<String>,
    },
    /// A deck from a socket was not taken: the operator is told.
    DeckRefused {
        /// The device number.
        device: u16,
        /// The sender and why.
        text: String,
    },
    /// What became of a deck of a card punch that sends its cards over
    /// TCP: the operator is told.
    Punched {
        /// The device number.
        device: u16,
        /// The deck, and what became of it.
        text: String,
        /// Taken, waiting, or not sent.
        fate: Fate,
    },
    /// Writes to a device's medium began to fail, or work again.
    Medium {
        /// The I/O address.
        device: u16,
        /// The host's error, and what the device's commands get; none when
        /// writes work again.
        failure: Option<Failure>,
    },
    /// Packing the tracks of a device's image began to fail.
    Packing {
        /// The I/O address.
        device: u16,
        /// The host's error.
        failure: String,
    },
    /// The file of a device's image could not be synchronized with the
    /// host's disk ([`Input::Unsynced`]).
    Unsynced {
        /// The I/O address.
        device: u16,
        /// The host's error.
        failure: String,
    },
    /// A device's warning for the operator.
    Notice {
        /// The device number.
        device: u16,
        /// What is wrong.
        text: String,
    },
    /// A TCP port closed a connection to make room for another, or can take
    /// none: the operator is told (D281).
    Port {
        /// Where, and what.
        text: String,
    },
    /// What a disk's Diagnostic Control did to the writes of its storage
    /// director (D194).
    Writes {
        /// The device number.
        device: u16,
        /// Writes are inhibited; otherwise enabled again.
        inhibited: bool,
        /// What was done, from which path, on which drives.
        text: String,
    },
    /// A tape drive's message display, set by the program's Load Display
    /// (the 3480, D136).
    Display {
        /// The device number.
        device: u16,
        /// The messages.
        text: String,
    },
    /// A program's Rewind Unload took the tape off a drive: it has none
    /// until the operator mounts one.
    Unloaded {
        /// The device number.
        device: u16,
        /// The tape's file.
        file: String,
    },
    /// What happens to a CTCT address's or a CTCE side's connections
    /// (D76, D77): connected or listening, or, a warning, lost or
    /// refused.
    Connection {
        /// The device number.
        device: u16,
        /// What happened.
        text: String,
        /// A warning (lost, refused) rather than information.
        warning: bool,
    },
    /// A CPU's DIAGNOSE X'008' asks for commands: the CPU waits until
    /// [`Machine::answer`].
    Diagnose {
        /// The CPU address.
        cpu: u16,
        /// The commands, and the response buffer's length.
        request: Diagnose8,
    },
    /// A host shell command the service element started has ended.
    Shell {
        /// The service element's number of the command.
        id: u64,
        /// What it wrote to standard output and standard error.
        output: String,
        /// Its exit status, or none when it could not be started.
        status: Option<i32>,
    },
    /// An order of the service element waits ([`Input::Order`]).
    Order,
    /// An event for the CPC's control interface ([`Input::Control`]).
    Control(ferrite_control::Event),
}

/// What became of a CPU, as its thread reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// It runs again.
    Running,
    /// It no longer runs.
    Ended(Ended),
}

/// Why a CPU no longer runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It entered a disabled wait state: the PSW.
    DisabledWait(Psw),
    /// It stopped.
    Stopped,
    /// It stopped at the end of a step of the instruction-step position:
    /// what it did in the step (D263).
    Stepped(Box<Stepped>),
    /// It entered the check-stop state (D118).
    CheckStop,
    /// An instruction or function is not implemented yet.
    Unimplemented(String),
}

/// What the connect screen of a session shows: the display a client
/// connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connecting {
    /// The device number.
    pub device: u16,
    /// Its name (LU name).
    pub name: String,
    /// Its group, if any.
    pub group: Option<String>,
}

/// Makes the outbound record of the connect screen for a session.
pub type ConnectScreen = Box<dyn Fn(&Connecting) -> Vec<u8>>;

/// A display at a TN3270 session.
struct Console {
    state: Arc<Mutex<RemoteState>>,
    outbound: Option<outbox::Client>,
}

/// The displays by device number, shared by the service element (the
/// sessions) and the CPU threads (what the program wrote).
#[derive(Clone, Default)]
struct Consoles(Arc<Mutex<BTreeMap<u16, Console>>>);

impl Consoles {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u16, Console>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends the outbound records of the displays to their sessions.
    fn flush(&self) {
        for c in self.lock().values_mut() {
            let records = c
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_outbound();
            if let Some(tx) = &c.outbound {
                for r in records {
                    if !tx.send(r) {
                        break;
                    }
                }
            }
        }
    }
}

/// What the service element has a CPU do on its thread; a job carried out
/// after its caller stopped waiting gives what says so ([`Late`]).
type Job = Box<dyn FnOnce(&mut Cpu, &MainStorage) -> Option<Late> + Send>;

/// What a job carried out late calls, on the CPU's thread, once the CPU
/// has come to its next interruption point and reported what the job made
/// of its state (D224 step 2): a stop's end comes before the stop's late
/// part is done.
type Late = Box<dyn FnOnce() + Send>;

/// A job of [`Machine::with_cpu_within`]: the caller waits for it.
const WAITING: u8 = 0;
/// It is done within the bound.
const DONE: u8 = 1;
/// The caller no longer waits: it is late.
const ABANDONED: u8 = 2;
/// A job of [`Machine::queue_or_drop`] is being carried out: its caller
/// waits for it.
const TAKEN: u8 = 3;

/// A CPU held on its thread ([`Machine::hold`]) until this is dropped.
pub struct Hold {
    _release: SyncSender<()>,
}

/// A job a CPU has been given ([`Machine::queue`]), and its result to
/// come.
pub struct Queued<R> {
    state: Arc<AtomicU8>,
    result: Receiver<R>,
}

impl<R> Queued<R> {
    /// What the job gives, if the CPU carries it out by `until`; `None`
    /// otherwise, and the job then calls its `late` once it is done.
    pub fn within(self, until: Instant) -> Option<R> {
        match self
            .result
            .recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            Ok(result) => Some(result),
            Err(_) => match self.state.compare_exchange(
                WAITING,
                ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => None,
                // Done just now: its result is on its way.
                Err(_) => self.result.recv().ok(),
            },
        }
    }
}

/// A CPU's thread.
struct CpuThread {
    jobs: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

/// What a CPU thread is made with.
struct Setup {
    address: u16,
    config: Configuration,
    mem: Arc<MainStorage>,
    cpu_id: u64,
    tod: u64,
    epoch: Instant,
    jobs: Receiver<Job>,
    reports: Sender<Input>,
    steps: Arc<AtomicU64>,
    executed: Arc<Vec<AtomicU64>>,
    busy: Arc<Vec<AtomicU64>>,
    looks: Arc<AtomicU64>,
    past_half: Arc<AtomicU64>,
    consoles: Consoles,
    quit: Arc<AtomicBool>,
}

/// A machine: the CPUs, each on its thread, storage, and the displays for
/// TN3270 sessions.
pub struct Machine {
    /// Main storage.
    pub mem: Arc<MainStorage>,
    config: Configuration,
    cpus: Vec<CpuThread>,
    /// The instructions the CPUs executed since the power-on reset, all
    /// together: the steps of `status` (FE0304I) and of the end
    /// (FE0220I), and the window's rate.
    pub progress: Arc<AtomicU64>,
    /// Those of each CPU, by its address (D220's `instructions`).
    executed: Arc<Vec<AtomicU64>>,
    /// The host's nanoseconds each CPU spent executing, by its address
    /// (D249's `busy_ns`; [`Machine::busy_ns`]).
    busy: Arc<Vec<AtomicU64>>,
    /// When the machine was made: the power-on reset, the CPUs' epoch.
    epoch: Instant,
    /// The highest rates since the power-on reset (D277).
    rates: highest::Rates,
    /// The looks of the CPUs in the wait state for what they wait for.
    looks: Arc<AtomicU64>,
    /// The longest sleep one of them chose that goes more than half the
    /// way to its event, in nanoseconds.
    past_half: Arc<AtomicU64>,
    /// The operator's console is open: commands may still come.
    pub console_open: bool,
    /// The connect screen shown to a client until the program writes to
    /// its display; none, the power-on state.
    pub connect_screen: Option<ConnectScreen>,
    /// The sizes of clients that the operator was told.
    sizes: Told<(u16, Client, Model)>,
    consoles: Consoles,
    quit: Arc<AtomicBool>,
    /// For the writers' reports.
    reports: Sender<Input>,
    /// The writers of the storage controls, and what ends them.
    writers: Vec<thread::JoinHandle<()>>,
    writers_end: Arc<AtomicBool>,
}

/// How often a storage control's writer looks for tracks to pack.
const WRITER_TICK: Duration = Duration::from_millis(250);

/// A storage control's writer: it packs the tracks of its drives'
/// images that channel programs left in the files unpacked and that
/// were not written for a second, so that a track written block by
/// block is packed once. The files have the tracks already: this is
/// about their size. A drive whose packing fails is reported once until
/// it works again. The same pass has an image's file synchronized with
/// the host's disk when its interval is over, and a drive whose
/// synchronization fails is reported the same way.
///
/// The writer also serves its drives' commits: a drive whose image is
/// synchronized at each program's end hands it that write, and the CPU
/// that started the program goes on. The writer writes and synchronizes,
/// and then signals the channels (`io`), which ask the drive for the
/// outcome and make the program's ending; the writer itself touches
/// neither a subchannel nor a device. Commits go before packing: a pass
/// stops for one after a track, and goes on after it. `waiting` is set
/// by a drive that hands a commit over, which then wakes this thread;
/// the drives were told so before the thread was started
/// ([`Machine::start_writers`]).
fn run_writer(
    drives: Vec<(u16, Arc<dyn ferrite_ccw::Compact>)>,
    end: Arc<AtomicBool>,
    reports: Sender<Input>,
    io: Io,
    waiting: Arc<AtomicBool>,
) {
    // The drives whose packing fails, and those whose synchronization.
    let mut failing = [const { std::collections::BTreeSet::new() }; 2];
    // When the next pass is due.
    let mut pass = Instant::now();
    while !end.load(Ordering::Acquire) {
        if waiting.swap(false, Ordering::AcqRel) {
            commit(&drives, &io);
        }
        let now = Instant::now();
        if now < pass {
            // A drive that hands a commit over after the look above
            // wakes this thread: the wait then ends at once. One that did
            // so during the commits is asked for here, as they may have
            // taken the wake-up's token; and so is the end.
            if !waiting.load(Ordering::Acquire) && !end.load(Ordering::Acquire) {
                thread::park_timeout(pass - now);
            }
            continue;
        }
        let mut paused = false;
        if let Some(before) = now.checked_sub(ferrite_arch_s370::WRITE_BACK_AGE) {
            for &(device, ref compactor) in &drives {
                let c = compactor.compact(Some(before));
                paused |= c.paused;
                for (kind, failure) in [c.packing, c.unsynced].into_iter().enumerate() {
                    let Some(failure) = failure else {
                        failing[kind].remove(&device);
                        continue;
                    };
                    if failing[kind].insert(device) {
                        let _ = reports.send(match kind {
                            0 => Input::Packing { device, failure },
                            _ => Input::Unsynced { device, failure },
                        });
                    }
                }
                if waiting.swap(false, Ordering::AcqRel) {
                    commit(&drives, &io);
                }
            }
        }
        // A pass that stopped for a commit goes on at once.
        if !paused {
            pass = Instant::now() + WRITER_TICK;
        }
    }
    // The drives commit by themselves again; what they handed over
    // before is done first.
    for (_, compactor) in &drives {
        compactor.leave();
    }
    commit(&drives, &io);
}

/// Does the commits a writer's drives handed over, and signals the
/// channels if there was one: they ask the drives for the outcomes.
fn commit(drives: &[(u16, Arc<dyn ferrite_ccw::Compact>)], io: &Io) {
    let mut any = false;
    for (_, compactor) in drives {
        any |= compactor.commit();
    }
    if any {
        io.signal();
    }
}

/// The alternate size a display of the IOCP's model `display` takes for
/// `client`, rows and columns, and whether the operator is told (D167
/// Q1, Q2, Q5): a model's size or a dynamic client's usable size, told
/// when it has fewer rows or columns than the IOCP's model; the IOCP's
/// model's size, told, for a dynamic client without a usable size.
pub fn client_size(client: Client, display: Model) -> ((u16, u16), bool) {
    let size = match client {
        Client::Model(n) => Model::from_number(n).unwrap_or(Model::M2).alternate(),
        Client::Dynamic(Some(size)) if usable_size(size) => size,
        Client::Dynamic(_) => return (display.alternate(), true),
    };
    let (rows, columns) = display.alternate();
    (size, size.0 < rows || size.1 < columns)
}

impl Machine {
    /// A machine of `cpus` CPUs (CPU addresses 0 to n-1, D51) with the
    /// CPU identification `cpu_id`, the facilities `facilities` (D56) and
    /// the TOD clock at `tod`, and its storage. Each CPU runs on a thread
    /// of its own, stopped as after power-on until it is loaded or
    /// started; what becomes of it is sent to `reports`.
    pub fn new(
        cpus: u16,
        cpu_id: u64,
        facilities: FacilitySet,
        tod: u64,
        mem: MainStorage,
        reports: Sender<Input>,
    ) -> Self {
        // With one CPU, one thread writes storage: the CPU's, on which
        // its channel programs run too (D85); the operator alters
        // storage only while the CPU is stopped.
        let mut mem = mem;
        if cpus == 1 {
            mem.one_writer();
        }
        let mem = Arc::new(mem);
        let config = Configuration::with_facilities(cpus, facilities);
        // The real-time mode is unthrottled (D38): the devices take none
        // of their mechanical times.
        config.io().untimed();
        // The CPUs are on threads of their own, which the host runs as
        // it likes: none goes far on while another is held up (D96).
        config.bound_leads(LEAD_LIMIT);
        let progress = Arc::new(AtomicU64::new(0));
        let executed = Arc::new((0..cpus).map(|_| AtomicU64::new(0)).collect::<Vec<_>>());
        let busy = Arc::new((0..cpus).map(|_| AtomicU64::new(0)).collect::<Vec<_>>());
        let looks = Arc::new(AtomicU64::new(0));
        let past_half = Arc::new(AtomicU64::new(0));
        let consoles = Consoles::default();
        let quit = Arc::new(AtomicBool::new(false));
        let epoch = Instant::now();
        let threads = (0..cpus)
            .map(|address| {
                let (jobs, received) = mpsc::channel();
                let setup = Setup {
                    address,
                    config: config.clone(),
                    mem: Arc::clone(&mem),
                    cpu_id,
                    tod,
                    epoch,
                    jobs: received,
                    reports: reports.clone(),
                    steps: Arc::clone(&progress),
                    executed: Arc::clone(&executed),
                    busy: Arc::clone(&busy),
                    looks: Arc::clone(&looks),
                    past_half: Arc::clone(&past_half),
                    consoles: consoles.clone(),
                    quit: Arc::clone(&quit),
                };
                let thread = thread::Builder::new()
                    .name(format!("cpu{address}"))
                    .spawn(move || run_cpu(setup))
                    .expect("a thread for the CPU");
                config.io().set_thread(address, thread.thread().clone());
                CpuThread {
                    jobs,
                    thread: Some(thread),
                }
            })
            .collect();
        let rates = highest::Rates::start(epoch, Arc::clone(&progress), config.io().clone());
        Self {
            mem,
            config,
            cpus: threads,
            progress,
            executed,
            busy,
            epoch,
            rates,
            looks,
            past_half,
            console_open: true,
            connect_screen: None,
            sizes: Told::default(),
            consoles,
            quit,
            reports,
            writers: Vec::new(),
            writers_end: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Starts a writer for each storage control whose drives have images
    /// to pack, to synchronize or to commit for (`run_writer`), each on
    /// a thread of its own, once the devices are attached; writers
    /// started before are ended first. The number of writers.
    ///
    /// When this returns, every drive whose commits a writer makes hands
    /// them over: a program that ends right after does not depend on how
    /// soon the host lets the writer's thread run.
    pub fn start_writers(&mut self) -> usize {
        self.end_writers();
        self.writers_end = Arc::new(AtomicBool::new(false));
        for (n, drives) in self.config.io().compactors().into_iter().enumerate() {
            let (end, reports) = (Arc::clone(&self.writers_end), self.reports.clone());
            let io = self.config.io().clone();
            let served: Vec<_> = drives.iter().map(|(_, c)| Arc::clone(c)).collect();
            let waiting = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&waiting);
            let thread = thread::Builder::new()
                .name(format!("writer{n}"))
                .spawn(move || run_writer(drives, end, reports, io, flag))
                .expect("a thread for the writer");
            // A commit handed over before the thread runs is found by its
            // first look; the wake-up is kept for a thread not yet asleep.
            let writer = thread.thread().clone();
            let wake: ferrite_ccw::Wake = Arc::new(move || writer.unpark());
            for compactor in served {
                compactor.serve(Arc::clone(&waiting), Arc::clone(&wake));
            }
            self.writers.push(thread);
        }
        self.writers.len()
    }

    /// Ends the writers, each after the track it packs and the commits
    /// handed to it.
    fn end_writers(&mut self) {
        self.writers_end.store(true, Ordering::Release);
        for t in self.writers.drain(..) {
            t.thread().unpark();
            let _ = t.join();
        }
    }

    /// The number of CPUs.
    pub fn cpus(&self) -> u16 {
        self.config.cpus()
    }

    /// The channels and devices.
    pub fn io(&self) -> &Io {
        self.config.io()
    }

    /// The configuration the CPUs share: its X'75' among others.
    pub fn configuration(&self) -> &Configuration {
        &self.config
    }

    /// The instructions the CPUs executed since the power-on reset, all
    /// together ([`Cpu::instructions`]): `status`'s steps.
    pub fn steps(&self) -> u64 {
        self.progress.load(Ordering::Relaxed)
    }

    /// The instructions the CPU at `cpu` executed since the power-on
    /// reset ([`Cpu::instructions`]; D220's `instructions`), as its
    /// thread last made them known: after each slice of its
    /// instructions and each request carried out.
    pub fn instructions(&self, cpu: u16) -> u64 {
        self.executed[usize::from(cpu)].load(Ordering::Relaxed)
    }

    /// The host's nanoseconds the CPU at `cpu` spent executing since the
    /// power-on reset (D249's `busy_ns`), as its thread last made them
    /// known: the wall time of each of its slices in which it executed an
    /// instruction. A slice the CPU spent in the wait state, or not
    /// running, is not counted. Its growth over that of
    /// [`host_ns`](Self::host_ns) is the CPU's utilization.
    ///
    /// Wall time, not the time the host gave the CPU's thread: the CPU
    /// timer and the TOD clock run on the host's clock too, so a guest
    /// that measures its CPU time by its CPU timer sees what this counts;
    /// a thread the host held up shows here as busy, next to the host's
    /// own CPU load. So does the host's time in the instructions that
    /// call it (an I/O instruction with its channel program, X'75' with
    /// the host's sockets) and in a wait for another CPU held up (D96):
    /// the CPU timer runs on through them as well.
    pub fn busy_ns(&self, cpu: u16) -> u64 {
        self.busy[usize::from(cpu)].load(Ordering::Relaxed)
    }

    /// The host's nanoseconds since the power-on reset, by its monotonic
    /// clock (D249's `host_ns`): what [`busy_ns`](Self::busy_ns) is
    /// measured against.
    pub fn host_ns(&self) -> u64 {
        nanos(self.epoch.elapsed())
    }

    /// The highest rates since the power-on reset (D277), each over an
    /// interval of [`RATE_INTERVAL`] that is over: the instructions that
    /// [`steps`](Self::steps) counts, and the devices' starts
    /// ([`Io::io_starts`]). A load and a system reset keep them, as they
    /// keep the counts. None where the host gave no thread to measure them.
    pub fn highest(&self) -> Option<ferrite_control::Highest> {
        self.rates.highest()
    }

    /// The looks of the CPUs in the wait state for what they wait for,
    /// all together: one after each sleep towards their next event, which
    /// the tests of the sleeps count.
    pub fn looks(&self) -> u64 {
        self.looks.load(Ordering::Relaxed)
    }

    /// The longest sleep a CPU in the wait state chose that goes more than
    /// half of the way that was left to its event, of all CPUs since the
    /// power-on reset: what it chose, not how long the host let it sleep.
    /// Only the last sleeps go so far, and they are short. For the tests of
    /// the sleeps, too.
    pub fn longest_sleep_past_half(&self) -> Duration {
        Duration::from_nanos(self.past_half.load(Ordering::Relaxed))
    }

    /// Has the CPU at `cpu` carry out `f` on its thread, between two
    /// slices of its instructions or at once while it sleeps, and returns
    /// what it gives.
    pub fn with_cpu<R: Send + 'static>(
        &self,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
    ) -> R {
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |c, m| {
            let _ = tx.send(f(c, m));
            None
        });
        self.cpus[usize::from(cpu)]
            .jobs
            .send(job)
            .expect("the CPU's thread runs");
        self.io().wake(cpu);
        rx.recv().expect("the CPU's thread runs")
    }

    /// Has every CPU carry out `f` on its thread, once all of them have
    /// paused as for [`Self::paused`], and lets them go on when the last is
    /// done: no CPU executes an instruction between the first `f` and the
    /// last. For what a CPU must not see done to one CPU and not yet to
    /// another, as the resets of a system reset. Like `paused`, not from two
    /// threads at once: each would hold a CPU that the other waits for.
    pub fn with_all_cpus(&self, f: impl Fn(&mut Cpu, &MainStorage) + Send + Sync + 'static) {
        self.with_all_cpus_then(f, 0, |_, _| ());
    }

    /// [`Self::with_all_cpus`]; then the CPU at `cpu` carries out `then`
    /// before it goes on, and the call returns what that gives. Its thread
    /// does nothing between the two, and so reports no state that `f` left
    /// the CPU in: a load goes from the reset to the load state.
    pub fn with_all_cpus_then<R: Send + 'static>(
        &self,
        f: impl Fn(&mut Cpu, &MainStorage) + Send + Sync + 'static,
        cpu: u16,
        then: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
    ) -> R {
        assert!(cpu < self.cpus(), "a CPU address of the configuration");
        let f = Arc::new(f);
        let (give, result) = mpsc::sync_channel(1);
        let mut last = Some((then, give));
        let mut cpus = Vec::new();
        for (address, handle) in self.cpus.iter().enumerate() {
            // The CPU tells of its pause and of its `f`, and waits after
            // each until it may go on; an error is the end of this caller.
            let (tell, told) = mpsc::sync_channel::<()>(1);
            let (release, go) = mpsc::sync_channel::<()>(1);
            let f = Arc::clone(&f);
            let last = last.take_if(|_| address == usize::from(cpu));
            let job: Job = Box::new(move |c, m| {
                let _ = tell.send(());
                if go.recv().is_err() {
                    return None;
                }
                f(c, m);
                let _ = tell.send(());
                if go.recv().is_ok()
                    && let Some((then, give)) = last
                {
                    let _ = give.send(then(c, m));
                }
                None
            });
            handle.jobs.send(job).expect("the CPU's thread runs");
            self.io().wake(address as u16);
            cpus.push((told, release));
        }
        // All paused, then all done.
        for _ in 0..2 {
            for (told, _) in &cpus {
                told.recv().expect("the CPU's thread runs");
            }
            for (_, release) in &cpus {
                let _ = release.send(());
            }
        }
        result.recv().expect("the CPU's thread runs")
    }

    /// The service element's answer to the DIAGNOSE X'008' of the CPU at
    /// `cpu` whose request is numbered `id`: the instruction completes
    /// with it, on the CPU's thread, and the CPU runs again.
    pub fn answer(&self, cpu: u16, id: u64, answer: Answer) {
        self.with_cpu(cpu, move |c, m| c.answer(m, id, &answer));
    }

    /// Pauses every CPU at an instruction boundary, hands their states and
    /// main storage to `f` on this thread, then lets the CPUs go on (D63):
    /// what `f` reads of storage and of the registers belongs together.
    /// A CPU pauses between two slices of its instructions, or at once
    /// while it sleeps.
    pub fn paused<R>(&self, f: impl FnOnce(&[Snapshot], &MainStorage) -> R) -> R {
        let mut states = Vec::new();
        let mut releases = Vec::new();
        for (cpu, handle) in self.cpus.iter().enumerate() {
            let (state, taken) = mpsc::sync_channel(1);
            let (release, go) = mpsc::sync_channel::<()>(1);
            let job: Job = Box::new(move |c, _| {
                let _ = state.send(c.snapshot());
                // Until `f` is done; also if it panics (the sender drops).
                let _ = go.recv();
                None
            });
            handle.jobs.send(job).expect("the CPU's thread runs");
            self.io().wake(cpu as u16);
            states.push(taken);
            releases.push(release);
        }
        let snapshots: Vec<Snapshot> = states
            .iter()
            .map(|r| r.recv().expect("the CPU's thread runs"))
            .collect();
        let result = f(&snapshots, &self.mem);
        for r in releases {
            let _ = r.send(());
        }
        result
    }

    /// [`Self::with_cpu`] within `bound` (D220 A2, D224 Q8): what `f`
    /// gives, or `None` if the CPU has not carried it out by then. The job
    /// stays with the CPU, which carries it out later and then calls
    /// `late` on its thread (D224 note 9).
    pub fn with_cpu_within<R: Send + 'static>(
        &self,
        cpu: u16,
        bound: Duration,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
        late: impl FnOnce() + Send + 'static,
    ) -> Option<R> {
        self.queue(cpu, f, late).within(Instant::now() + bound)
    }

    /// Gives the CPU at `cpu` the job `f`, as [`Self::with_cpu`] does,
    /// without waiting for it: [`Queued::within`] waits, so that the jobs
    /// of several CPUs run at once and share one bound (D224 Q8). A job
    /// carried out after its caller stopped waiting calls `late` on the
    /// CPU's thread after it (D224 note 9), once the CPU has come to its
    /// next interruption point and reported what the job made of its
    /// state.
    pub fn queue<R: Send + 'static>(
        &self,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
        late: impl FnOnce() + Send + 'static,
    ) -> Queued<R> {
        let state = Arc::new(AtomicU8::new(WAITING));
        let (tx, rx) = mpsc::sync_channel(1);
        let job_state = Arc::clone(&state);
        let job: Job = Box::new(move |c, m| {
            let result = f(c, m);
            match job_state.compare_exchange(WAITING, DONE, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    let _ = tx.send(result);
                    None
                }
                Err(_) => Some(Box::new(late)),
            }
        });
        self.cpus[usize::from(cpu)]
            .jobs
            .send(job)
            .expect("the CPU's thread runs");
        self.io().wake(cpu);
        Queued { state, result: rx }
    }

    /// Gives the CPU at `cpu` the job `f`, as [`Self::queue`] does, but
    /// one that the CPU carries out only while its caller still waits: a
    /// CPU that comes to it after [`Queued::within`] gave up drops it.
    /// For a job that changes the CPU (an alter of its registers, D244),
    /// so that an order refused as late has changed nothing.
    pub fn queue_or_drop<R: Send + 'static>(
        &self,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
    ) -> Queued<R> {
        let state = Arc::new(AtomicU8::new(WAITING));
        let (tx, rx) = mpsc::sync_channel(1);
        let job_state = Arc::clone(&state);
        let job: Job = Box::new(move |c, m| {
            // Taken, the caller waits for the result (`Queued::within`).
            if job_state
                .compare_exchange(WAITING, TAKEN, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let _ = tx.send(f(c, m));
            }
            None
        });
        self.cpus[usize::from(cpu)]
            .jobs
            .send(job)
            .expect("the CPU's thread runs");
        self.io().wake(cpu);
        Queued { state, result: rx }
    }

    /// [`Self::paused`] within `bound` (D224 Q8): the CPUs that have not
    /// paused by then, if any; `f` is then not called, and every CPU goes
    /// on, a late one as soon as it comes to its pause (D224 note 7).
    pub fn paused_within<R>(
        &self,
        bound: Duration,
        f: impl FnOnce(&[Snapshot], &MainStorage) -> R,
    ) -> Result<R, Vec<u16>> {
        let mut states = Vec::new();
        let mut releases = Vec::new();
        for (cpu, handle) in self.cpus.iter().enumerate() {
            let (state, taken) = mpsc::sync_channel(1);
            let (release, go) = mpsc::sync_channel::<()>(1);
            let job: Job = Box::new(move |c, _| {
                let _ = state.send(c.snapshot());
                let _ = go.recv();
                None
            });
            handle.jobs.send(job).expect("the CPU's thread runs");
            self.io().wake(cpu as u16);
            states.push(taken);
            releases.push(release);
        }
        let until = Instant::now() + bound;
        let mut snapshots = Vec::new();
        let mut late = Vec::new();
        for (cpu, taken) in states.iter().enumerate() {
            match taken.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(s) => snapshots.push(s),
                Err(_) => late.push(cpu as u16),
            }
        }
        let result = late.is_empty().then(|| f(&snapshots, &self.mem));
        // The release waits in its channel for a CPU that pauses later.
        for r in releases {
            let _ = r.send(());
        }
        result.ok_or(late)
    }

    /// Holds the CPU at `cpu` on its thread until the [`Hold`] is dropped:
    /// it carries out neither instructions nor jobs meanwhile. For tests
    /// of the bound of the CPC's orders (D224 Q9).
    pub fn hold(&self, cpu: u16) -> Hold {
        let (held, is_held) = mpsc::sync_channel(1);
        let (release, go) = mpsc::sync_channel::<()>(1);
        let job: Job = Box::new(move |_, _| {
            let _ = held.send(());
            let _ = go.recv();
            None
        });
        self.cpus[usize::from(cpu)]
            .jobs
            .send(job)
            .expect("the CPU's thread runs");
        self.io().wake(cpu);
        let _ = is_held.recv();
        Hold { _release: release }
    }

    /// Attaches a 3278 of `model` on a 3274 of type `unit` at `address` on
    /// a channel of type `kind`, for a TN3270 session; it is not ready
    /// until a client connects.
    pub fn attach_display(
        &mut self,
        address: u16,
        kind: ChannelType,
        unit: ControlUnit,
        model: Model,
    ) {
        self.attach_display_in(0, address, kind, unit, model);
    }

    /// [`Self::attach_display`] in the channel set `set`. The display is
    /// known to the sessions by `address`, which is its device number (the
    /// device numbers are unique over the channel sets, D55).
    pub fn attach_display_in(
        &mut self,
        set: u16,
        address: u16,
        kind: ChannelType,
        unit: ControlUnit,
        model: Model,
    ) {
        let control = ferrite_ccw::ControlUnit::new(None);
        self.attach_display_to(set, address, kind, &control, unit, model);
    }

    /// [`Self::attach_display_in`], as a device of the run-time control
    /// unit `control`: the displays of one 3274 share it.
    pub fn attach_display_to(
        &mut self,
        set: u16,
        address: u16,
        kind: ChannelType,
        control: &Arc<ferrite_ccw::ControlUnit>,
        unit: ControlUnit,
        model: Model,
    ) {
        let state = Arc::new(Mutex::new(RemoteState::new(unit, model)));
        let display = Display::new(unit, Remote(Arc::clone(&state)));
        self.io()
            .attach_to(set, address, kind, control, Box::new(display));
        self.consoles.lock().insert(
            address,
            Console {
                state,
                outbound: None,
            },
        );
    }

    /// Whether a client has the display at `device` and the program can
    /// write to it: its session is past the negotiation, the query and the
    /// session menu. None for a device that is no display of a session.
    pub fn connected(&self, device: u16) -> Option<bool> {
        let consoles = self.consoles.lock();
        let state = &consoles.get(&device)?.state;
        Some(
            state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .connected(),
        )
    }

    /// Takes an event of a session; a client smaller than the IOCP's
    /// model of its display, or of a size the display cannot take, and one
    /// without extended attributes is a request for the operator (D167,
    /// D256).
    pub fn handle(&mut self, event: Event) -> Option<Request> {
        let mut request = None;
        {
            let mut consoles = self.consoles.lock();
            match event {
                Event::Connected {
                    device,
                    name,
                    group,
                    client,
                    attributes,
                    outbound,
                } => {
                    let screen = self.connect_screen.as_ref().map(|make| {
                        make(&Connecting {
                            device,
                            name,
                            group,
                        })
                    });
                    if let Some(c) = consoles.get_mut(&device) {
                        let mut state = c.state.lock().unwrap();
                        let display = state.model();
                        let (size, told) = client_size(client, display);
                        state.connect_with(screen, size, attributes);
                        drop(state);
                        c.outbound = Some(outbound);
                        if told && self.sizes.takes((device, client, display), Instant::now()) {
                            request = Some(Request::ClientSize {
                                device,
                                client,
                                display,
                            });
                        }
                    }
                }
                Event::Attributes { device, attributes } => {
                    if let Some(c) = consoles.get(&device) {
                        c.state.lock().unwrap().attributes_came(attributes);
                    }
                }
                // A display on a B unit has none whatever its client gives.
                Event::Unattributed {
                    device: Some(device),
                    client:
                        Unattributed {
                            why: Why::Late { named: true, .. },
                            ..
                        },
                } if consoles
                    .get(&device)
                    .is_some_and(|c| c.state.lock().unwrap().unit() == ControlUnit::B) => {}
                Event::Unattributed { device, client } => {
                    request = Some(Request::Unattributed { device, client });
                }
                Event::Unread { device, client } => {
                    request = Some(Request::Unread { device, client });
                }
                Event::Port { text } => request = Some(Request::Port { text }),
                Event::Inbound { device, record, .. } => {
                    if let Some(c) = consoles.get(&device) {
                        c.state.lock().unwrap().inbound(&record);
                    }
                }
                Event::Disconnected { device } => {
                    if let Some(c) = consoles.get_mut(&device) {
                        let last = c.state.lock().unwrap().disconnect();
                        if let Some(client) = c.outbound.take() {
                            for record in last {
                                client.send(record);
                            }
                        }
                    }
                }
            }
        }
        self.consoles.flush();
        // The display may present device end or attention.
        self.io().signal();
        request
    }

    /// Takes the inputs until one is for the caller to carry out: a
    /// command, a deck, or what became of a CPU. `None` once no command
    /// can come and no CPU runs: the console has closed, and every CPU
    /// has reported that it no longer runs (`running`, by CPU address).
    pub fn next(&mut self, inputs: &Receiver<Input>, running: &[bool]) -> Option<Request> {
        loop {
            if !self.console_open && running.iter().all(|r| !r) {
                return None;
            }
            match inputs.recv_timeout(IDLE) {
                Ok(input) => {
                    if let Some(request) = self.take(input) {
                        return Some(request);
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.consoles.flush(),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// [`Self::next`] of the inputs that wait already, without waiting
    /// for more: `None` once none waits (D224 note 2: what happened
    /// before an order's reply is taken before it).
    pub fn ready(&mut self, inputs: &Receiver<Input>) -> Option<Request> {
        while let Ok(input) = inputs.try_recv() {
            if let Some(request) = self.take(input) {
                return Some(request);
            }
        }
        None
    }

    /// An input: what the caller carries out, if anything.
    fn take(&mut self, input: Input) -> Option<Request> {
        Some(match input {
            Input::Session(e) => return self.handle(e),
            Input::Operator(line) => Request::Command(line),
            Input::Typed(line) => Request::Typed(line),
            Input::Script { load, line } => Request::Script { load, line },
            Input::Interrupt(i) => Request::Interrupt(i),
            Input::Deck {
                device,
                cards,
                place,
            } => Request::Deck {
                device,
                cards,
                place,
            },
            Input::DeckRefused { device, text } => Request::DeckRefused { device, text },
            Input::Punched { device, text, fate } => Request::Punched { device, text, fate },
            Input::Cpu { cpu, report } => Request::Cpu { cpu, report },
            Input::NotInstalled { cpu, note } => Request::NotInstalled { cpu, note },
            Input::Medium { device, failure } => Request::Medium { device, failure },
            Input::Packing { device, failure } => Request::Packing { device, failure },
            Input::Unsynced { device, failure } => Request::Unsynced { device, failure },
            Input::Notice { device, text } => Request::Notice { device, text },
            Input::Port { text } => Request::Port { text },
            Input::Writes {
                device,
                inhibited,
                text,
            } => Request::Writes {
                device,
                inhibited,
                text,
            },
            Input::Display { device, text } => Request::Display { device, text },
            Input::Unloaded { device, file } => Request::Unloaded { device, file },
            Input::Connection {
                device,
                text,
                warning,
            } => Request::Connection {
                device,
                text,
                warning,
            },
            Input::Diagnose { cpu, request } => Request::Diagnose { cpu, request },
            Input::Shell { id, output, status } => Request::Shell { id, output, status },
            Input::Order => Request::Order,
            // The loop of `ferrite run` takes it from inputs of its own.
            Input::Arrived => return None,
            Input::Control(event) => Request::Control(event),
            Input::ConsoleClosed => {
                self.console_open = false;
                return None;
            }
        })
    }
}

impl Machine {
    /// Serves the inputs until the CPU at `cpu` no longer runs, and returns
    /// why; commands and decks are left aside. For tests and tools without
    /// an operator; the CPU's reports must come to `inputs`.
    pub fn until_ended(&mut self, inputs: &Receiver<Input>, cpu: u16) -> Ended {
        loop {
            match self.next(inputs, &[true]) {
                Some(Request::Cpu {
                    cpu: c,
                    report: Report::Ended(ended),
                }) if c == cpu => return ended,
                Some(_) => {}
                None => panic!("the inputs ended"),
            }
        }
    }
}

/// The CPU threads end with the machine.
impl Machine {
    /// Ends the CPUs' threads, after the runs of instructions they are in;
    /// then nothing changes the media any more. A drop does it as well.
    pub fn stop(&mut self) {
        self.quit.store(true, Ordering::Release);
        self.rates.stop();
        for (address, c) in self.cpus.iter_mut().enumerate() {
            self.config.io().wake(address as u16);
            if let Some(t) = c.thread.take() {
                let _ = t.join();
            }
        }
        self.end_writers();
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends the changes of the media's states to the service element.
fn media(s: &Setup, changes: Vec<(u16, Option<Failure>)>) {
    for (device, failure) in changes {
        let _ = s.reports.send(Input::Medium { device, failure });
    }
}

/// Whether the PSW is a wait state with I/O and external interruptions
/// disabled.
pub fn disabled_wait(psw: &Psw) -> bool {
    psw.wait
        && if psw.ec {
            psw.system_mask & 0x03 == 0
        } else {
            psw.system_mask == 0
        }
}

/// What a CPU that is not operating reports: stopped, or in the
/// check-stop state (D118).
fn not_operating(cpu: &Cpu) -> Ended {
    if cpu.state == RunState::CheckStop {
        Ended::CheckStop
    } else {
        Ended::Stopped
    }
}

/// `d` in nanoseconds, the largest number for one beyond 584 years.
fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// Makes the instructions the CPU executed since `known` known: to the
/// machine's count of all and to its own (`status`, D220).
fn publish(s: &Setup, cpu: &Cpu, known: &mut u64) {
    let now = cpu.instructions();
    if now != *known {
        s.steps.fetch_add(now - *known, Ordering::Relaxed);
        s.executed[usize::from(s.address)].store(now, Ordering::Relaxed);
        *known = now;
    }
}

/// A CPU's thread: the CPU, made here, runs in slices; between them it
/// carries out the service element's requests and lets the host time pass;
/// in a wait state, or stopped, it sleeps until it is woken, and towards
/// its next event in sleeps of half the way ([`nap`]).
fn run_cpu(s: Setup) {
    let mut cpu = s.config.cpu(s.address);
    cpu.cpu_id = s.cpu_id;
    // The clock had this value at the machine's epoch, which all its CPUs
    // share: a clock per CPU (D124), all in step, which follow the host's.
    cpu.tod.power_on(s.tod);
    let epoch = s.epoch;
    cpu.host_clock = Some(HostClock::new(move || host_units(epoch)));
    cpu.virtual_wait = false;
    // After power-on the CPU is stopped (p. 4-2) until it is loaded or
    // started.
    cpu.state = RunState::Stopped;
    // What the CPU last reported, at first that it is stopped (as after
    // power-on, which goes without a message); a report goes out when it
    // differs.
    let mut last = Report::Ended(Ended::Stopped);
    let report = |last: &mut Report, report: Report| {
        if *last != report {
            *last = report.clone();
            let _ = s.reports.send(Input::Cpu {
                cpu: s.address,
                report,
            });
        }
    };
    // The report of a stop. The end of each step is one, whatever was
    // reported last: the CPU does not say that it runs where a step begins
    // in a disabled wait. After it the CPU is stopped, as after any stop.
    let stopped = |last: &mut Report, cpu: &Cpu| {
        if let Some(step) = cpu.stepped_news() {
            *last = Report::Ended(Ended::Stopped);
            let _ = s.reports.send(Input::Cpu {
                cpu: s.address,
                report: Report::Ended(Ended::Stepped(step)),
            });
        } else {
            report(last, Report::Ended(not_operating(cpu)));
        }
    };
    // An instruction or function not implemented: the CPU does not run
    // until the service element asks it to do something.
    let mut halted = false;
    // The CPU's instructions made known so far.
    let mut known = cpu.instructions();
    // The host's nanoseconds the CPU spent executing ([`Machine::busy_ns`]).
    let mut busy = 0u64;
    loop {
        // Jobs carried out late say so at the end of this round (below).
        let mut late = Vec::new();
        // A job that leaves a stop, a restart or a step pending ends this
        // round's jobs: the CPU performs it at its interruption point
        // below, and the jobs after it find it done, a status after a stop
        // the CPU stopped, one after a start or a restart at instruction
        // step the step taken. They wait for the next round, which comes at
        // once.
        let mut cut = false;
        while let Ok(job) = s.jobs.try_recv() {
            let pending = cpu.stop_or_restart_pending() || cpu.step_pending();
            late.extend(job(&mut cpu, &s.mem));
            halted = false;
            if !pending && (cpu.stop_or_restart_pending() || cpu.step_pending()) {
                cut = true;
                break;
            }
        }
        if s.quit.load(Ordering::Acquire) {
            return;
        }
        cpu.sync_time(&s.mem);
        // A CPU with a channel set sends what its displays have for their
        // sessions.
        let serves = cpu.channel_set().is_some();
        let sleep = if halted || cpu.awaits_answer() {
            // DIAGNOSE X'008' waits for the service element: the jobs
            // above bring its answer, and the CPU's commands.
            Some(Pause::Park(IDLE))
        } else {
            // Stopped: a restart, or an order of SIGNAL PROCESSOR (start,
            // restart), may let it run; in the check-stop state only a
            // reset ends it.
            let left = (cpu.state != RunState::Operating).then(|| cpu.step(&s.mem));
            let step = match left {
                Some(Step::Stopped) => Some(Step::Stopped),
                // A CPU that another one started may ask the service element
                // with its first instruction.
                Some(step @ Step::Service(_)) => {
                    report(&mut last, Report::Running);
                    Some(step)
                }
                Some(_) if !cpu.in_step() => None,
                // It operates, or is in a step that a restart or a start
                // began: the step goes on before the next jobs, which find
                // it ended, as after the start key.
                _ => {
                    if !(cpu.psw.wait && disabled_wait(&cpu.psw)) {
                        report(&mut last, Report::Running);
                    }
                    let began = Instant::now();
                    let (_, step) = cpu.run_on(&s.mem, SLICE);
                    // A slice in which the CPU executed an instruction is
                    // busy, all of it; one it spent waiting is not.
                    if cpu.instructions() != known {
                        busy = busy.saturating_add(nanos(began.elapsed()));
                        s.busy[usize::from(s.address)].store(busy, Ordering::Relaxed);
                    }
                    // Known before what the slice ended with is reported.
                    publish(&s, &cpu, &mut known);
                    // Between two slices the thread carries out the service
                    // element's requests, sends the displays' records,
                    // sleeps or ends: its CPU is not running for the others,
                    // none of which waits for it (D96).
                    cpu.rests();
                    media(&s, s.config.io().write_back_due());
                    if let Some(note) = cpu.not_installed.take() {
                        let _ = s.reports.send(Input::NotInstalled {
                            cpu: s.address,
                            note,
                        });
                    }
                    Some(step)
                }
            };
            match step {
                Some(Step::Wait) if disabled_wait(&cpu.psw) => {
                    report(&mut last, Report::Ended(Ended::DisabledWait(cpu.psw)));
                    Some(Pause::Park(IDLE))
                }
                Some(Step::Wait) => {
                    s.looks.fetch_add(1, Ordering::Relaxed);
                    let event = cpu.next_event(&s.mem);
                    let pause = wait_pause(event);
                    // Written only where it grows: the CPUs share it.
                    if event.is_some_and(|units| pause.length() > until(units) / 2) {
                        let chosen = nanos(pause.length());
                        if chosen > s.past_half.load(Ordering::Relaxed) {
                            s.past_half.fetch_max(chosen, Ordering::Relaxed);
                        }
                    }
                    Some(pause)
                }
                Some(Step::Stopped) => {
                    stopped(&mut last, &cpu);
                    Some(Pause::Park(IDLE))
                }
                Some(Step::Unimplemented(what)) => {
                    report(&mut last, Report::Ended(Ended::Unimplemented(what)));
                    halted = true;
                    Some(Pause::Park(IDLE))
                }
                Some(Step::Service(request)) => {
                    let _ = s.reports.send(Input::Diagnose {
                        cpu: s.address,
                        request,
                    });
                    Some(Pause::Park(IDLE))
                }
                _ => None,
            }
        };
        // Those of the requests carried out (a step, in tests).
        publish(&s, &cpu, &mut known);
        if serves {
            s.consoles.flush();
        }
        // A job carried out late says so once the CPU has come to its next
        // interruption point and reported what the job made of its state:
        // a stop's end comes before the stop's part is done (D224 step 2).
        for l in late {
            l();
        }
        // Not with jobs held back (above): the wake-up they brought may be
        // the one this round used. They come in the next round, also where
        // the CPU could not take the stop, as one whose DIAGNOSE X'008'
        // waits for its answer.
        if let Some(pause) = sleep.filter(|_| !cut) {
            // Waiting or stopped: what the devices keep of their media in
            // storage goes to the media.
            media(&s, s.config.io().write_back());
            // What came since the look at the requests above has woken the
            // CPU, whoever took the wake-up's token since: another look,
            // and no sleep. After a sleep that look comes next, and what
            // woke the CPU until now needs no further one.
            if !s.config.io().woken(s.address) {
                pause.take();
                s.config.io().woken(s.address);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    const fn us(n: u64) -> Duration {
        Duration::from_micros(n)
    }

    /// The host's time in TOD units as the 128-bit formula has it, for any
    /// nanosecond of a second, across seconds and for a century.
    #[test]
    fn tod_units_are_512_125_of_the_nanoseconds() {
        let wide = |d: Duration| (d.as_nanos() * 512 / 125) as u64;
        let mut cases = vec![Duration::ZERO, Duration::from_secs(100 * 366 * 86_400)];
        for secs in [0, 1, 2, 59, 3_600, 86_399, 1 << 32] {
            for nanos in [0, 1, 124, 125, 126, 249, 250, 999_999_874, 999_999_999] {
                cases.push(Duration::new(secs, nanos));
            }
        }
        // A spread of others: a linear congruential sequence.
        let mut x = 1u64;
        for _ in 0..10_000 {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            cases.push(Duration::new(x >> 34, (x % 1_000_000_000) as u32));
        }
        for d in cases {
            assert_eq!(tod_units(d), wide(d), "{d:?}");
        }
        // 4.096 units a nanosecond: 4,096 a microsecond.
        assert_eq!(tod_units(us(1)), TOD_MICROSECOND);
    }

    /// A waiting CPU's thread sleeps half the way to its next event, and
    /// near it for all that is left (D98).
    #[test]
    fn a_sleep_is_half_the_way_to_the_event() {
        assert_eq!(nap(ms(100)), ms(50));
        assert_eq!(nap(ms(1)), us(500));
        assert_eq!(nap(NEAR + us(2)), us(101));
        // Near the event: the rest.
        assert_eq!(nap(NEAR), NEAR);
        assert_eq!(nap(us(150)), us(150));
        assert_eq!(nap(Duration::ZERO), Duration::ZERO);
    }

    /// No sleep is longer than the one without an event, and an event due
    /// just after that time is not slept past: the half is taken of the
    /// whole time (D98).
    #[test]
    fn a_sleep_to_a_far_event_is_the_longest_at_most() {
        assert_eq!(nap(Duration::from_secs(3)), IDLE);
        assert_eq!(nap(IDLE * 2), IDLE);
        assert_eq!(nap(IDLE * 2 - us(2)), IDLE - us(1));
        assert_eq!(nap(IDLE + ms(1)), ms(125) + us(500));
        assert_eq!(nap(IDLE), IDLE / 2);
    }

    /// The event is given in TOD-clock units; without one the thread
    /// parks until it is woken, the longest wait at a time.
    #[test]
    fn a_wait_by_the_clocks_units() {
        let here = |d| pause(d, PARK_TICK);
        assert_eq!(wait_pause(None), Pause::Park(IDLE));
        assert_eq!(wait_pause(Some(100_000 * TOD_MICROSECOND)), here(ms(100)));
        assert_eq!(wait_pause(Some(150 * TOD_MICROSECOND)), here(us(150)));
        assert_eq!(wait_pause(Some(u64::MAX)), Pause::Park(IDLE));
        // Under a microsecond: no wait, and the next pass has the event.
        assert_eq!(wait_pause(Some(TOD_MICROSECOND - 1)), here(Duration::ZERO));
        assert_eq!(wait_pause(Some(0)), here(Duration::ZERO));
        // A park ends on Windows' tick only.
        assert_eq!(PARK_TICK.is_some(), cfg!(windows));
    }

    /// Windows' default tick, which the tests of a host with one take on
    /// every host.
    const TICK: Duration = Duration::from_micros(15_625);

    /// On a host whose park is as fine as a sleep, the thread parks by
    /// [`nap`], as D98 has it, all the way.
    #[test]
    fn a_wait_without_a_tick_is_a_park_by_nap() {
        for due in [
            Duration::ZERO,
            us(150),
            NEAR,
            ms(1),
            ms(17),
            ms(100),
            IDLE,
            ms(3000),
        ] {
            assert_eq!(pause(due, None), Pause::Park(nap(due)), "{due:?}");
        }
    }

    /// On a host whose park ends on a tick, the thread parks by [`nap`]
    /// while it is far, but never closer to the event than the tick and a
    /// millisecond; within that it sleeps a [`PIECE`] at a time, and the
    /// rest last (D228 Q7 (1)).
    #[test]
    fn a_wait_with_a_tick_parks_no_closer_than_the_tick() {
        let tick = Some(TICK);
        // Far: half the way, as without a tick.
        assert_eq!(pause(ms(100), tick), Pause::Park(ms(50)));
        assert_eq!(pause(ms(3000), tick), Pause::Park(IDLE));
        assert_eq!(pause(IDLE + ms(1), tick), Pause::Park(ms(125) + us(500)));
        // Nearer: up to the tick and a millisecond before the event.
        assert_eq!(pause(ms(20), tick), Pause::Park(us(3375)));
        assert_eq!(pause(ms(33), tick), Pause::Park(us(16_375)));
        assert_eq!(pause(TICK + ms(1) + us(1), tick), Pause::Park(us(1)));
        // Within it: pieces, and the rest.
        assert_eq!(pause(TICK + ms(1), tick), Pause::Sleep(PIECE));
        assert_eq!(pause(ms(2), tick), Pause::Sleep(PIECE));
        assert_eq!(pause(PIECE, tick), Pause::Sleep(PIECE));
        assert_eq!(pause(us(700), tick), Pause::Sleep(us(700)));
        assert_eq!(pause(Duration::ZERO, tick), Pause::Sleep(Duration::ZERO));
    }

    /// A host like Windows: a park of `t` ends on the first tick at or
    /// after its timeout, `t` rounded up to the millisecond, the ticks
    /// coming at `phase` and every [`TICK`] after; a sleep runs over by a
    /// tenth of its length and 20 µs. No park passes the event, and the
    /// sleep that does is a piece or shorter, at any phase of the ticks
    /// and at any distance, in a number of looks that stays small. With
    /// one park to the event it would be up to 16.6 ms late.
    #[test]
    fn a_host_with_a_tick_passes_the_event_by_a_piece_at_most() {
        let nanos = |d: Duration| d.as_nanos();
        for phase in [Duration::ZERO, us(1), ms(5), ms(15), TICK - us(1)] {
            for due in [
                us(1),
                us(700),
                ms(2),
                ms(16),
                TICK + ms(1) + us(1),
                ms(20),
                ms(33),
                ms(160),
                IDLE + ms(1),
                ms(3000),
            ] {
                // The time since the start, and the looks.
                let mut now = Duration::ZERO;
                let mut looks = 0;
                let late = loop {
                    let Some(left) = due.checked_sub(now).filter(|l| !l.is_zero()) else {
                        break now - due;
                    };
                    looks += 1;
                    now = match pause(left, Some(TICK)) {
                        Pause::Park(t) => {
                            let ms = nanos(t).div_ceil(1_000_000);
                            let timeout = nanos(now) + ms * 1_000_000;
                            let first = nanos(phase);
                            let ticks = timeout.saturating_sub(first).div_ceil(nanos(TICK));
                            let end = Duration::from_nanos((first + ticks * nanos(TICK)) as u64);
                            assert!(end < due, "{phase:?} {due:?}: a park to {end:?}");
                            end
                        }
                        Pause::Sleep(t) => {
                            assert!(t <= PIECE);
                            now + t + t / 10 + us(20)
                        }
                    };
                };
                assert!(
                    late <= PIECE / 10 + us(20),
                    "{phase:?} {due:?}: {late:?} late"
                );
                assert!(looks <= 48, "{phase:?} {due:?}: {looks} looks");
            }
        }
    }

    /// A host that lets every sleep run over by a tenth of its length and
    /// 20 µs (macOS runs over by more): the event is passed by a short
    /// sleep's overrun, however far it was, and in a number of sleeps
    /// that stays small. With one sleep to the event it would be 25 ms.
    #[test]
    fn a_host_that_sleeps_late_passes_the_event_by_little() {
        for due in [
            us(1),
            us(199),
            us(300),
            ms(1),
            ms(20),
            IDLE - us(1),
            IDLE,
            IDLE + ms(1),
            ms(400),
            ms(1000),
            ms(3000),
        ] {
            let mut left = due;
            let mut sleeps = 0;
            let late = loop {
                let asked = nap(left);
                let took = asked + asked / 10 + us(20);
                sleeps += 1;
                match left.checked_sub(took) {
                    Some(rest) if !rest.is_zero() => left = rest,
                    _ => break took - left,
                }
            };
            assert!(late <= NEAR / 10 + us(20), "{due:?}: {late:?} late");
            assert!(sleeps <= 32, "{due:?}: {sleeps} sleeps");
        }
    }
}
