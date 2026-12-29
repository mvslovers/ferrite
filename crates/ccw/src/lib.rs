//! The CCW engine of Ferrite and the interface between channels and
//! devices.
//!
//! The engine runs a channel program of format-0 CCWs (GA22-7000-10,
//! chapter 13, "Channel Command Word", pp. 13-38 to 13-53) on one device:
//! command and data chaining, transfer in channel, skipping, indirect data
//! addressing, the program-controlled-interruption flag, incorrect length,
//! and the program and protection checks of the channel. Devices know only
//! their commands; the engine handles chaining, storage access and
//! protection.
//!
//! Programs run to their end at once: the engine reports the status of
//! initial selection, or the interruption condition at the end of the
//! program. A device that presents device end after channel end (the
//! mechanical part of an operation) gives it with a delay in virtual time
//! ([`Device::deferred`]); command chaining waits for it, and the delays
//! add up to the time of the ending. The one exception is a command that
//! waits for something outside the channel, such as a read for the
//! operator's input at a keyboard ([`Device::waiting`]): the program
//! stops at it ([`Start::Waiting`]), and goes on when the device has its
//! data ([`resume`]) or ends when it is halted ([`halt`]).
//!
//! At a program's end its device commits what the program did
//! ([`Device::commit`]). A device may leave that to the writer of its
//! control unit where it takes long ([`Device::commit_later`]): the
//! program has run to its end, and its ending is owed
//! ([`Start::Owed`]) until the device has the outcome
//! ([`Device::committed`]).

pub mod control;
pub mod loopback;

pub use control::ControlUnit;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use ferrite_mem::MainStorage;

/// What [`Device::flush`] left: when the oldest change the device holds
/// unwritten was made, and whether writing to its medium fails.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flushed {
    /// When the change made longest ago and not written yet was made.
    pub oldest: Option<Instant>,
    /// Writes to the medium fail. The device's commands end with unit
    /// check, as [`Failure::effect`] says, until a write succeeds.
    pub failure: Option<Failure>,
    /// The device became ready by this flush: it has status of its own to
    /// present, so the channel is to be signalled ([`Device::status`]).
    pub ready: bool,
    /// The device is to be asked again soon, though it has nothing to
    /// write, as what it waits for happens outside a channel program. This
    /// alone has no other device write.
    pub again: bool,
}

/// Why writes to a device's medium fail, and what its programs see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The host's error.
    pub error: String,
    /// What the device's commands get until a write succeeds.
    pub effect: Effect,
}

/// What the commands of a device get whose medium cannot be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Equipment check, as a DASD.
    EquipmentCheck,
    /// Intervention required, as a printer or a punch that is not ready;
    /// device end follows when a write succeeds.
    InterventionRequired,
}

/// What keeps a device's medium while the device is in use: it packs
/// the tracks of a DASD image that were written to its file unpacked,
/// at the end of a channel program ([`Device::commit`]), and
/// synchronizes the file with the host's disk at the image's interval.
/// The writer of the device's control unit calls it, with neither the
/// control unit nor the channel held.
///
/// The writer can also take over the commits of the device's channel
/// programs: it serves the device ([`Self::serve`]), the device hands
/// it a commit that takes long ([`Device::commit_later`]), and the
/// writer does it ([`Self::commit`]) and then signals the channel,
/// which asks the device for the outcome ([`Device::committed`]). The
/// writer touches no state of a channel or a device.
pub trait Compact: Send + Sync {
    /// Packs what was written unpacked before `before`, or all of it,
    /// and synchronizes the medium's file with the host's disk when that
    /// is due. A pass stops early for a commit handed to whoever serves
    /// ([`Compacted::paused`]).
    fn compact(&self, before: Option<Instant>) -> Compacted;
    /// Somebody serves the device's commits from now on: when the device
    /// hands one over it sets `waiting` and calls `wake`, and they call
    /// [`Self::commit`]. Several devices can be served with the same
    /// two. By default nothing is handed over.
    fn serve(&self, waiting: Arc<AtomicBool>, wake: Wake) {
        let _ = (waiting, wake);
    }
    /// Nobody serves the device's commits any more: it commits by
    /// itself again. A commit handed over before is still to be done
    /// ([`Self::commit`]).
    fn leave(&self) {}
    /// Does the commit the device handed over, if it did. Whether there
    /// was one: the channel is then to be signalled, so that it asks the
    /// device for the outcome.
    fn commit(&self) -> bool {
        false
    }
}

/// What wakes whoever serves the commits of devices ([`Compact::serve`]).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a pass of [`Compact::compact`] could not do, with the host's
/// errors. Both are tried again at the next pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compacted {
    /// Packing failed: what is unpacked stays so.
    pub packing: Option<String>,
    /// The medium's file could not be synchronized with the host's disk:
    /// what was written since the last time may not be there.
    pub unsynced: Option<String>,
    /// The pass stopped for a commit handed over ([`Compact::serve`])
    /// before it had packed all that was due: another is due once the
    /// commits are done.
    pub paused: bool,
}

/// Unit-status bits (CSW bits 32-39, p. 13-63).
pub mod unit {
    /// Attention.
    pub const ATTENTION: u8 = 0x80;
    /// Status modifier.
    pub const STATUS_MODIFIER: u8 = 0x40;
    /// Control-unit end.
    pub const CONTROL_UNIT_END: u8 = 0x20;
    /// Busy.
    pub const BUSY: u8 = 0x10;
    /// Channel end.
    pub const CHANNEL_END: u8 = 0x08;
    /// Device end.
    pub const DEVICE_END: u8 = 0x04;
    /// Unit check.
    pub const UNIT_CHECK: u8 = 0x02;
    /// Unit exception.
    pub const UNIT_EXCEPTION: u8 = 0x01;
}

/// Channel-status bits (CSW bits 40-47, p. 13-63).
pub mod channel {
    /// Program-controlled interruption.
    pub const PCI: u8 = 0x80;
    /// Incorrect length.
    pub const INCORRECT_LENGTH: u8 = 0x40;
    /// Program check.
    pub const PROGRAM_CHECK: u8 = 0x20;
    /// Protection check.
    pub const PROTECTION_CHECK: u8 = 0x10;
    /// Channel-data check.
    pub const CHANNEL_DATA_CHECK: u8 = 0x08;
    /// Channel-control check.
    pub const CHANNEL_CONTROL_CHECK: u8 = 0x04;
    /// Interface-control check.
    pub const INTERFACE_CONTROL_CHECK: u8 = 0x02;
    /// Chaining check.
    pub const CHAINING_CHECK: u8 = 0x01;
}

/// A format-0 channel command word (p. 13-38).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ccw {
    /// Command code.
    pub command: u8,
    /// Data address (24 bits, absolute).
    pub address: u32,
    /// Flags: bits 32-39 of the CCW.
    pub flags: u8,
    /// Byte count.
    pub count: u16,
}

impl Ccw {
    /// Chain data.
    pub const CD: u8 = 0x80;
    /// Chain command.
    pub const CC: u8 = 0x40;
    /// Suppress length indication.
    pub const SLI: u8 = 0x20;
    /// Skip.
    pub const SKIP: u8 = 0x10;
    /// Program-controlled interruption.
    pub const PCI: u8 = 0x08;
    /// Indirect data address.
    pub const IDA: u8 = 0x04;
    /// Suspend (bit 38) and bit 39: must be zero without the
    /// suspend-and-resume facility.
    pub const RESERVED: u8 = 0x03;

    /// Decodes a CCW from its doubleword.
    pub const fn decode(dw: u64) -> Self {
        Self {
            command: (dw >> 56) as u8,
            address: (dw >> 32) as u32 & 0x00FF_FFFF,
            flags: (dw >> 24) as u8,
            count: dw as u16,
        }
    }

    /// Whether this is a TRANSFER IN CHANNEL.
    pub const fn is_tic(&self) -> bool {
        self.command & 0x0F == 0x08
    }
}

/// The kinds of commands, decoded by the channel (p. 13-39).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Write: data from storage to the device.
    Write,
    /// Read: data from the device to storage.
    Read,
    /// Read backward: to storage at descending addresses.
    ReadBackward,
    /// Control.
    Control,
    /// Sense.
    Sense,
}

impl Kind {
    /// The kind of a command code; `None` for an invalid code (low-order
    /// four bits zero) and for TRANSFER IN CHANNEL.
    pub const fn of(command: u8) -> Option<Self> {
        match command & 0x03 {
            0x01 => Some(Self::Write),
            0x02 => Some(Self::Read),
            0x03 => Some(Self::Control),
            _ => match command & 0x0F {
                0x04 => Some(Self::Sense),
                0x0C => Some(Self::ReadBackward),
                _ => None,
            },
        }
    }
}

/// Data transfer between a device and storage, supplied by the engine
/// for one command.
pub trait DataTransfer {
    /// For a write or control command: fills `buf` from storage. Returns
    /// the number of bytes provided, fewer when the count of the command
    /// is exhausted or the channel ends the transfer.
    fn fetch(&mut self, buf: &mut [u8]) -> usize;
    /// Like [`Self::fetch`] for a device that takes up to `buf.len()`
    /// bytes: a count exhausted earlier ends the record without incorrect
    /// length, as for a printer line shorter than the buffer.
    fn fetch_up_to(&mut self, buf: &mut [u8]) -> usize {
        self.fetch(buf)
    }
    /// For a read, read-backward or sense command: stores `data` in the
    /// order the device presents it. Returns the number of bytes accepted.
    fn store(&mut self, data: &[u8]) -> usize;
    /// Whether the program chains a command to this one: the
    /// command-chaining flag of the CCW in control, after a data chain
    /// that of its last CCW. A control unit learns it from the channel
    /// when its ending status is accepted; the 3274 refuses a printout
    /// that is not the last command (GA23-0061-2 p. 1-18). False where
    /// the engine does not say.
    fn command_chained(&self) -> bool {
        false
    }
    /// The bytes the command can still transfer: the residual count of
    /// the CCW in control and the counts of the CCWs data-chained to it,
    /// as a device on the other side of a channel-to-channel adapter
    /// learns them from the channel (GA22-6983-0 p. 13). `None` where the
    /// engine does not say.
    fn count(&self) -> Option<usize> {
        None
    }
    /// Whether the data chain, as it stands now, comes back from the CCW
    /// in control to a CCW it has passed: a loop that only the program
    /// can break, as TCAM's idles (a Write data-chained to a TIC back to
    /// itself, until the program points the TIC at the message;
    /// GY30-2029-3 App. D). A channel fetches each CCW of a data chain
    /// only when it gets there, so the program may change the chain while
    /// it runs (GA22-7000-10 pp. 13-40 to 13-42). False where the engine
    /// does not say.
    fn chain_loops(&self) -> bool {
        false
    }
    /// Whether a program-controlled interruption the channel recognized
    /// is still to be presented (D168): a start/stop line's read holds
    /// its next characters after data chaining took a CCW with the PCI
    /// flag, until the program has had the interruption. False where the
    /// engine does not say.
    fn pci_pending(&self) -> bool {
        false
    }
    /// Whether the CCW in control has no count left and chains no data: a
    /// byte offered now is beyond the count. A start/stop line's read
    /// takes such a character as lost data without offering it (D69,
    /// D168). False where the engine does not say.
    fn exhausted(&self) -> bool {
        false
    }
    /// For a write or control command: the bytes [`Self::fetch`] would
    /// give next, left where they are (the count and the data address do
    /// not move). A command that has moved data cannot wait; one that
    /// must know its data before it waits, as a 2703's Dial its digits,
    /// looks at them so and fetches them when it ends. Nothing where the
    /// engine does not say.
    fn peek(&self, buf: &mut [u8]) -> usize {
        let _ = buf;
        0
    }
    /// The device ends the command with unit check "oriented" to the
    /// command's first CCW: the CSW's CCW address is then 8 past the CCW
    /// that began the command (the CAW's, the one command chaining
    /// reached, or a TIC's target; data chaining does not change it), its
    /// count that CCW's count, without incorrect length and with no PCI
    /// but the one the transfer recognized. So a DASD storage director
    /// that reissues the command by command retry and ends it at once
    /// leaves it, "to orient the system error recovery procedures to the
    /// first CCW of the chain in which the error occurred" (GA26-1661 pp.
    /// 6-8, 6-10; GA22-7000-10 pp. 13-53, 13-54, 13-70; D199 Q6 (b)).
    /// Command chaining is suppressed, as after any unit check. The device
    /// says so in the execute that ends the command: a command that moved
    /// data and waited starts its next execute without it. Nothing where
    /// the engine does not say.
    fn orient(&mut self) {}
}

/// The time of day of a trace line, UTC, to the millisecond
/// (`hh:mm:ss.mmm`), so that a trace can be laid beside another
/// side's. Writes a line of a trace to standard error. A write that
/// fails is dropped, as when the terminal has hung up (SIGHUP): the
/// trace never ends a thread of the run (D183).
pub fn trace_line(line: std::fmt::Arguments) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

fn stamp() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
        % 86_400_000;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// A device whose commands, data and status are written to standard
/// error, for following an operating system's I/O.
pub struct Trace {
    /// The I/O address, for the lines written.
    pub address: u16,
    /// The device traced.
    pub device: Box<dyn Device>,
}

/// The data transfer of a traced command: the bytes moved, the first 64
/// of them kept.
struct Traced<'a> {
    inner: &'a mut dyn DataTransfer,
    bytes: Vec<u8>,
    count: usize,
}

impl Traced<'_> {
    fn keep(&mut self, data: &[u8]) {
        self.count += data.len();
        let room = 64usize.saturating_sub(self.bytes.len());
        self.bytes.extend_from_slice(&data[..data.len().min(room)]);
    }
}

impl DataTransfer for Traced<'_> {
    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let n = self.inner.fetch(buf);
        self.keep(&buf[..n]);
        n
    }

    fn fetch_up_to(&mut self, buf: &mut [u8]) -> usize {
        let n = self.inner.fetch_up_to(buf);
        self.keep(&buf[..n]);
        n
    }

    fn store(&mut self, data: &[u8]) -> usize {
        let n = self.inner.store(data);
        self.keep(&data[..n]);
        n
    }

    fn command_chained(&self) -> bool {
        self.inner.command_chained()
    }

    fn count(&self) -> Option<usize> {
        self.inner.count()
    }

    fn chain_loops(&self) -> bool {
        self.inner.chain_loops()
    }

    fn pci_pending(&self) -> bool {
        self.inner.pci_pending()
    }

    fn exhausted(&self) -> bool {
        self.inner.exhausted()
    }

    fn peek(&self, buf: &mut [u8]) -> usize {
        self.inner.peek(buf)
    }

    fn orient(&mut self) {
        self.inner.orient();
    }
}

impl Device for Trace {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let mut t = Traced {
            inner: data,
            bytes: Vec::new(),
            count: 0,
        };
        let status = self.device.execute(command, &mut t);
        let hex: String = t.bytes.iter().map(|b| format!("{b:02X}")).collect();
        trace_line(format_args!(
            "{} trace {:03X}: command {command:02X} status {status:02X}, {} bytes {hex}",
            stamp(),
            self.address,
            t.count
        ));
        status
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        let d = self.device.deferred();
        if let Some((delay, status)) = d {
            trace_line(format_args!(
                "{} trace {:03X}: status {status:02X} after {delay}",
                stamp(),
                self.address
            ));
        }
        d
    }

    fn chain_end(&mut self) {
        self.device.chain_end();
    }

    fn started(&mut self, now: Option<u64>) {
        self.device.started(now);
    }

    fn status_due(&mut self, now: u64) -> Option<u64> {
        self.device.status_due(now)
    }

    fn status(&mut self) -> Option<u8> {
        let s = self.device.status();
        if let Some(status) = s {
            trace_line(format_args!(
                "{} trace {:03X}: own status {status:02X}",
                stamp(),
                self.address
            ));
        }
        s
    }

    fn elapsed(&mut self) -> u64 {
        self.device.elapsed()
    }

    fn waiting(&mut self) -> bool {
        self.device.waiting()
    }

    fn moves_while_waiting(&mut self) -> bool {
        self.device.moves_while_waiting()
    }

    fn timer(&mut self, now: u64) -> Option<u64> {
        self.device.timer(now)
    }

    fn halt(&mut self) -> u8 {
        let status = self.device.halt();
        trace_line(format_args!(
            "{} trace {:03X}: halted, status {status:02X}",
            stamp(),
            self.address
        ));
        status
    }

    fn refuses_halt(&mut self) -> bool {
        let refuses = self.device.refuses_halt();
        if refuses {
            trace_line(format_args!(
                "{} trace {:03X}: halt refused",
                stamp(),
                self.address
            ));
        }
        refuses
    }

    fn holds_status(&mut self) -> bool {
        self.device.holds_status()
    }

    fn halted(&mut self) {
        trace_line(format_args!(
            "{} trace {:03X}: halted with no command",
            stamp(),
            self.address
        ));
        self.device.halted();
    }

    fn still_holds(&mut self, status: u8) -> bool {
        self.device.still_holds(status)
    }

    fn reset(&mut self) {
        trace_line(format_args!(
            "{} trace {:03X}: reset",
            stamp(),
            self.address
        ));
        self.device.reset();
    }

    fn flush(&mut self, before: Option<Instant>) -> Flushed {
        self.device.flush(before)
    }

    fn close(&mut self) -> Option<String> {
        self.device.close()
    }

    fn drain(&mut self, until: Instant) -> usize {
        self.device.drain(until)
    }

    fn commit(&mut self) -> Option<u8> {
        let status = self.device.commit();
        if let Some(status) = status {
            trace_line(format_args!(
                "{} trace {:03X}: commit status {status:02X}",
                stamp(),
                self.address
            ));
        }
        status
    }

    fn commit_later(&mut self) -> bool {
        let later = self.device.commit_later();
        if later {
            trace_line(format_args!(
                "{} trace {:03X}: commit handed over",
                stamp(),
                self.address
            ));
        }
        later
    }

    fn committed(&mut self) -> Option<Option<u8>> {
        let done = self.device.committed();
        if let Some(status) = done {
            trace_line(format_args!(
                "{} trace {:03X}: committed, status {:02X}",
                stamp(),
                self.address,
                status.unwrap_or(0)
            ));
        }
        done
    }

    fn compactor(&mut self) -> Option<Arc<dyn Compact>> {
        self.device.compactor()
    }

    fn busy_elsewhere(&mut self) -> u8 {
        let busy = self.device.busy_elsewhere();
        if busy != 0 {
            trace_line(format_args!(
                "{} trace {:03X}: busy, {}, status {busy:02X}",
                stamp(),
                self.address,
                if busy & unit::STATUS_MODIFIER != 0 {
                    "its control unit busy"
                } else {
                    "held by another interface"
                }
            ));
        }
        busy
    }

    fn paths(&mut self) -> Option<&mut dyn Paths> {
        self.device.paths()
    }
    fn operational(&mut self) -> bool {
        self.device.operational()
    }
}

/// A device: it executes one command at a time. A device may be used
/// from another thread than the one it was made on (the CPUs'
/// threads), so it is `Send`.
pub trait Device: Send {
    /// Executes a command, transferring data through `data`, and returns
    /// the unit status: normally channel end and device end together. A
    /// command rejected at initial selection returns status without
    /// channel end (busy, unit check); a command without data transfer is
    /// immediate.
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8;
    /// After `execute` returned channel end without device end: the status
    /// presented later (device end, with unit check or unit exception) and
    /// the delay in TOD-clock units (bit 63) after channel end.
    fn deferred(&mut self) -> Option<(u64, u8)> {
        None
    }
    /// The channel program has ended: state that lasts for one chain of
    /// commands, such as a DASD file mask or orientation, ends with it.
    fn chain_end(&mut self) {}
    /// A channel program begins: the channel calls this before the
    /// program's first command (D232 Q10). `now` is the time base of the
    /// CPU the channel set is connected to, as [`Self::timer`] gets it
    /// (D124), in TOD-clock units (bit 63), where the device has its
    /// mechanical position in time, as a disk its rotation; `None` where
    /// it has none for this program. A device keeps no time from one
    /// program to the next: within a program it adds the times it gives
    /// ([`Self::elapsed`], [`Self::deferred`]) to `now`. By default a
    /// device has no position in time.
    fn started(&mut self, now: Option<u64>) {
        let _ = now;
    }
    /// The channel is about to ask for status of the device's own
    /// ([`Self::status`]), at `now`, the time base of [`Self::timer`]: the
    /// time from which the device has status to present that it does not
    /// present yet, as the attention of a console whose operator waits
    /// for the end of the output. [`Self::status`] gives none until then,
    /// and the channel asks again when the time has come. By default a
    /// device presents its status when it has it.
    fn status_due(&mut self, now: u64) -> Option<u64> {
        let _ = now;
        None
    }
    /// Status the device presents on its own, outside a channel program:
    /// attention, or device end when it becomes ready. The channel asks
    /// when it has been signalled (see the channel frontends) and the
    /// device has no other status pending.
    fn status(&mut self) -> Option<u8> {
        None
    }
    /// The time the command just executed took up to its ending status,
    /// such as the motion of a tape over a block, in TOD-clock units (bit
    /// 63). The channel program ends that much later.
    fn elapsed(&mut self) -> u64 {
        0
    }
    /// After [`Self::execute`] returned no status and transferred no data:
    /// whether the command was accepted and waits for something outside the
    /// channel, such as a read for the operator's input at a keyboard. The
    /// channel program then waits at the command ([`Start::Waiting`]): the
    /// subchannel is working until the device, when it is signalled, no
    /// longer waits; then the command is executed again with the same CCW
    /// ([`resume`]).
    fn waiting(&mut self) -> bool {
        false
    }
    /// After [`Self::execute`] returned no status having moved data:
    /// whether the command may still wait, as a start/stop line's read
    /// that moves its characters into storage as they arrive (D168). The
    /// channel then keeps the command's place in its data chain across the
    /// wait, and [`resume`] goes on from there; the next CCW of a data
    /// chain is fetched when the transfer reaches it. False by default: a
    /// command that has moved data does not wait.
    fn moves_while_waiting(&mut self) -> bool {
        false
    }
    /// While the command waits ([`Self::waiting`]): the time (TOD-clock
    /// units, bit 63) at which it ends by itself if nothing comes, as a
    /// transmission line's timer between characters; `now` is the time
    /// base of the CPU the channel set is connected to, which no SET
    /// CLOCK moves (D124), in virtual time or by the host clock. The
    /// channel asks when the command begins to wait and each time before
    /// it asks whether the device still waits; once that time has come,
    /// it asks again. By default a command waits
    /// without a limit.
    fn timer(&mut self, now: u64) -> Option<u64> {
        let _ = now;
        None
    }
    /// HALT I/O or HALT DEVICE ended the command that waits: the unit status
    /// the device ends it with ([`halt`]).
    fn halt(&mut self) -> u8 {
        unit::CHANNEL_END | unit::DEVICE_END
    }
    /// HALT I/O or HALT DEVICE while the command waits: whether the device
    /// refuses the halt signal. The instruction then sets condition code 2
    /// and the command goes on waiting; the device remembers the refusal
    /// for the ending of the command (Hercules' CTCT, H49). By default the
    /// device takes the signal ([`Self::halt`]).
    fn refuses_halt(&mut self) -> bool {
        false
    }
    /// Whether the device holds the status it presents on its own
    /// (attention, a device end after channel end) at the device, as its
    /// manual describes, rather than the channel accepting it into the
    /// subchannel as Ferrite's channels do (D161; GA22-7000-10, pp. 13-35,
    /// 13-60, 13-61). HALT I/O and HALT DEVICE then select the device:
    /// condition code 1 with the status field zero, the condition left at
    /// the device; for status in the subchannel they set condition code 0
    /// and do nothing (pp. 13-22, 13-24, 13-25). The channel-to-channel
    /// adapter holds its attention so (GA22-6983-0, pp. 5, 13, 14). By
    /// default the channel accepts the status.
    fn holds_status(&mut self) -> bool {
        false
    }
    /// HALT I/O or HALT DEVICE selected the device while none of its
    /// commands works: the halt signal has no effect on a device that is
    /// not working (GA22-7000-10, p. 13-22). The channel-to-channel
    /// adapter takes it as an interface disconnect (GA22-6983-0, p. 11;
    /// D165).
    fn halted(&mut self) {}
    /// Whether a device that holds its status itself ([`Self::holds_status`])
    /// still holds `status`, status of its own it presented, which its I/O
    /// address keeps as the device's (D161). The channel-to-channel
    /// adapter's attention is reset by an interface disconnect from
    /// either side (GA22-6983-0, pp. 13, 14; D165). By default it does.
    fn still_holds(&mut self, _status: u8) -> bool {
        true
    }
    /// The I/O-system reset of the device.
    fn reset(&mut self) {}
    /// The run ends: a device that sends what the program wrote over a
    /// connection by a thread of its own waits until `until` for it to
    /// have gone out: the bytes not sent then. By default there are
    /// none.
    fn drain(&mut self, _until: Instant) -> usize {
        0
    }
    /// Writes what the device keeps of its medium in storage to the
    /// medium: what was changed before `before`, or all of it. A device
    /// without such storage has nothing to write.
    fn flush(&mut self, before: Option<Instant>) -> Flushed {
        let _ = before;
        Flushed::default()
    }
    /// The run ends, after the last flush: the device closes its medium as
    /// the end of its use does, so that the file is whole without this
    /// process (a compressed DASD image: its free space and header
    /// written, its option "opened" off). The host's error if that fails.
    /// A device used again after it opens its medium for writes again. By
    /// default there is nothing to close.
    fn close(&mut self) -> Option<String> {
        None
    }
    /// The channel program on the device ended: what the device has to do
    /// for it before the program's ending is made, as a DASD writing the
    /// tracks the program changed to its image, so that the ending says
    /// what the medium has. A unit status to add to the ending if that
    /// failed (unit check, with the device's sense set); none otherwise,
    /// and none by default.
    fn commit(&mut self) -> Option<u8> {
        None
    }
    /// In place of [`Self::commit`], for a program that ended with an
    /// interruption condition to come: the device may leave the commit
    /// to whoever serves its compactor ([`Compact::serve`]), where it
    /// takes long, as a DASD whose image is synchronized with the host's
    /// disk at each program's end. Whether it did: the program's ending
    /// is then owed ([`Start::Owed`]) until [`Self::committed`] has the
    /// outcome, and the device takes no new program before. If not,
    /// nothing was done and the channel calls [`Self::commit`]. By
    /// default it does not.
    fn commit_later(&mut self) -> bool {
        false
    }
    /// The outcome of the commit left to whoever serves the compactor
    /// ([`Self::commit_later`]): none while it is not done; then what
    /// [`Self::commit`] would have returned, a unit status to add to the
    /// ending if it failed. The channel asks when it was signalled.
    /// Without a commit left to anybody, it is done.
    fn committed(&mut self) -> Option<Option<u8>> {
        Some(None)
    }
    /// What packs the device's medium while the device is in use, for the
    /// writer of its control unit; none by default. Once it is taken, the
    /// device leaves that work to it at a [`Self::flush`] before a time;
    /// a flush of everything still does all.
    fn compactor(&mut self) -> Option<Arc<dyn Compact>> {
        None
    }
    /// For TEST I/O, HALT I/O and HALT DEVICE from the device's own
    /// channel: the unit status of a device that is busy to it, zero when
    /// it is not. Busy alone when another interface holds the device
    /// (D135: another CPC's program runs on it, or it is reserved to
    /// another CPC), a device end then owed to this channel for when it
    /// becomes free; busy and status modifier when its control unit is
    /// busy to it (D217: a storage director's contingent connection), a
    /// control-unit end then owed ([`Self::status`]; GA22-7000-10 p.
    /// 13-65). START I/O learns the same from [`Self::execute`]'s status.
    /// By default the device has one interface and its control unit is
    /// never busy.
    fn busy_elsewhere(&mut self) -> u8 {
        0
    }
    /// The device as one reached through more than one interface (D135),
    /// for the server of another CPC; none for a device of one interface.
    fn paths(&mut self) -> Option<&mut dyn Paths> {
        None
    }
    /// Whether the device is operational: a device of another CPC whose
    /// server cannot be reached is not (D135), and an I/O instruction
    /// addressed to it sets condition code 3. By default it is.
    fn operational(&mut self) -> bool {
        true
    }
}

/// An interface through which a device is reached (D135): the channel
/// path of the CPC the device belongs to ([`LOCAL`]), one of its further
/// channel paths ([`PATHS`], D211), or another CPC that it is served to.
pub type Interface = u16;

/// The interface of the CPC the device belongs to, its own channel path.
pub const LOCAL: Interface = 0;

/// The first interface of the further channel paths of the CPC a device
/// belongs to (D211): a device on several channels answers at an address
/// on each, the lowest channel's being [`LOCAL`] and the others `PATHS`,
/// `PATHS + 1`, and so on. Another CPC's interfaces are below it.
pub const PATHS: Interface = 0x8000;

/// What is due to an interface when a device it was presented busy by
/// becomes free (D135), or a control unit it was presented busy and status
/// modifier by (D217): called with the interface, with the control unit
/// of a device held; whoever serves the interface takes the device end or
/// control-unit end with [`Paths::owed_from`] later.
pub type Due = Arc<dyn Fn(Interface) + Send + Sync>;

/// A device reached through more than one interface (D135; GA26-1592-5 p.
/// 74, GA26-1617-3 p. 67, GA26-1661-9 pp. 2-8, 2-9, GA32-0099-06 2.3.2.3,
/// 2.3.3.2): the calls of [`Device`] on behalf of an interface. While one
/// interface's program runs on the device, or the device is reserved to
/// it, the device is busy to every other, and each interface that was
/// presented busy is owed a device end for when it is free. The calls of
/// [`Device`] itself are those of [`LOCAL`].
pub trait Paths {
    /// [`Device::execute`] for `interface`: busy alone, without executing
    /// the command, while another interface holds the device.
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8;
    /// [`Device::chain_end`] for `interface`: its program has ended.
    fn chain_end_from(&mut self, interface: Interface);
    /// [`Device::commit`] for `interface`, at its program's end, before
    /// [`Self::chain_end_from`]: a program that only ran beside another
    /// interface's hold of the device (D212) has nothing to commit.
    fn commit_from(&mut self, interface: Interface) -> Option<u8>;
    /// [`Device::commit_later`] for `interface`.
    fn commit_later_from(&mut self, interface: Interface) -> bool;
    /// [`Device::busy_elsewhere`] for `interface`: its unit status, zero
    /// when the device is not busy to it.
    fn busy_from(&mut self, interface: Interface) -> u8;
    /// A system reset of `interface` (its CPC's reset, or its connection
    /// lost): its reservation and its program end, and nothing of the
    /// other interfaces' (GA26-1592-5 p. 74; GA32-0099-06 2.7.1). Whether
    /// `interface` held a reservation that ended so.
    fn reset_from(&mut self, interface: Interface) -> bool;
    /// Takes the status owed to `interface` that is due: device end
    /// (D135), control-unit end (D217), or both; zero if none is.
    fn owed_from(&mut self, interface: Interface) -> u8;
    /// Who learns that a device end is due to an interface.
    fn on_due(&mut self, due: Due);
}

/// A device whose later device end comes together with channel end, as
/// the oracle presents it (H24). For comparisons with the oracle only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndsTogether<D>(pub D);

impl<D: Device> Device for EndsTogether<D> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let status = self.0.execute(command, data);
        if status & unit::CHANNEL_END != 0
            && status & unit::DEVICE_END == 0
            && let Some((_, later)) = self.0.deferred()
        {
            return status | later;
        }
        status
    }

    fn chain_end(&mut self) {
        self.0.chain_end();
    }

    fn started(&mut self, now: Option<u64>) {
        self.0.started(now);
    }

    fn status_due(&mut self, now: u64) -> Option<u64> {
        self.0.status_due(now)
    }

    fn status(&mut self) -> Option<u8> {
        self.0.status()
    }

    fn elapsed(&mut self) -> u64 {
        self.0.elapsed()
    }

    fn waiting(&mut self) -> bool {
        self.0.waiting()
    }

    fn moves_while_waiting(&mut self) -> bool {
        self.0.moves_while_waiting()
    }

    fn timer(&mut self, now: u64) -> Option<u64> {
        self.0.timer(now)
    }

    fn halt(&mut self) -> u8 {
        self.0.halt()
    }

    fn refuses_halt(&mut self) -> bool {
        self.0.refuses_halt()
    }

    fn holds_status(&mut self) -> bool {
        self.0.holds_status()
    }

    fn halted(&mut self) {
        self.0.halted();
    }

    fn still_holds(&mut self, status: u8) -> bool {
        self.0.still_holds(status)
    }

    fn reset(&mut self) {
        self.0.reset();
    }

    fn flush(&mut self, before: Option<Instant>) -> Flushed {
        self.0.flush(before)
    }

    fn close(&mut self) -> Option<String> {
        self.0.close()
    }

    fn drain(&mut self, until: Instant) -> usize {
        self.0.drain(until)
    }

    fn commit(&mut self) -> Option<u8> {
        self.0.commit()
    }

    fn commit_later(&mut self) -> bool {
        self.0.commit_later()
    }

    fn committed(&mut self) -> Option<Option<u8>> {
        self.0.committed()
    }

    fn compactor(&mut self) -> Option<Arc<dyn Compact>> {
        self.0.compactor()
    }

    fn busy_elsewhere(&mut self) -> u8 {
        self.0.busy_elsewhere()
    }

    fn paths(&mut self) -> Option<&mut dyn Paths> {
        self.0.paths()
    }
    fn operational(&mut self) -> bool {
        self.0.operational()
    }
}

/// The outcome of starting a channel program, for START I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Not started: an error in the CAW or the first CCW (program or
    /// protection check), or status of the device at initial selection.
    /// Only the status portion of the CSW is stored.
    Rejected {
        /// Unit status.
        unit: u8,
        /// Channel status.
        channel: u8,
    },
    /// An immediate command without chaining ended at initial selection;
    /// only the status portion is stored, and there is no interruption.
    Immediate {
        /// Unit status.
        unit: u8,
        /// Channel status: the program-controlled interruption of the
        /// CCW, which the stored status carries (GA22-7000-10, pp. 13-29,
        /// 13-41, 13-44; D164).
        channel: u8,
        /// The status the device presents later, and its delay.
        deferred: Option<(u64, u8)>,
    },
    /// The program ran to its end: the interruption condition.
    Completed(Completion),
    /// The program waits at a command for its device ([`Device::waiting`]);
    /// the command was accepted, and the subchannel is working.
    Waiting(Waiting),
    /// The program ran to its end, and its device left the commit of
    /// what it did to the writer of its control unit
    /// ([`Device::commit_later`]): this is the interruption condition
    /// once the device has the outcome ([`Device::committed`]), with the
    /// unit status that gives added. Until then the subchannel is
    /// working.
    Owed(Completion),
}

/// A channel program that waits at a command for its device, to go on by
/// [`resume`] or to end by [`halt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting(Program);

/// Where a channel program is: the command to execute next and what the
/// commands before it left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Program {
    /// The key of the CAW.
    key: u8,
    /// The address of the CCW of the command, and the CCW.
    at: u32,
    ccw: Ccw,
    /// Consecutive commands without data transfer before it.
    idle_commands: u32,
    /// The command is the first: its status is that of initial selection.
    initial: bool,
    /// The delays of device end in command chaining so far.
    delay: u64,
    /// The channel status so far: the program-controlled interruption.
    status: u8,
    /// The address of the CCW with the last PCI flag recognized.
    pci_at: u32,
    /// The program waited at its command and goes on with it: the
    /// command's PCI flag was recognized when it began to wait.
    resumed: bool,
    /// The format of the IDAWs.
    idaws: Idaws,
    /// A command that moved data before it began to wait: its place in
    /// the data chain, where it goes on (D168).
    place: Option<Place>,
}

/// Where a command that moved data stands in its data chain while it
/// waits (D168): the CCW in control and the transfer's position in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    ccw_address: u32,
    ccw: Ccw,
    address: u32,
    residual: u16,
    idaw: u32,
    indirect: Option<u32>,
    idaw_pending: bool,
}

impl Place {
    /// The place of `t`.
    fn of(t: &Transfer<'_>) -> Self {
        Self {
            ccw_address: t.ccw_address,
            ccw: t.ccw,
            address: t.address,
            residual: t.residual,
            idaw: t.idaw,
            indirect: t.indirect,
            idaw_pending: t.idaw_pending,
        }
    }

    /// The transfer goes on from here.
    fn restore(self, t: &mut Transfer<'_>) {
        t.ccw_address = self.ccw_address;
        t.ccw = self.ccw;
        t.address = self.address;
        t.residual = self.residual;
        t.idaw = self.idaw;
        t.indirect = self.indirect;
        t.idaw_pending = self.idaw_pending;
    }
}

impl Program {
    /// The CCW in control of a waiting program, its address and its
    /// residual count: the command's, or where a command that moved data
    /// stands (D168).
    fn position(&self) -> (u32, Ccw, u16) {
        match self.place {
            Some(p) => (p.ccw_address, p.ccw, p.residual),
            None => (self.at, self.ccw, self.ccw.count),
        }
    }

    const fn first(key: u8, at: u32, ccw: Ccw, idaws: Idaws) -> Self {
        Self {
            key,
            at,
            ccw,
            idle_commands: 0,
            initial: true,
            delay: 0,
            status: 0,
            pci_at: 0,
            resumed: false,
            idaws,
            place: None,
        }
    }
}

impl Waiting {
    /// The interruption condition of the program-controlled interruption
    /// of a program that waits, if it has one (GA22-7000-10, p. 13-44;
    /// D164): the CCW address 8 more than the address of the CCW with the
    /// last PCI flag (one of the two addresses the page allows, the one
    /// Hercules gives), unit status zero, channel status PCI. The count is
    /// unpredictable; Ferrite's choice is zero.
    pub fn pci(&self) -> Option<Completion> {
        let p = &self.0;
        (p.status & channel::PCI != 0).then(|| Completion {
            key: p.key,
            ccw_address: (p.pci_at + 8) & 0x00FF_FFFF,
            channel: channel::PCI,
            ..Completion::default()
        })
    }

    /// The program-controlled interruption was presented while the
    /// program waits: its ending does not carry it (p. 13-44, the
    /// conditions are not stacked).
    pub fn pci_presented(&mut self) {
        self.0.status &= !channel::PCI;
    }
}

/// The CSW fields of an ended program (p. 13-63).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// The key of the CAW.
    pub key: u8,
    /// The address of the last CCW used, plus 8.
    pub ccw_address: u32,
    /// Unit status.
    pub unit: u8,
    /// Channel status.
    pub channel: u8,
    /// The residual count of the last CCW.
    pub count: u16,
    /// The time from the start of the program to this ending, in TOD-clock
    /// units: the delays of device end in command chaining.
    pub delay: u64,
    /// The status the device presents later, and its delay after this
    /// ending.
    pub deferred: Option<(u64, u8)>,
}

impl Completion {
    /// The CSW doubleword.
    pub const fn csw(&self) -> u64 {
        (self.key as u64) << 60
            | (self.ccw_address as u64) << 32
            | (self.unit as u64) << 24
            | (self.channel as u64) << 16
            | self.count as u64
    }
}

/// Consecutive commands without data transfer after which the channel
/// recognizes a program check (p. 13-40).
const CHAIN_LIMIT: u32 = 256;

/// The kind of a reference the channel makes to storage, as an address
/// compare of type io sees it (GA22-7000-10 p. 12-2; D218 Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Data stored, by a read, read backward or sense command.
    Store,
    /// Data fetched, by a write or control command.
    Fetch,
    /// A CCW fetched, a TIC included.
    Ccw,
    /// An IDAW fetched.
    Idaw,
}

/// What looks at the channel's references to storage while it runs a
/// program (D218, the io compares; p. 12-2: "when storage is addressed by
/// a channel to transfer data or to fetch a channel-command or
/// indirect-data-address word"). The references are those the program
/// makes: a CCW and an IDAW when the channel fetches them, the data of a
/// command when the channel stores or fetches its run for the device. Not
/// the engine's look ahead in the data chain ([`DataTransfer::count`]), a
/// device's look at the data ahead ([`DataTransfer::peek`]), nor what the
/// skip flag suppresses; a reference that fails its check is not made.
pub trait Watch {
    /// The channel referenced the `len` bytes at the absolute addresses
    /// `at` to `at + len - 1`.
    fn referenced(&self, at: u32, len: u32, access: Access);
}

/// Storage access of the channel: absolute addresses, key-controlled
/// protection with the CAW key.
#[derive(Clone, Copy)]
struct ChannelStorage<'a> {
    mem: &'a MainStorage,
    key: u8,
    /// The format of the IDAWs.
    idaws: Idaws,
    /// What looks at the references of the program, if anything.
    watch: Option<&'a dyn Watch>,
}

/// The format of the IDAWs of the channels: the 24-bit-IDAW facility or
/// the 31-bit-IDAW facility (GA22-7000-10, pp. 13-45, 13-46, 13-71, D-5;
/// D137). With 24-bit IDAWs, bits 0-7 of an IDAW must be zeros; with
/// 31-bit IDAWs, bit 0, and bits 1-31 are the data address. A data address
/// beyond the storage is an invalid data address in either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Idaws {
    /// The 24-bit-IDAW facility.
    #[default]
    Bits24,
    /// The 31-bit-IDAW facility.
    Bits31,
}

impl Idaws {
    /// The bits of an IDAW that must be zeros.
    const fn reserved(self) -> u32 {
        match self {
            Self::Bits24 => 0xFF00_0000,
            Self::Bits31 => 0x8000_0000,
        }
    }
}

/// Why the channel could not access storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Not available: program check.
    Addressing,
    /// Key-controlled protection: protection check.
    Protection,
}

impl Fault {
    const fn status(self) -> u8 {
        match self {
            Self::Addressing => channel::PROGRAM_CHECK,
            Self::Protection => channel::PROTECTION_CHECK,
        }
    }
}

impl ChannelStorage<'_> {
    /// The checks of an access to the byte at the absolute address `abs`:
    /// 24 bits for a CCW, an IDAW and a CCW's data, 31 bits for a 31-bit
    /// IDAW's data (D137); the addresses are formed as they wrap.
    fn check(&self, abs: u32, store: bool) -> Result<u64, Fault> {
        let abs = u64::from(abs);
        let key = self.mem.key(abs).map_err(|_| Fault::Addressing)?;
        if self.key != 0 && key.access() != self.key && (store || key.fetch_protected()) {
            return Err(Fault::Protection);
        }
        Ok(abs)
    }

    fn fetch_u8(&self, abs: u32) -> Result<u8, Fault> {
        let a = self.check(abs, false)?;
        let _ = self.mem.mark(a, false);
        Ok(self.mem.read_u8(a).unwrap_or(0))
    }

    fn fetch_word(&self, abs: u32) -> Result<u32, Fault> {
        (0..4).try_fold(0, |w, i| Ok(w << 8 | u32::from(self.fetch_u8(abs + i)?)))
    }

    fn fetch_ccw(&self, abs: u32) -> Result<Ccw, Fault> {
        let hi = self.fetch_word(abs)?;
        let lo = self.fetch_word(abs + 4)?;
        Ok(Ccw::decode(u64::from(hi) << 32 | u64::from(lo)))
    }

    /// The watch, if there is one, looks at a reference the program made:
    /// the `len` bytes from `at` up.
    #[inline]
    fn referenced(&self, at: u32, len: usize, access: Access) {
        if let Some(watch) = self.watch {
            watch.referenced(at, len as u32, access);
        }
    }

    /// Fetches the CCW at `abs` for the program, a reference of the
    /// program's ([`Watch`]).
    fn program_ccw(&self, abs: u32) -> Result<Ccw, Fault> {
        let ccw = self.fetch_ccw(abs)?;
        self.referenced(abs, 8, Access::Ccw);
        Ok(ccw)
    }

    /// A byte stored as the transfer stored each before it moved by runs:
    /// the reference for the tests of [`Transfer::run`].
    #[cfg(test)]
    fn store_u8(&self, abs: u32, v: u8) -> Result<(), Fault> {
        let a = self.check(abs, true)?;
        let _ = self.mem.write_u8(a, v);
        let _ = self.mem.mark(a, true);
        Ok(())
    }

    /// Stores the bytes of a run that [`Self::check`] allowed for the byte
    /// at `at`: the first at `at`, the others at ascending addresses, or
    /// for a read backward at descending ones. The run is within
    /// one 2K block, the unit of storage keys and of the reference and
    /// change bits; storage is a multiple of 4K, so that it is available
    /// whole or not at all.
    fn store_run(&self, at: u32, data: &[u8], backward: bool) {
        let low = if backward {
            at + 1 - data.len() as u32
        } else {
            at
        };
        self.referenced(low, data.len(), Access::Store);
        let at = u64::from(at);
        if backward {
            let low = at + 1 - data.len() as u64;
            let mut turned = [0u8; RUN];
            let turned = &mut turned[..data.len()];
            turned.copy_from_slice(data);
            turned.reverse();
            let _ = self.mem.write(low, turned);
            let _ = self.mem.mark(low, true);
        } else {
            let _ = self.mem.write(at, data);
            let _ = self.mem.mark(at, true);
        }
    }

    /// Fetches the bytes of a run that [`Self::check`] allowed for the byte
    /// at `at`, in the order of the transfer, as [`Self::store_run`] stores
    /// them.
    fn fetch_run(&self, at: u32, buf: &mut [u8], backward: bool) {
        let low = if backward {
            at + 1 - buf.len() as u32
        } else {
            at
        };
        self.referenced(low, buf.len(), Access::Fetch);
        let low = u64::from(low);
        let _ = self.mem.mark(low, false);
        if self.mem.read(low, buf).is_err() {
            buf.fill(0);
        }
        if backward {
            buf.reverse();
        }
    }
}

/// The most bytes of a run of the transfer: a 2K block, the unit of
/// storage keys (and of the reference and change bits) and of the data
/// area of an IDAW (GA22-7000-10, p. 13-45).
const RUN: usize = 0x800;

const _: () = assert!(RUN as u64 == ferrite_mem::KEY_BLOCK);

/// The transfer of one command: the CCW in control, with data chaining.
#[derive(Clone)]
struct Transfer<'a> {
    storage: ChannelStorage<'a>,
    /// The address of the CCW in control.
    ccw_address: u32,
    ccw: Ccw,
    /// The next data address and the residual count of the CCW.
    address: u32,
    residual: u16,
    /// The next IDAW, with indirect data addressing.
    idaw: u32,
    /// The next data address with indirect data addressing.
    indirect: Option<u32>,
    /// The next byte is in the block of the next IDAW.
    idaw_pending: bool,
    backward: bool,
    /// The channel status recognized during the transfer.
    status: u8,
    /// The address of the CCW with the last PCI flag recognized.
    pci_at: u32,
    /// The device offered more data than the count allowed.
    overrun: bool,
    /// Bytes transferred.
    transferred: usize,
    /// The device ends the command oriented to its first CCW
    /// ([`DataTransfer::orient`]).
    oriented: bool,
}

impl Transfer<'_> {
    /// Makes the CCW at `at` the CCW in control; `first` for the CCW of
    /// a command. With indirect data addressing, the first IDAW is
    /// fetched.
    fn take(&mut self, at: u32, ccw: Ccw) -> Result<(), u8> {
        self.ccw_address = at;
        self.ccw = ccw;
        self.residual = ccw.count;
        self.address = ccw.address;
        self.indirect = None;
        self.idaw_pending = false;
        if ccw.flags & Ccw::PCI != 0 {
            self.status |= channel::PCI;
            self.pci_at = at;
        }
        if ccw.flags & Ccw::IDA != 0 {
            // The CCW designates a word-aligned list of IDAWs.
            if ccw.address & 3 != 0 {
                return Err(channel::PROGRAM_CHECK);
            }
            self.idaw = ccw.address;
            self.next_idaw(true)?;
        }
        Ok(())
    }

    /// Fetches the next IDAW: its reserved bits must be zero, bits 0-7
    /// of a 24-bit IDAW, bit 0 of a 31-bit IDAW ([`Idaws`]); after the
    /// first, it must designate the start of a 2K block (or its end for
    /// read backward) (pp. 13-45, 13-46, 13-71).
    fn next_idaw(&mut self, first: bool) -> Result<(), u8> {
        let w = self.storage.fetch_word(self.idaw).map_err(Fault::status)?;
        self.storage.referenced(self.idaw, 4, Access::Idaw);
        // The list is in the first 16 MiB (p. 13-45); its address wraps
        // from 16,777,212 to 0, which p. 13-45 leaves to the model beside
        // a program check (N48).
        self.idaw = (self.idaw + 4) & 0x00FF_FFFF;
        let boundary = if self.backward { 0x7FF } else { 0 };
        if w & self.storage.idaws.reserved() != 0 || !first && w & 0x7FF != boundary {
            return Err(channel::PROGRAM_CHECK);
        }
        self.indirect = Some(w);
        Ok(())
    }

    /// Data chaining: the next CCW takes control when the count is
    /// exhausted and the CCW chains data. A TIC is followed.
    fn chain_data(&mut self) -> bool {
        if self.ccw.flags & Ccw::CD == 0 {
            return false;
        }
        let mut at = (self.ccw_address + 8) & 0x00FF_FFFF;
        let mut tic = false;
        loop {
            // An error designates the failing CCW in the CSW.
            let fail = |t: &mut Self, s: u8| {
                t.status |= s;
                t.ccw_address = at;
                t.residual = 0;
                false
            };
            let ccw = match self.storage.program_ccw(at) {
                Ok(c) => c,
                Err(f) => return fail(self, f.status()),
            };
            if ccw.is_tic() {
                if tic || ccw.address & 7 != 0 {
                    return fail(self, channel::PROGRAM_CHECK);
                }
                tic = true;
                at = ccw.address;
                continue;
            }
            if ccw.count == 0 || ccw.flags & Ccw::RESERVED != 0 {
                return fail(self, channel::PROGRAM_CHECK);
            }
            if let Err(s) = self.take(at, ccw) {
                return fail(self, s);
            }
            return true;
        }
    }

    /// The absolute address of the next byte, after the next IDAW where
    /// the byte before ended the 2K block of one.
    fn position(&mut self) -> Result<u32, u8> {
        if self.indirect.is_some() {
            if self.idaw_pending {
                self.idaw_pending = false;
                self.next_idaw(false)?;
            }
            return Ok(self.indirect.unwrap_or(0));
        }
        Ok(self.address)
    }

    /// Moves the position past a run of `n` bytes from `at`, as `n` steps of
    /// one byte do: with indirect data addressing, the next IDAW is due
    /// when the last byte of the run ends the 2K block.
    fn advance(&mut self, at: u32, n: usize) {
        let n = n as u32;
        let next = if self.backward {
            at.wrapping_sub(n)
        } else {
            at.wrapping_add(n)
        };
        if self.indirect.is_some() {
            let last = if self.backward {
                at.wrapping_sub(n - 1)
            } else {
                at.wrapping_add(n - 1)
            };
            self.idaw_pending = if self.backward {
                last & 0x7FF == 0
            } else {
                next & 0x7FF == 0
            };
            self.indirect = Some(next);
        } else {
            self.address = next & 0x00FF_FFFF;
        }
    }

    /// The next run of the transfer, at most `max` bytes (not zero): the
    /// absolute address of its first byte and its length. A run is within
    /// the residual count of the CCW in control and within one 2K block,
    /// so that the access is checked once for it, with the result the
    /// check of each of its bytes would have: the key and the availability
    /// are those of the block. `None` when the transfer has ended, as for
    /// its next byte: a channel status, or the count exhausted without
    /// data chaining (an overrun, as the device offers more). For a store,
    /// the bytes of a CCW with the skip flag are counted and not checked.
    fn run(&mut self, max: usize, store: bool) -> Option<(u32, usize)> {
        if self.status & !channel::PCI != 0 {
            return None;
        }
        if self.residual == 0 && !self.chain_data() {
            if self.status & !channel::PCI == 0 {
                self.overrun = true;
            }
            return None;
        }
        let at = match self.position() {
            Ok(a) => a,
            Err(s) => {
                self.status |= s;
                return None;
            }
        };
        let within = (at & 0x7FF) as usize;
        let room = if self.backward {
            within + 1
        } else {
            RUN - within
        };
        let n = max.min(room).min(usize::from(self.residual));
        let skip = store && self.ccw.flags & Ccw::SKIP != 0;
        if !skip && let Err(f) = self.storage.check(at, store) {
            self.status |= f.status();
            return None;
        }
        self.advance(at, n);
        self.residual -= n as u16;
        self.transferred += n;
        Some((at, n))
    }

    /// The absolute address of the next byte, advancing: the reference for
    /// the tests of [`Self::run`].
    #[cfg(test)]
    fn next_address(&mut self) -> Result<u32, u8> {
        let step = |a: u32, back: bool| {
            if back {
                a.wrapping_sub(1)
            } else {
                a.wrapping_add(1)
            }
        };
        if self.indirect.is_some() {
            // Past the end of the 2K block of an IDAW: the next IDAW.
            if self.idaw_pending {
                self.idaw_pending = false;
                self.next_idaw(false)?;
            }
            let at = self.indirect.unwrap_or(0);
            let next = step(at, self.backward);
            self.idaw_pending = if self.backward {
                at & 0x7FF == 0
            } else {
                next & 0x7FF == 0
            };
            self.indirect = Some(next);
            return Ok(at);
        }
        let at = self.address;
        self.address = step(self.address, self.backward) & 0x00FF_FFFF;
        Ok(at)
    }

    /// Moves one byte, or skips it; false when the transfer has ended. The
    /// transfer as it was made byte by byte before it moved by runs: the
    /// reference for the tests of [`Self::run`].
    #[cfg(test)]
    fn byte(&mut self, store: Option<u8>) -> Option<u8> {
        if self.status & !channel::PCI != 0 {
            return None;
        }
        if self.residual == 0 && !self.chain_data() {
            if self.status & !channel::PCI == 0 {
                self.overrun = true;
            }
            return None;
        }
        let at = match self.next_address() {
            Ok(a) => a,
            Err(s) => {
                self.status |= s;
                return None;
            }
        };
        let result = match store {
            // Skip suppresses the storing of read data.
            Some(_) if self.ccw.flags & Ccw::SKIP != 0 => Ok(0),
            Some(v) => self.storage.store_u8(at, v).map(|()| 0),
            None => self.storage.fetch_u8(at),
        };
        match result {
            Ok(v) => {
                self.residual -= 1;
                self.transferred += 1;
                Some(v)
            }
            Err(f) => {
                self.status |= f.status();
                None
            }
        }
    }
}

impl Transfer<'_> {
    /// The data chain as it stands now, followed as `chain_data` follows
    /// it, one TIC between two CCWs: the bytes it can still transfer (the
    /// residual count of the CCW in control and the counts of the CCWs
    /// after it, each once), and whether it comes back to a CCW it has
    /// passed. A CCW that cannot be fetched ends it.
    fn data_chain(&self) -> (usize, bool) {
        let mut total = usize::from(self.residual);
        let (mut at, mut ccw) = (self.ccw_address, self.ccw);
        let mut passed = std::collections::HashSet::from([at]);
        while ccw.flags & Ccw::CD != 0 {
            let mut next = (at + 8) & 0x00FF_FFFF;
            let Ok(mut c) = self.storage.fetch_ccw(next) else {
                break;
            };
            if c.is_tic() {
                next = c.address;
                match self.storage.fetch_ccw(next) {
                    Ok(t) if !t.is_tic() => c = t,
                    _ => break,
                }
            }
            if !passed.insert(next) {
                return (total, true);
            }
            total += usize::from(c.count);
            (at, ccw) = (next, c);
        }
        (total, false)
    }
}

impl DataTransfer for Transfer<'_> {
    fn orient(&mut self) {
        self.oriented = true;
    }

    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let mut done = 0;
        while done < buf.len() {
            let Some((at, n)) = self.run(buf.len() - done, false) else {
                return done;
            };
            self.storage
                .fetch_run(at, &mut buf[done..done + n], self.backward);
            done += n;
        }
        done
    }

    fn fetch_up_to(&mut self, buf: &mut [u8]) -> usize {
        let n = self.fetch(buf);
        self.overrun = false;
        n
    }

    fn store(&mut self, data: &[u8]) -> usize {
        let mut done = 0;
        while done < data.len() {
            let Some((at, n)) = self.run(data.len() - done, true) else {
                return done;
            };
            // The CCW of the run: the skip flag suppresses the storing.
            if self.ccw.flags & Ccw::SKIP == 0 {
                self.storage
                    .store_run(at, &data[done..done + n], self.backward);
            }
            done += n;
        }
        done
    }

    fn command_chained(&self) -> bool {
        self.ccw.flags & Ccw::CC != 0
    }

    fn count(&self) -> Option<usize> {
        Some(self.data_chain().0)
    }

    fn chain_loops(&self) -> bool {
        self.data_chain().1
    }

    fn pci_pending(&self) -> bool {
        self.status & channel::PCI != 0
    }

    fn exhausted(&self) -> bool {
        self.residual == 0 && self.ccw.flags & Ccw::CD == 0
    }

    fn peek(&self, buf: &mut [u8]) -> usize {
        // A copy of the transfer fetches; this one does not move. The
        // channel fetches the data when the device takes it ([`Watch`]).
        let mut ahead = self.clone();
        ahead.storage.watch = None;
        ahead.fetch(buf)
    }
}

/// Starts the channel program designated by the CAW on `device` and runs
/// it to its end (START I/O, pp. 13-27 to 13-31), with 24-bit IDAWs.
pub fn start(mem: &MainStorage, caw: u32, device: &mut dyn Device) -> Start {
    start_with(mem, caw, device, Idaws::Bits24)
}

/// [`start`] with IDAWs of the format `idaws`.
pub fn start_with(mem: &MainStorage, caw: u32, device: &mut dyn Device, idaws: Idaws) -> Start {
    start_watched(mem, caw, device, idaws, None, None)
}

/// [`start_with`], the program's references to storage looked at by
/// `watch` ([`Watch`]); the device is started at `now` before its first
/// command ([`Device::started`], D232 Q10).
pub fn start_watched(
    mem: &MainStorage,
    caw: u32,
    device: &mut dyn Device,
    idaws: Idaws,
    watch: Option<&dyn Watch>,
    now: Option<u64>,
) -> Start {
    let key = (caw >> 28) as u8;
    let storage = ChannelStorage {
        mem,
        key,
        idaws,
        watch,
    };
    let rejected = |channel| Start::Rejected { unit: 0, channel };
    // CAW bits 4-7 must be zero, the CCW address doubleword-aligned.
    let first_address = caw & 0x00FF_FFFF;
    if caw & 0x0F00_0000 != 0 || first_address & 7 != 0 {
        return rejected(channel::PROGRAM_CHECK);
    }
    let first = match storage.program_ccw(first_address) {
        Ok(c) => c,
        Err(f) => return rejected(f.status()),
    };
    // A TIC cannot be the first CCW.
    if first.is_tic() || invalid(&first) {
        return rejected(channel::PROGRAM_CHECK);
    }
    device.started(now);
    finish(
        run(
            mem,
            Program::first(key, first_address, first, idaws),
            device,
            watch,
        ),
        device,
        true,
    )
}

/// The chain ends with the program, not while it waits. Before its
/// ending is made the device does what it has to do for the program
/// ([`Device::commit`]): if that fails, the ending has the device's
/// status for it, unit check, as when the last command had failed.
///
/// `later`: a program that ended with an interruption condition to come
/// may have its commit left to the writer of the device's control unit
/// ([`Device::commit_later`]); its ending is then owed ([`Start::Owed`]).
/// What ends within the instruction (a program not started, an immediate
/// command) is committed here, as its status is stored at once.
fn finish(mut started: Start, device: &mut dyn Device, later: bool) -> Start {
    match started {
        Start::Waiting(_) => return started,
        Start::Completed(c) if later && device.commit_later() => {
            device.chain_end();
            return Start::Owed(c);
        }
        _ => {}
    }
    let failed = device.commit();
    if let (Start::Completed(c), Some(unit)) = (&mut started, failed) {
        c.unit |= unit;
    }
    device.chain_end();
    started
}

/// Goes on with a program that waits, when its device no longer waits
/// ([`Device::waiting`]): the command it waits at is executed again with
/// the same CCW, and chaining goes on from it. The program is past initial
/// selection, so it ends ([`Start::Completed`]) or waits again.
pub fn resume(mem: &MainStorage, waiting: Waiting, device: &mut dyn Device) -> Start {
    resume_watched(mem, waiting, device, None)
}

/// [`resume`], the program's references to storage looked at by `watch`
/// ([`Watch`]).
pub fn resume_watched(
    mem: &MainStorage,
    waiting: Waiting,
    device: &mut dyn Device,
    watch: Option<&dyn Watch>,
) -> Start {
    finish(run(mem, waiting.0, device, watch), device, true)
}

/// Discontinues a program that waits, for CLEAR I/O (GA22-7000-10, pp.
/// 13-17 to 13-19): the device is signalled to end the command
/// ([`Device::halt`]), and the CSW describes the program at this moment,
/// the command's CCW and count; no interruption follows. Model choice: the
/// unit status is zero, as the PoO leaves it to the device and the
/// manuals of the devices that wait (the 3215 console) do not say.
pub fn clear(waiting: Waiting, device: &mut dyn Device) -> Completion {
    let p = waiting.0;
    device.halt();
    device.commit();
    device.chain_end();
    let (at, _, count) = p.position();
    Completion {
        key: p.key,
        ccw_address: (at + 8) & 0x00FF_FFFF,
        unit: 0,
        channel: p.status,
        count,
        delay: 0,
        deferred: None,
    }
}

/// Ends a program that waits, for HALT I/O or HALT DEVICE (GA22-7000-10,
/// pp. 13-21, 13-24, 13-25): the device ends the command with the status
/// of [`Device::halt`], and chaining is suppressed. The CSW designates the
/// command's CCW, with its count as the residual count, as nothing was
/// transferred, and incorrect length unless it is suppressed. Model
/// choice: the manuals of the devices that wait (the 3215 console) do not
/// give this ending; it is the ending of a read with no character typed.
pub fn halt(waiting: Waiting, device: &mut dyn Device) -> Completion {
    let p = waiting.0;
    let unit = device.halt();
    device.commit();
    device.chain_end();
    let (at, ccw, count) = p.position();
    let sli = ccw.flags & Ccw::SLI != 0 && ccw.flags & Ccw::CD == 0;
    let length = if sli || count == 0 {
        0
    } else {
        channel::INCORRECT_LENGTH
    };
    Completion {
        key: p.key,
        ccw_address: (at + 8) & 0x00FF_FFFF,
        unit,
        channel: p.status | length,
        count,
        delay: 0,
        deferred: None,
    }
}

/// The channel program of initial program load (p. 4-35): an implied READ
/// of 24 bytes to location 0 with command chaining and SLI, with key 0;
/// chaining continues with the CCW at location 8. The program's commit is
/// never left for later ([`Start::Owed`]): the load goes on from its
/// ending at once.
pub fn initial_program_load(mem: &MainStorage, device: &mut dyn Device) -> Start {
    initial_program_load_with(mem, device, Idaws::Bits24)
}

/// [`initial_program_load`] with IDAWs of the format `idaws`.
pub fn initial_program_load_with(
    mem: &MainStorage,
    device: &mut dyn Device,
    idaws: Idaws,
) -> Start {
    initial_program_load_watched(mem, device, idaws, None, None)
}

/// [`initial_program_load_with`], the program's references to storage
/// looked at by `watch` ([`Watch`]): the implied first CCW is not
/// fetched. The device is started at `now` before it ([`Device::started`],
/// D232 Q10).
pub fn initial_program_load_watched(
    mem: &MainStorage,
    device: &mut dyn Device,
    idaws: Idaws,
    watch: Option<&dyn Watch>,
    now: Option<u64>,
) -> Start {
    let first = Ccw {
        command: 0x02,
        address: 0,
        flags: Ccw::CC | Ccw::SLI,
        count: 24,
    };
    device.started(now);
    finish(
        run(mem, Program::first(0, 0, first, idaws), device, watch),
        device,
        false,
    )
}

/// Runs a program from the command at which it is.
fn run(
    mem: &MainStorage,
    program: Program,
    device: &mut dyn Device,
    watch: Option<&dyn Watch>,
) -> Start {
    let Program {
        key,
        mut at,
        mut ccw,
        mut idle_commands,
        mut initial,
        mut delay,
        status,
        pci_at,
        resumed,
        idaws,
        place,
    } = program;
    let mut place = place;
    let storage = ChannelStorage {
        mem,
        key,
        idaws,
        watch,
    };
    let mut transfer = Transfer {
        storage,
        ccw_address: at,
        ccw,
        address: 0,
        residual: 0,
        idaw: 0,
        indirect: None,
        idaw_pending: false,
        backward: false,
        status,
        pci_at,
        overrun: false,
        transferred: 0,
        oriented: false,
    };
    let mut again = resumed;
    loop {
        transfer.backward = Kind::of(ccw.command) == Some(Kind::ReadBackward);
        transfer.overrun = false;
        transfer.transferred = 0;
        transfer.oriented = false;
        // A command that moved data before it waited goes on where it
        // stands in its data chain (D168); its PCI flags were recognized
        // when the transfer reached them.
        let went_on = place.take();
        if let Some(p) = went_on {
            again = false;
            p.restore(&mut transfer);
        } else {
            let before = transfer.status;
            if let Err(s) = transfer.take(at, ccw) {
                return end(&transfer, key, 0, s);
            }
            // The command a waiting program goes on with: its PCI flag was
            // recognized when the program began to wait, and may have been
            // presented since (D164).
            if again {
                again = false;
                transfer.status = transfer.status & !channel::PCI | before & channel::PCI;
            }
        }
        let mut unit = device.execute(ccw.command, &mut transfer);
        delay += device.elapsed();
        let moved = transfer.transferred != 0 || went_on.is_some();
        // The command was accepted and waits for the device: initial
        // selection, if this is the first command, is over. A command that
        // has moved data waits only where its device says so (D168).
        if unit == 0
            && (!moved || device.moves_while_waiting())
            && transfer.status & !channel::PCI == 0
            && device.waiting()
        {
            return Start::Waiting(Waiting(Program {
                key,
                at,
                ccw,
                idle_commands,
                initial: false,
                delay,
                status: transfer.status,
                pci_at: transfer.pci_at,
                resumed: true,
                idaws,
                place: moved.then(|| Place::of(&transfer)),
            }));
        }
        if initial && unit & unit::CHANNEL_END == 0 && !moved {
            return Start::Rejected {
                unit,
                channel: transfer.status & !channel::PCI,
            };
        }
        // Channel end alone: device end follows later.
        let mut deferred = None;
        if unit & unit::DEVICE_END == 0 {
            deferred = device.deferred();
        }
        let last = transfer.ccw;
        let sli = last.flags & Ccw::SLI != 0 && last.flags & Ccw::CD == 0;
        // Immediate commands transfer no data and indicate no incorrect
        // length (p. 13-41).
        let immediate = !moved && Kind::of(ccw.command) == Some(Kind::Control);
        let mut status = transfer.status;
        // Not when the channel ended the transfer with a check, nor for a
        // command the device rejected in initial status, which started no
        // operation.
        let checked = status & !channel::PCI != 0;
        let started = unit & unit::CHANNEL_END != 0 || moved;
        if !immediate && started && !sli && !checked && (transfer.overrun || transfer.residual != 0)
        {
            status |= channel::INCORRECT_LENGTH;
        }
        let chain = last.flags & Ccw::CC != 0 && status & !channel::PCI == 0;
        if initial && immediate && !chain && status & !channel::PCI == 0 {
            return Start::Immediate {
                unit,
                channel: status,
                deferred,
            };
        }
        initial = false;
        idle_commands = if moved { 0 } else { idle_commands + 1 };
        // Command chaining waits for device end.
        if let (true, Some((later, de))) = (chain && unit == unit::CHANNEL_END, deferred) {
            delay += later;
            unit |= de;
            deferred = None;
        }
        let ending = |unit, status| {
            let mut c = end(&transfer, key, unit, status);
            if let Start::Completed(c) = &mut c {
                c.delay = delay;
                c.deferred = deferred;
            }
            c
        };
        // Oriented to the command's first CCW (D199 Q6 (b)): not when the
        // channel ended the transfer with a check of its own, so its status
        // is the PCI it recognized at most.
        if transfer.oriented && unit & unit::UNIT_CHECK != 0 && !checked {
            return Start::Completed(Completion {
                key,
                ccw_address: (at + 8) & 0x00FF_FFFF,
                unit,
                channel: transfer.status,
                count: ccw.count,
                delay,
                deferred,
            });
        }
        // Command chaining on device end with channel end and no unusual
        // condition; status modifier skips a CCW (p. 13-41).
        let normal = unit & !(unit::STATUS_MODIFIER) == unit::CHANNEL_END | unit::DEVICE_END;
        if !chain || !normal {
            return ending(unit, status);
        }
        if idle_commands >= CHAIN_LIMIT {
            return ending(unit, status | channel::PROGRAM_CHECK);
        }
        let skip = if unit & unit::STATUS_MODIFIER != 0 {
            16
        } else {
            8
        };
        match next_command(&transfer.storage, transfer.ccw_address + skip) {
            Ok((a, c)) => {
                at = a;
                ccw = c;
            }
            Err((ccw_address, s)) => {
                // The device end that caused chaining creates no
                // interruption condition, and the device never receives
                // the new command: the unit status is zero (pp. 13-43,
                // 13-79).
                return Start::Completed(Completion {
                    key,
                    ccw_address,
                    unit: 0,
                    channel: (status & channel::PCI) | s,
                    count: 0,
                    delay,
                    deferred: None,
                });
            }
        }
    }
}

/// The format errors of a CCW of a command: count zero, the reserved
/// flags, an invalid command code (p. 13-40).
fn invalid(ccw: &Ccw) -> bool {
    ccw.count == 0 || ccw.flags & Ccw::RESERVED != 0 || Kind::of(ccw.command).is_none()
}

/// The next CCW of command chaining at `at`, following one TIC. On an
/// error, the CCW address for the CSW and the channel status: the CCW in
/// error, the TIC with an invalid CCW address, or the second of two TICs,
/// plus 8 (p. 13-76).
fn next_command(storage: &ChannelStorage<'_>, at: u32) -> Result<(u32, Ccw), (u32, u8)> {
    let mut at = at & 0x00FF_FFFF;
    let after = |a: u32| (a + 8) & 0x00FF_FFFF;
    let mut ccw = storage
        .program_ccw(at)
        .map_err(|f| (after(at), f.status()))?;
    if ccw.is_tic() {
        let tic = at;
        if ccw.address & 7 != 0 {
            return Err((after(tic), channel::PROGRAM_CHECK));
        }
        at = ccw.address;
        ccw = storage.program_ccw(at).map_err(|f| match f {
            Fault::Addressing => (after(tic), f.status()),
            Fault::Protection => (after(at), f.status()),
        })?;
        // TIC to TIC.
        if ccw.is_tic() {
            return Err((after(at), channel::PROGRAM_CHECK));
        }
    }
    if invalid(&ccw) {
        return Err((after(at), channel::PROGRAM_CHECK));
    }
    Ok((at, ccw))
}

/// The completion of a program at the CCW in control.
fn end(transfer: &Transfer<'_>, key: u8, unit: u8, channel: u8) -> Start {
    Start::Completed(Completion {
        key,
        ccw_address: (transfer.ccw_address + 8) & 0x00FF_FFFF,
        unit,
        channel,
        count: transfer.residual,
        delay: 0,
        deferred: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_mem::StorageKey;

    /// A small generator of pseudo-random numbers (xorshift), so that the
    /// cases are the same in every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn one_in(&mut self, n: u64) -> bool {
            self.below(n) == 0
        }
    }

    /// The storage of a case: 16K of pseudo-random bytes, a key of its own
    /// for each 2K block, and a chain of CCWs at X'100' (data chaining,
    /// skip, indirect data addressing with its IDAWs at X'200'), the
    /// first of which is returned with the CAW key.
    fn case(r: &mut Rng) -> (MainStorage, Ccw, u8) {
        let mem = MainStorage::new(0x4000);
        let bytes: Vec<u8> = (0..0x4000).map(|_| r.next() as u8).collect();
        mem.write(0, &bytes).unwrap();
        // Keys 0, 1, 2 and 2 fetch-protected.
        for block in (0..0x4000).step_by(0x800) {
            let key = [0x00, 0x10, 0x20, 0x28][r.below(4) as usize];
            mem.set_key(block, StorageKey::from_byte(key)).unwrap();
        }
        // The CCWs and IDAWs are where key 0 protects nothing.
        mem.set_key(0, StorageKey::from_byte(0)).unwrap();
        let ccws = 1 + r.below(4) as u32;
        let mut first = None;
        for i in 0..ccws {
            let mut flags = 0;
            if i + 1 < ccws {
                flags |= Ccw::CD;
            }
            if r.one_in(5) {
                flags |= Ccw::SKIP;
            }
            // Some data areas run past the end of storage.
            let mut address = r.below(0x4400) as u32;
            if r.one_in(3) {
                flags |= Ccw::IDA;
                let list = 0x200 + 0x40 * i;
                let mut idaw = address;
                for k in 0..8 {
                    mem.write_u32(u64::from(list + 4 * k), idaw).unwrap();
                    // The next 2K block, its start or (backward) its end;
                    // now and then one that is not on a boundary.
                    idaw = (r.below(0x8) as u32) * 0x800;
                    if r.one_in(2) {
                        idaw += 0x7FF;
                    }
                    if r.one_in(40) {
                        idaw = r.below(0x4000) as u32;
                    }
                }
                address = list;
            }
            let most = if r.one_in(2) { 40 } else { 5000 };
            let count = 1 + r.below(most) as u16;
            let dw = 0x02u64 << 56
                | u64::from(address) << 32
                | u64::from(flags) << 24
                | u64::from(count);
            mem.write_u64(u64::from(0x100 + 8 * i), dw).unwrap();
            first.get_or_insert(Ccw::decode(dw));
        }
        (mem, first.expect("a CCW"), r.below(3) as u8)
    }

    fn transfer(mem: &MainStorage, key: u8, ccw: Ccw, backward: bool) -> Transfer<'_> {
        let mut t = Transfer {
            storage: ChannelStorage {
                mem,
                key,
                idaws: Idaws::Bits24,
                watch: None,
            },
            ccw_address: 0x100,
            ccw,
            address: 0,
            residual: 0,
            idaw: 0,
            indirect: None,
            idaw_pending: false,
            backward,
            status: 0,
            pci_at: 0,
            overrun: false,
            transferred: 0,
            oriented: false,
        };
        if let Err(s) = t.take(0x100, ccw) {
            t.status |= s;
        }
        t
    }

    /// What the program and the device see of a transfer.
    fn seen(t: &Transfer<'_>) -> (u32, Ccw, u16, u8, bool, usize) {
        (
            t.ccw_address,
            t.ccw,
            t.residual,
            t.status,
            t.overrun,
            t.transferred,
        )
    }

    /// Storage with its keys (the reference and change bits).
    fn image(mem: &MainStorage) -> (Vec<u8>, Vec<u8>) {
        let mut bytes = vec![0; 0x4000];
        mem.read(0, &mut bytes).unwrap();
        let keys = (0..0x4000)
            .step_by(0x800)
            .map(|a| mem.key(a).unwrap().to_byte())
            .collect();
        (bytes, keys)
    }

    /// Runs of the transfer do what its bytes one by one did: the same
    /// bytes moved, the same counts, status and CCW in control, the same
    /// reference and change bits, for reads, reads backward and writes in
    /// pieces of every size, across 2K blocks of other keys, IDAWs, the
    /// end of storage, skip and data chaining.
    /// A device that stores a byte, or waits, and notes what the channel
    /// asks of it at a program's end.
    #[derive(Default)]
    struct Ends {
        waits: bool,
        fails: Option<u8>,
        asked: Vec<&'static str>,
        /// It leaves its commit for later when asked to.
        later: bool,
        /// Its command is immediate, or rejected with this status.
        immediate: bool,
        rejects: Option<u8>,
    }

    impl Device for Ends {
        fn execute(&mut self, _: u8, data: &mut dyn DataTransfer) -> u8 {
            if self.waits {
                return 0;
            }
            if let Some(status) = self.rejects {
                return status;
            }
            if !self.immediate {
                data.store(&[0xAA]);
            }
            unit::CHANNEL_END | unit::DEVICE_END
        }
        fn waiting(&mut self) -> bool {
            self.waits
        }
        fn chain_end(&mut self) {
            self.asked.push("chain end");
        }
        fn commit(&mut self) -> Option<u8> {
            self.asked.push("commit");
            self.fails
        }
        fn commit_later(&mut self) -> bool {
            self.asked.push("commit later");
            self.later
        }
    }

    /// At a program's end the device commits what the program did before
    /// the chain ends and the ending is made; a status it gives for that
    /// is in the ending. A program that waits is not at its end; halted
    /// or cleared, it is.
    #[test]
    fn a_program_commits_at_its_end() {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        let mem = MainStorage::new(0x1000);
        // A read of one byte to X'200'.
        mem.write(0x100, &[0x02, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
            .unwrap();
        let mut d = Ends::default();
        let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(c.unit, END);
        // Asked first whether it leaves the commit for later.
        assert_eq!(d.asked, ["commit later", "commit", "chain end"]);
        // The device could not: its status with the ending's.
        let mut d = Ends {
            fails: Some(unit::UNIT_CHECK),
            ..Ends::default()
        };
        let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(c.unit, END | unit::UNIT_CHECK);
        assert_eq!((c.ccw_address, c.count), (0x108, 0));
        // As at an initial program load.
        let mut d = Ends {
            fails: Some(unit::UNIT_CHECK),
            ..Ends::default()
        };
        mem.write(0, &[0; 24]).unwrap();
        mem.write(8, &[0x02, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
            .unwrap();
        let Start::Completed(c) = initial_program_load(&mem, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(c.unit & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert_eq!(d.asked, ["commit", "chain end"]);
        // A program that waits has not ended.
        for halted in [true, false] {
            let mut d = Ends {
                waits: true,
                ..Ends::default()
            };
            let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
                panic!("the program waits");
            };
            assert!(d.asked.is_empty());
            if halted {
                halt(w, &mut d);
            } else {
                clear(w, &mut d);
            }
            assert_eq!(d.asked, ["commit", "chain end"]);
        }
        // Resumed, it ends as a program that did not wait.
        let mut d = Ends {
            waits: true,
            ..Ends::default()
        };
        let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
            panic!("the program waits");
        };
        d.waits = false;
        d.fails = Some(unit::UNIT_CHECK);
        let Start::Completed(c) = resume(&mem, w, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(c.unit, END | unit::UNIT_CHECK);
        assert_eq!(d.asked, ["commit later", "commit", "chain end"]);
    }

    /// A device may leave the commit of a program that ended with an
    /// interruption condition to come to the writer of its control unit:
    /// the chain ends, and the ending is owed, as the program made it.
    /// What ends within the instruction, and an initial program load, is
    /// committed at once.
    #[test]
    fn a_commit_left_for_later_makes_the_ending_owed() {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        let mem = MainStorage::new(0x1000);
        mem.write(0x100, &[0x02, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
            .unwrap();
        let later = || Ends {
            later: true,
            // What the device would say of a commit made at once.
            fails: Some(unit::UNIT_CHECK),
            ..Ends::default()
        };
        let mut d = later();
        let Start::Owed(c) = start(&mem, 0x100, &mut d) else {
            panic!("the ending is owed");
        };
        // The ending without a status of the commit, which is to come.
        assert_eq!((c.unit, c.ccw_address, c.count), (END, 0x108, 0));
        assert_eq!(d.asked, ["commit later", "chain end"]);
        // A program that waited and went on.
        let mut d = Ends {
            waits: true,
            ..later()
        };
        let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
            panic!("the program waits");
        };
        assert!(d.asked.is_empty());
        d.waits = false;
        assert!(matches!(resume(&mem, w, &mut d), Start::Owed(_)));
        assert_eq!(d.asked, ["commit later", "chain end"]);
        // Halted or cleared while it waits: its status is stored or its
        // ending made at once.
        for halted in [true, false] {
            let mut d = Ends {
                waits: true,
                ..later()
            };
            let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
                panic!("the program waits");
            };
            if halted {
                halt(w, &mut d);
            } else {
                clear(w, &mut d);
            }
            assert_eq!(d.asked, ["commit", "chain end"]);
        }
        // An immediate command, and one rejected at initial selection:
        // the status is stored by the instruction.
        let mut d = Ends {
            immediate: true,
            ..later()
        };
        mem.write(0x108, &[0x03, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x01])
            .unwrap();
        assert!(matches!(
            start(&mem, 0x108, &mut d),
            Start::Immediate { .. }
        ));
        assert_eq!(d.asked, ["commit", "chain end"]);
        let mut d = Ends {
            rejects: Some(unit::UNIT_CHECK),
            ..later()
        };
        assert!(matches!(start(&mem, 0x100, &mut d), Start::Rejected { .. }));
        assert_eq!(d.asked, ["commit", "chain end"]);
        // An initial program load goes on from its ending at once.
        let mut d = later();
        mem.write(0, &[0; 24]).unwrap();
        mem.write(8, &[0x02, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
            .unwrap();
        let Start::Completed(c) = initial_program_load(&mem, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(c.unit & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert_eq!(d.asked, ["commit", "chain end"]);
    }

    /// A traced device, and one whose endings come together, commit and
    /// are packed as the device itself.
    #[test]
    fn a_wrapped_device_commits_and_is_packed_as_itself() {
        struct Packs;
        impl Compact for Packs {
            fn compact(&self, _: Option<Instant>) -> Compacted {
                Compacted {
                    packing: Some("its own".to_owned()),
                    ..Compacted::default()
                }
            }
        }
        struct Drive;
        impl Device for Drive {
            fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
                unit::CHANNEL_END | unit::DEVICE_END
            }
            fn commit(&mut self) -> Option<u8> {
                Some(unit::UNIT_CHECK)
            }
            fn commit_later(&mut self) -> bool {
                true
            }
            fn committed(&mut self) -> Option<Option<u8>> {
                Some(Some(unit::UNIT_EXCEPTION))
            }
            fn compactor(&mut self) -> Option<Arc<dyn Compact>> {
                Some(Arc::new(Packs))
            }
        }
        let wrapped: [Box<dyn Device>; 2] = [
            Box::new(Trace {
                address: 0x150,
                device: Box::new(Drive),
            }),
            Box::new(EndsTogether(Drive)),
        ];
        for mut d in wrapped {
            assert_eq!(d.commit(), Some(unit::UNIT_CHECK));
            assert!(d.commit_later());
            assert_eq!(d.committed(), Some(Some(unit::UNIT_EXCEPTION)));
            let packs = d.compactor().expect("the device's compactor");
            assert_eq!(packs.compact(None).packing.as_deref(), Some("its own"));
            // A compactor serves no commits unless it says so.
            packs.serve(Arc::default(), Arc::new(|| {}));
            assert!(!packs.commit());
            packs.leave();
        }
        // A device has nothing to commit or to pack unless it says so.
        struct Plain;
        impl Device for Plain {
            fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
                unit::CHANNEL_END | unit::DEVICE_END
            }
        }
        assert_eq!(Plain.commit(), None);
        assert!(!Plain.commit_later());
        assert_eq!(Plain.committed(), Some(None));
        assert!(Plain.compactor().is_none());
    }

    #[test]
    fn runs_move_what_bytes_moved() {
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        for case_number in 0..20_000 {
            let (mem_runs, ccw, key) = case(&mut r);
            let (bytes, keys) = image(&mem_runs);
            let mem_bytes = MainStorage::new(0x4000);
            mem_bytes.write(0, &bytes).unwrap();
            for (k, block) in (0..0x4000).step_by(0x800).enumerate() {
                mem_bytes
                    .set_key(block, StorageKey::from_byte(keys[k]))
                    .unwrap();
            }
            let store = r.one_in(2) || r.one_in(2);
            let backward = r.one_in(4);
            let mut runs = transfer(&mem_runs, key, ccw, backward);
            let mut one = transfer(&mem_bytes, key, ccw, backward);
            for _ in 0..1 + r.below(4) {
                let most = if r.one_in(2) { 64 } else { 6000 };
                let len = 1 + r.below(most) as usize;
                if store {
                    let data: Vec<u8> = (0..len).map(|_| r.next() as u8).collect();
                    let n = runs.store(&data);
                    let m = data
                        .iter()
                        .position(|&v| one.byte(Some(v)).is_none())
                        .unwrap_or(len);
                    assert_eq!(n, m, "case {case_number}: bytes stored");
                } else {
                    let mut a = vec![0; len];
                    let mut b = vec![0; len];
                    let n = runs.fetch(&mut a);
                    let m = b
                        .iter_mut()
                        .position(|v| match one.byte(None) {
                            Some(x) => {
                                *v = x;
                                false
                            }
                            None => true,
                        })
                        .unwrap_or(len);
                    assert_eq!(n, m, "case {case_number}: bytes fetched");
                    assert_eq!(a, b, "case {case_number}: data fetched");
                }
                assert_eq!(seen(&runs), seen(&one), "case {case_number}");
            }
            assert!(
                image(&mem_runs) == image(&mem_bytes),
                "case {case_number}: storage"
            );
        }
    }

    /// A device that stores six bytes and ends a Read with `unit`, device
    /// end `later` if not with it; a No-op it ends at once. Each command
    /// takes 7 units of time. It ends the command `orients` oriented to its
    /// first CCW (D199 Q6 (b)), and counts its commands.
    #[derive(Default)]
    struct Orients {
        orients: Option<u8>,
        unit: u8,
        later: Option<(u64, u8)>,
        commands: usize,
    }

    impl Device for Orients {
        fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
            self.commands += 1;
            if self.orients == Some(command) {
                data.orient();
            }
            if command == 0x03 {
                return unit::CHANNEL_END | unit::DEVICE_END;
            }
            data.store(&[0x55; 6]);
            self.unit
        }
        fn deferred(&mut self) -> Option<(u64, u8)> {
            self.later
        }
        fn elapsed(&mut self) -> u64 {
            7
        }
    }

    fn ccw_bytes(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    /// A device's oriented ending (D199 Q6 (b); GA22-7000-10 pp. 13-53,
    /// 13-54, 13-70): the CSW's CCW address is 8 past the command's first
    /// CCW and its count that CCW's, without incorrect length, after data
    /// chaining through a TIC; the first CCW is the CAW's or the target of
    /// a command-chained TIC; with indirect data addressing on it the
    /// same; a PCI flag on it gives the one PCI the transfer recognized;
    /// the key is the CAW's and no status is deferred; command chaining
    /// after it is suppressed; a traced device's the same. Without the
    /// orientation, or without unit check, or after a check of the
    /// channel's own, or oriented in an earlier command of the chain, the
    /// channel's ordinary CSW names the last CCW of the data chain.
    #[test]
    fn a_device_ends_a_command_oriented_to_its_first_ccw() {
        const ENDS: u8 = unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK;
        // A Read of 4 bytes to X'800' at X'100', data-chained through a
        // TIC at X'108' to a CCW of 8 bytes to X'900' at X'200', which
        // command-chains to a No-op at X'208'.
        let program = |first_flags: u8, first_address: u32| {
            let mem = MainStorage::new(0x2000);
            let first = ccw_bytes(0x02, first_address, Ccw::CD | first_flags, 4);
            mem.write(0x100, &first).unwrap();
            mem.write(0x108, &ccw_bytes(0x08, 0x200, 0, 0)).unwrap();
            mem.write(0x200, &ccw_bytes(0x02, 0x900, Ccw::CC, 8))
                .unwrap();
            mem.write(0x208, &ccw_bytes(0x03, 0, 0, 1)).unwrap();
            // The IDAW for X'800'.
            mem.write(0x400, &0x800u32.to_be_bytes()).unwrap();
            // A No-op that command-chains to a TIC to X'100'.
            mem.write(0x300, &ccw_bytes(0x03, 0, Ccw::CC, 1)).unwrap();
            mem.write(0x308, &ccw_bytes(0x08, 0x100, 0, 0)).unwrap();
            mem
        };
        let read = Some(0x02);
        let run = |mem: &MainStorage, caw: u32, orients: Option<u8>| {
            let mut d = Orients {
                orients,
                unit: ENDS,
                ..Orients::default()
            };
            let Start::Completed(c) = start(mem, caw, &mut d) else {
                panic!("the program ends");
            };
            (c, d.commands)
        };
        let stored = |mem: &MainStorage| {
            let mut a = [0u8; 5];
            let mut b = [0u8; 3];
            mem.read(0x800, &mut a).unwrap();
            mem.read(0x900, &mut b).unwrap();
            (a, b)
        };
        let data = ([0x55, 0x55, 0x55, 0x55, 0], [0x55, 0x55, 0]);
        // The channel's ordinary ending: the last CCW of the data chain,
        // its residual count, incorrect length.
        let mem = program(0, 0x800);
        let (c, commands) = run(&mem, 0x100, None);
        assert_eq!(
            (c.ccw_address, c.unit, c.channel, c.count, commands),
            (0x208, ENDS, channel::INCORRECT_LENGTH, 6, 1)
        );
        // Oriented: the first CCW, its count, no incorrect length, the No-op
        // not executed, the data where the chain put it.
        let (c, commands) = run(&mem, 0x100, read);
        assert_eq!(
            (c.ccw_address, c.unit, c.channel, c.count, commands),
            (0x108, ENDS, 0, 4, 1)
        );
        assert_eq!(stored(&mem), data);
        // The CAW's key, the time, device end later.
        let mem = program(0, 0x800);
        mem.set_key(0x800, StorageKey::from_byte(0x50)).unwrap();
        let later = Some((10, unit::DEVICE_END));
        let mut d = Orients {
            orients: read,
            unit: unit::CHANNEL_END | unit::UNIT_CHECK,
            later,
            ..Orients::default()
        };
        let Start::Completed(c) = start(&mem, 0x5000_0100, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(
            c,
            Completion {
                key: 5,
                ccw_address: 0x108,
                unit: unit::CHANNEL_END | unit::UNIT_CHECK,
                channel: 0,
                count: 4,
                delay: 7,
                deferred: later,
            }
        );
        // Reached by command chaining through a TIC: the TIC's target.
        let mem = program(0, 0x800);
        let (c, commands) = run(&mem, 0x300, read);
        assert_eq!(
            (c.ccw_address, c.unit, c.channel, c.count, commands),
            (0x108, ENDS, 0, 4, 2)
        );
        // Oriented in the No-op before: the ordinary ending.
        let (c, commands) = run(&mem, 0x300, Some(0x03));
        assert_eq!(
            (c.ccw_address, c.unit, c.channel, c.count, commands),
            (0x208, ENDS, channel::INCORRECT_LENGTH, 6, 2)
        );
        // Indirect data addressing on the first CCW.
        let mem = program(Ccw::IDA, 0x400);
        let (c, _) = run(&mem, 0x100, read);
        assert_eq!((c.ccw_address, c.channel, c.count), (0x108, 0, 4));
        assert_eq!(stored(&mem), data);
        // A PCI flag on the first CCW: the one PCI.
        let mem = program(Ccw::PCI, 0x800);
        let (c, _) = run(&mem, 0x100, read);
        assert_eq!(
            (c.ccw_address, c.channel, c.count),
            (0x108, channel::PCI, 4)
        );
        // Without unit check: the ordinary ending, and incorrect length
        // suppresses the command chaining.
        let mem = program(0, 0x800);
        let mut d = Orients {
            orients: read,
            unit: unit::CHANNEL_END | unit::DEVICE_END,
            ..Orients::default()
        };
        let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!(
            (c.ccw_address, c.unit, c.channel, c.count, d.commands),
            (
                0x208,
                unit::CHANNEL_END | unit::DEVICE_END,
                channel::INCORRECT_LENGTH,
                6,
                1
            )
        );
        // The channel's own check, storing past the end of storage: the
        // channel's ending.
        let mem = program(0, 0x1FFE);
        let (ordinary, _) = run(&mem, 0x100, None);
        assert_ne!(ordinary.channel & channel::PROGRAM_CHECK, 0);
        assert_eq!(run(&mem, 0x100, read).0, ordinary);
        // Traced.
        let mem = program(0, 0x800);
        let mut d = Trace {
            address: 0x190,
            device: Box::new(Orients {
                orients: read,
                unit: ENDS,
                ..Orients::default()
            }),
        };
        let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
            panic!("the program ends");
        };
        assert_eq!((c.ccw_address, c.channel, c.count), (0x108, 0, 4));
    }
}
