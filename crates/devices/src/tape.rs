//! Magnetic tape: the IBM 3420 model 8 tape unit, nine tracks, on the
//! 3803 model 2 tape control (GA32-0021-1, "3803-2/3420 Subsystems
//! Description", cited as [0021]; S229-6019-2, reference guide, [S229]).
//! The tape is an AWSTAPE or HET image (`ferrite_media::tape`).
//!
//! The commands present their status as the manual groups them ([0021]
//! pp. 22-27): the burst commands (read, write, sense) channel end and
//! device end together; the motion commands (rewind, spacing, tape mark,
//! erase) channel end at once and device end when the motion is done;
//! the non-motion commands (No-op, Mode Set) channel end and device end
//! at once.
//!
//! Model choices: the tape has no end-of-tape marker unless one is set
//! ([`Tape::set_end_of_tape`]); reading past the recorded data stops
//! where the data ends; the density is recorded for the sense bytes but
//! does not change the image. Not modelled: seven-track units, Request
//! Track-In-Error, Loop Write-to-Read, Set Diagnose, Diagnostic Mode Set
//! and the two-channel switch's Sense Reserve and Sense Release (D216 Q3),
//! which are rejected, as is Mode Set 800 BPI; errors of the medium.
//!
//! With the two-channel switch ([0021] pp. 15-16) the 3803 is reached
//! through two channels of one CPC (D216): the drive takes D211's
//! interfaces ([`Paths`]), busy alone to the one while the other's program
//! runs on it or its unit check is not yet followed by its next command
//! but a No-op, and owing a device end to each interface presented busy
//! ([0021] pp. 28, 40-41). The tape control's own busy and control unit
//! end, to another channel's command for any of its drives, are not
//! modelled, as on one channel (N120).

use std::io;

use ferrite_ccw::{DataTransfer, Device, Due, Interface, LOCAL, Paths, unit};
use ferrite_media::tape::{Block, Medium, TapeImage};

use crate::MILLISECOND;
use crate::dasd::holders::Holders;

/// Sense byte 0 ([0021] p. 39): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense byte 0: equipment check.
pub const EQUIPMENT_CHECK: u8 = 0x10;
/// Sense byte 0: data check.
pub const DATA_CHECK: u8 = 0x08;
/// Sense byte 1: noise.
pub const NOISE: u8 = 0x80;
/// Sense byte 1: tape unit status A (ready).
pub const STATUS_A: u8 = 0x40;
/// Sense byte 1: tape unit status B (not ready).
pub const STATUS_B: u8 = 0x20;
/// Sense byte 1: load point.
pub const LOAD_POINT: u8 = 0x08;
/// Sense byte 1: file protect.
pub const FILE_PROTECT: u8 = 0x02;
/// Sense byte 3: backward status.
pub const BACKWARD: u8 = 0x02;
/// Sense byte 4: tape indicate (past the end-of-tape marker).
pub const TAPE_INDICATE: u8 = 0x20;
/// Sense byte 17 bit 0: the Two-Channel Switch feature ([0021] p. 48).
pub const TWO_CHANNEL_SWITCH: u8 = 0x80;

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// The status that comes with a motion's later device end: control unit
/// end with a unit check or unit exception, as channel end came before it
/// (D217 Q3; [0021] p. 37; [6866] p. 21; [0042] p. 69).
pub(crate) fn ended(status: u8) -> u8 {
    if status & (unit::UNIT_CHECK | unit::UNIT_EXCEPTION) != 0 {
        status | unit::CONTROL_UNIT_END
    } else {
        status
    }
}

/// The recording density, set by Mode Set 2 ([0021] p. 22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    /// 6250 BPI, group coded (X'D3').
    Gcr6250,
    /// 1600 BPI, phase encoded (X'C3').
    Pe1600,
}

/// Timing of the 3420 model 8 ([0021] p. 12; [S229] p. 1): 200 inches a
/// second, 1,250,000 bytes a second at 6250 BPI and 320,000 at 1600; an
/// interblock gap passes in 1.5 ms at 6250 and 3.0 ms at 1600; rewinding
/// 2400 feet takes 45 s, about 640 inches a second.
mod timing {
    use super::{Density, MILLISECOND};

    /// TOD-clock units for the gap and `bytes` of data.
    pub fn block(density: Density, bytes: usize) -> u64 {
        let (gap, rate_per_ms) = match density {
            Density::Gcr6250 => (3 * MILLISECOND / 2, 1250),
            Density::Pe1600 => (3 * MILLISECOND, 320),
        };
        gap + bytes as u64 * MILLISECOND / rate_per_ms
    }

    /// TOD-clock units to rewind `inches` of tape.
    pub fn rewind(inches: u64) -> u64 {
        (inches * 1000 / 640) * MILLISECOND
    }
}

/// A tape drive the operator mounts tapes on and unloads (`mount`,
/// `unmount`): the 3420 here, and the 3480 (`crate::ibm3480`).
pub trait Drive<F>: Send {
    /// Whether a tape is mounted.
    fn mounted(&self) -> bool;
    /// The operator mounts `tape` at the load point and makes the drive
    /// ready, file protected if `file_protected`.
    fn mount(&mut self, tape: TapeImage<F>, file_protected: bool);
    /// The operator removes the tape.
    fn unload(&mut self) -> Option<TapeImage<F>>;
}

/// Tells the operator that a program's Rewind Unload took the tape off the
/// drive, with the name of its image (FE0405I); the operator's own
/// `unmount` is answered by itself.
pub struct Unloads(Box<dyn Fn(&str) + Send>);

impl Unloads {
    /// Tells it through `tell`.
    pub fn new(tell: impl Fn(&str) + Send + 'static) -> Self {
        Self(Box::new(tell))
    }

    /// The program's Rewind Unload took `tape` off: its file is closed
    /// before the operator hears of it, so that it can be mounted at once.
    pub(crate) fn tell<F: Medium>(&self, tape: TapeImage<F>) {
        let name = tape.name().to_owned();
        drop(tape);
        (self.0)(&name);
    }
}

impl std::fmt::Debug for Unloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unloads")
    }
}

/// A tape drive.
#[derive(Debug)]
pub struct Tape<F> {
    tape: Option<TapeImage<F>>,
    file_protected: bool,
    density: Density,
    backward: bool,
    /// The file offset of the end-of-tape marker.
    end_of_tape: Option<u64>,
    sense: [u8; 24],
    later: Option<(u64, u8)>,
    elapsed: u64,
    /// The previous command of the chain, for Data Security Erase.
    after_erase_gap: bool,
    /// A command found the unit not ready ([0021] pp. 37, 41), or its
    /// Rewind Unload made it so (p. 25, the note): device end when it
    /// becomes ready.
    primed: bool,
    /// The 3803 has the Two-Channel Switch (D216 Q1): sense byte 17.
    switch: bool,
    /// Who holds the drive among its interfaces (D216 Q2).
    holders: Holders,
    /// Where the unload by a program is told.
    unloads: Option<Unloads>,
}

impl<F: Medium> Tape<F> {
    /// A drive with `tape` mounted at the load point and ready, without a
    /// write-enable ring if `file_protected`; or without a tape.
    pub fn new(tape: Option<TapeImage<F>>, file_protected: bool) -> Self {
        Self {
            tape,
            file_protected,
            density: Density::Gcr6250,
            backward: false,
            end_of_tape: None,
            sense: [0; 24],
            later: None,
            elapsed: 0,
            after_erase_gap: false,
            primed: false,
            switch: false,
            holders: Holders::default(),
            unloads: None,
        }
    }

    /// The drive tells the operator through `unloads` when a program
    /// unloads its tape.
    #[must_use]
    pub fn with_unloads(mut self, unloads: Unloads) -> Self {
        self.unloads = Some(unloads);
        self
    }

    /// The drive on a 3803 with the Two-Channel Switch feature ([0021] pp.
    /// 15-16, 48; D216 Q1): sense byte 17 says so. Sense Reserve and Sense
    /// Release are still rejected (D216 Q3).
    #[must_use]
    pub fn with_two_channel_switch(mut self) -> Self {
        self.switch = true;
        self
    }

    /// The operator mounts a tape at the load point and makes the unit
    /// ready; if a program found it not ready or unloaded it, device end
    /// follows (after a signal to the channel).
    pub fn mount(&mut self, tape: TapeImage<F>, file_protected: bool) {
        self.tape = Some(tape);
        self.file_protected = file_protected;
        self.backward = false;
    }

    /// The mounted tape.
    pub fn tape(&mut self) -> Option<&mut TapeImage<F>> {
        self.tape.as_mut()
    }

    /// The operator removes the tape.
    pub fn unload(&mut self) -> Option<TapeImage<F>> {
        self.tape.take()
    }

    /// Places the end-of-tape marker after `offset` bytes of the image.
    pub fn set_end_of_tape(&mut self, offset: Option<u64>) {
        self.end_of_tape = offset;
    }

    /// Past the end-of-tape marker.
    fn tape_indicate(&self) -> bool {
        match (&self.tape, self.end_of_tape) {
            (Some(t), Some(eot)) => t.offset() > eot,
            _ => false,
        }
    }

    /// The sense bytes with the state of the unit ([0021] pp. 39-49).
    fn sense_bytes(&self) -> [u8; 24] {
        let mut s = self.sense;
        match &self.tape {
            Some(t) => {
                s[1] |= STATUS_A;
                if t.at_load_point() {
                    s[1] |= LOAD_POINT;
                }
            }
            None => s[1] |= STATUS_B,
        }
        if self.file_protected || self.tape.is_none() {
            s[1] |= FILE_PROTECT;
        }
        if self.density == Density::Pe1600 {
            s[3] |= 0x04;
        }
        if self.backward {
            s[3] |= BACKWARD;
        }
        if self.tape_indicate() {
            s[4] |= TAPE_INDICATE;
        }
        // A new subsystem; dual density, set to 6250, model 8.
        s[5] |= 0x40;
        s[6] =
            0x20 | if self.density == Density::Gcr6250 {
                0x10
            } else {
                0
            } | 0x0D;
        if self.switch {
            s[17] |= TWO_CHANNEL_SWITCH;
        }
        s
    }

    fn check(&mut self, byte0: u8, byte1: u8) {
        self.sense = [0; 24];
        self.sense[0] = byte0;
        self.sense[1] = byte1;
    }

    /// Command reject in initial status.
    fn reject(&mut self) -> u8 {
        self.check(COMMAND_REJECT, 0);
        unit::UNIT_CHECK
    }

    /// An error of the image file: equipment check.
    fn equipment(&mut self, _: io::Error) -> u8 {
        self.check(EQUIPMENT_CHECK, 0);
        END | unit::UNIT_CHECK
    }

    /// Channel end now, device end with `status` after `time`. A unit
    /// check or unit exception with that device end brings control unit
    /// end with it: "Upon completion of a control operation which had
    /// Channel End in the initial status and during which a Unit Check or
    /// Unit Exception was detected" ([0021] p. 37; [6866] p. 21, bit 2
    /// item 2; D217 Q3).
    fn motion(&mut self, time: u64, status: u8) -> u8 {
        self.later = Some((time.max(1), unit::DEVICE_END | ended(status)));
        unit::CHANNEL_END
    }

    /// Reads a block in either direction; data check and noise past the
    /// recorded data, unit check at the load point going backward.
    fn read_block(&mut self, backward: bool) -> Result<Block, u8> {
        let tape = self.tape.as_mut().unwrap();
        let read = if backward {
            tape.read_backward()
        } else {
            tape.read_forward()
        };
        match read {
            Ok(Some(block)) => Ok(block),
            // Backward at the load point ([0021] pp. 23, 25): unit check,
            // with load point in the sense bytes.
            Ok(None) if backward => {
                self.check(0, 0);
                Err(unit::UNIT_CHECK)
            }
            // No data: data check and noise ([0021] pp. 40, 43).
            Ok(None) => {
                self.check(DATA_CHECK, NOISE);
                Err(unit::UNIT_CHECK)
            }
            Err(e) => Err(self.equipment(e) & !END),
        }
    }

    fn read(&mut self, backward: bool, data: &mut dyn DataTransfer) -> u8 {
        self.backward = backward;
        match self.read_block(backward) {
            Ok(Block::Data(mut bytes)) => {
                self.elapsed = timing::block(self.density, bytes.len());
                if backward {
                    bytes.reverse();
                }
                data.store(&bytes);
                END
            }
            // A tape mark: unit exception, nothing transferred.
            Ok(Block::TapeMark) => {
                self.elapsed = timing::block(self.density, 0);
                END | unit::UNIT_EXCEPTION
            }
            Err(status) => END | status,
        }
    }

    fn write(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = data.fetch_up_to(&mut buf);
            bytes.extend_from_slice(&buf[..n]);
            if n < buf.len() {
                break;
            }
        }
        self.backward = false;
        self.elapsed = timing::block(self.density, bytes.len());
        let tape = self.tape.as_mut().unwrap();
        if let Err(e) = tape.write(&Block::Data(bytes)) {
            return self.equipment(e);
        }
        if self.tape_indicate() {
            END | unit::UNIT_EXCEPTION
        } else {
            END
        }
    }

    /// Forward Space Block, Backspace Block: one block; a tape mark gives
    /// unit exception.
    fn space_block(&mut self, backward: bool) -> u8 {
        self.backward = backward;
        match self.read_block(backward) {
            Ok(Block::Data(bytes)) => self.motion(timing::block(self.density, bytes.len()), 0),
            Ok(Block::TapeMark) => {
                self.motion(timing::block(self.density, 0), unit::UNIT_EXCEPTION)
            }
            Err(status) => self.motion(timing::block(self.density, 0), status & !END),
        }
    }

    /// Forward Space File, Backspace File: up to and over a tape mark,
    /// without unit exception; Backspace File stops on the load-point side
    /// of the tape mark.
    fn space_file(&mut self, backward: bool) -> u8 {
        self.backward = backward;
        let mut time = 0;
        loop {
            match self.read_block(backward) {
                Ok(Block::Data(bytes)) => time += timing::block(self.density, bytes.len()),
                Ok(Block::TapeMark) => {
                    time += timing::block(self.density, 0);
                    return self.motion(time, 0);
                }
                Err(status) => return self.motion(time, status & !END),
            }
        }
    }

    /// Write Tape Mark, Erase Gap, Data Security Erase.
    fn write_motion(&mut self, command: u8) -> u8 {
        self.backward = false;
        let tape = self.tape.as_mut().unwrap();
        let (result, time) = match command {
            0x1F => (tape.write(&Block::TapeMark), timing::block(self.density, 0)),
            // Erasing: what follows on the tape is lost.
            0x17 => (tape.erase(), timing::block(self.density, 0)),
            _ => (tape.erase(), timing::rewind(1)),
        };
        if let Err(e) = result {
            return self.equipment(e);
        }
        // Past the end-of-tape marker: unit exception, but not for Data
        // Security Erase ([0021] p. 38).
        let status = if command != 0x97 && self.tape_indicate() {
            unit::UNIT_EXCEPTION
        } else {
            0
        };
        self.motion(time, status)
    }
}

impl<F: Medium + Send> Drive<F> for Tape<F> {
    fn mounted(&self) -> bool {
        self.tape.is_some()
    }

    fn mount(&mut self, tape: TapeImage<F>, file_protected: bool) {
        Tape::mount(self, tape, file_protected);
    }

    fn unload(&mut self) -> Option<TapeImage<F>> {
        Tape::unload(self)
    }
}

impl<F: Medium + Send> Tape<F> {
    /// A command of the drive's program, whichever interface it came from.
    fn command(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.elapsed = 0;
        let after_erase_gap = std::mem::take(&mut self.after_erase_gap);
        // Sense and No-op keep the sense bytes ([0021] p. 39).
        if !matches!(command, 0x04 | 0x03) {
            self.sense = [0; 24];
        }
        if command == 0x04 {
            data.store(&self.sense_bytes());
            self.sense = [0; 24];
            return END;
        }
        // Not ready: intervention required, and device end when ready.
        if self.tape.is_none() {
            self.primed = true;
            self.check(INTERVENTION_REQUIRED, 0);
            return unit::UNIT_CHECK;
        }
        let writes = matches!(command, 0x01 | 0x17 | 0x1F | 0x97);
        if writes && self.file_protected {
            return self.reject();
        }
        match command {
            0x01 => self.write(data),
            0x02 => self.read(false, data),
            0x0C => self.read(true, data),
            0x03 => END,
            // Mode Set 1 (seven tracks) without the seven-track feature: a
            // no-op that resets the sense bytes ([0021] p. 22).
            0x13 | 0x23 | 0x2B | 0x33 | 0x3B | 0x53 | 0x63 | 0x6B | 0x73 | 0x7B | 0x93 | 0xA3
            | 0xAB | 0xB3 | 0xBB => END,
            // Mode Set 2: the density for writing; 800 BPI (X'CB') is not a
            // density of the model 8, so it is rejected.
            0xD3 | 0xC3 => {
                self.density = if command == 0xD3 {
                    Density::Gcr6250
                } else {
                    Density::Pe1600
                };
                END
            }
            // Rewind: device end at the load point.
            0x07 => {
                let tape = self.tape.as_mut().unwrap();
                let inches = tape.offset() / 6250 + tape.block_number() * 3 / 10;
                tape.rewind();
                self.backward = false;
                self.motion(timing::rewind(inches), 0)
            }
            // Rewind Unload: later device end, control unit end and unit
            // check (the unload complete); the unit is not ready. "Device
            // End is signaled again when the operator reloads tape" and
            // the unit goes to ready ([0021] p. 25): MVS sends nothing
            // more to it, asks for the next tape and waits for that.
            0x0F => {
                let tape = self.tape.take().unwrap();
                let inches = tape.offset() / 6250 + tape.block_number() * 3 / 10;
                if let Some(unloads) = &self.unloads {
                    unloads.tell(tape);
                }
                self.backward = false;
                self.primed = true;
                self.check(INTERVENTION_REQUIRED, 0);
                self.later = Some((
                    timing::rewind(inches) + 6 * 1000 * MILLISECOND,
                    unit::DEVICE_END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK,
                ));
                unit::CHANNEL_END
            }
            0x17 => {
                self.after_erase_gap = true;
                self.write_motion(command)
            }
            0x1F => self.write_motion(command),
            // Data Security Erase: only right after Erase Gap.
            0x97 if after_erase_gap => self.write_motion(command),
            0x27 => self.space_block(true),
            0x37 => self.space_block(false),
            0x2F => self.space_file(true),
            0x3F => self.space_file(false),
            _ => self.reject(),
        }
    }
}

impl<F: Medium + Send> Device for Tape<F> {
    /// A drive no other interface reaches runs the command as before
    /// D216: no other interface can hold it.
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if !self.holders.shared() {
            return self.command(command, data);
        }
        self.execute_from(LOCAL, command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    fn elapsed(&mut self) -> u64 {
        std::mem::take(&mut self.elapsed)
    }

    fn chain_end(&mut self) {
        if !self.holders.shared() {
            self.after_erase_gap = false;
            return;
        }
        self.chain_end_from(LOCAL);
    }

    /// Device end when the unit becomes ready after a program found it not
    /// ready or unloaded it ([0021] pp. 25, 37, 41), at the drive's own
    /// channel path whichever interface's command found it so (N120); and
    /// the device end owed to that path, presented busy while another interface held the drive
    /// (D216 Q2).
    fn status(&mut self) -> Option<u8> {
        if self.primed && self.tape.is_some() {
            self.primed = false;
            return Some(unit::DEVICE_END);
        }
        let owed = if self.holders.shared() {
            self.owed_from(LOCAL)
        } else {
            0
        };
        (owed != 0).then_some(owed)
    }

    /// A system reset of the drive's own channel path: its program, and
    /// the sense bytes of its unit check (D216 Q5).
    fn reset(&mut self) {
        self.reset_from(LOCAL);
    }

    fn busy_elsewhere(&mut self) -> u8 {
        if self.holders.shared() {
            self.busy_from(LOCAL)
        } else {
            0
        }
    }

    /// The drive takes D211's interfaces (D216 Q1); which drives are given
    /// more than one is the configuration's to say: a 3420 on a 3803.
    fn paths(&mut self) -> Option<&mut dyn Paths> {
        Some(self)
    }
}

impl<F: Medium + Send> Paths for Tape<F> {
    /// While another interface holds the drive, busy alone and a device
    /// end owed ([0021] pp. 40-41: after busy, device end "when the TU is
    /// ready"). Otherwise the command runs for `interface`, which then
    /// holds the drive until its program ends; a unit check holds it until
    /// the interface's next command but a No-op ([0021] p. 28, the
    /// contingent connection of the Two-Channel Switch; D216 Q2).
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if self.holders.contingent == Some(interface) && command != 0x03 {
            self.holders.contingent = None;
        }
        if self.holders.busy_to(interface) {
            return unit::BUSY;
        }
        self.holders.allegiance = Some(interface);
        let status = self.command(command, data);
        if status & unit::UNIT_CHECK != 0 {
            self.holders.contingent = Some(interface);
        }
        status
    }

    fn chain_end_from(&mut self, interface: Interface) {
        if self.holders.allegiance == Some(interface) {
            self.after_erase_gap = false;
            self.holders.allegiance = None;
        }
        self.holders.release();
    }

    /// A tape's writes go to its image as they are made.
    fn commit_from(&mut self, _interface: Interface) -> Option<u8> {
        None
    }

    fn commit_later_from(&mut self, _interface: Interface) -> bool {
        false
    }

    fn busy_from(&mut self, interface: Interface) -> u8 {
        if self.holders.busy_to(interface) {
            unit::BUSY
        } else {
            0
        }
    }

    /// A system reset of an interface ends its program and the sense bytes
    /// of its unit check, and nothing of another's (D216 Q5). A drive on
    /// one path keeps its sense bytes over the reset, as before D216.
    fn reset_from(&mut self, interface: Interface) -> bool {
        if self
            .holders
            .allegiance
            .is_none_or(|holder| holder == interface)
        {
            self.later = None;
            self.after_erase_gap = false;
            self.holders.allegiance = None;
        }
        if self.holders.shared() && self.holders.contingent == Some(interface) {
            self.sense = [0; 24];
        }
        // The device end of a mount before the reset is a status of the
        // drive's own path, and cleared with it; one of a mount to come is
        // still given.
        if interface == LOCAL && self.tape.is_some() {
            self.primed = false;
        }
        let reserved = self.holders.reset(interface);
        self.holders.release();
        reserved
    }

    fn owed_from(&mut self, interface: Interface) -> u8 {
        if self.holders.take_due(interface) {
            unit::DEVICE_END
        } else {
            0
        }
    }

    fn on_due(&mut self, due: Due) {
        self.holders.on_due(due);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Start, initial_program_load, start};
    use ferrite_mem::MainStorage;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    type Drive = Tape<Cursor<Vec<u8>>>;

    const CC: u8 = Ccw::CC;
    const SLI: u8 = Ccw::SLI;

    fn drive() -> Drive {
        Tape::new(Some(TapeImage::open(Cursor::new(Vec::new()))), false)
    }

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    fn run(d: &mut Drive, ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        (start(&mem, 0x100, d), mem)
    }

    /// The status of a program: unit status of its ending and of the
    /// device end that followed, if any; channel status; residual count.
    fn status(s: Start) -> (u8, u8, u16) {
        match s {
            Start::Completed(c) => (
                c.unit | c.deferred.map_or(0, |(_, u)| u),
                c.channel,
                c.count,
            ),
            Start::Immediate { unit, deferred, .. } => {
                (unit | deferred.map_or(0, |(_, u)| u), 0, 0)
            }
            Start::Rejected { unit, channel } => (unit, channel, 0),
            Start::Waiting(w) => panic!("a tape does not wait: {w:?}"),
            Start::Owed(c) => panic!("a tape leaves no commit for later: {c:?}"),
        }
    }

    fn sense(d: &mut Drive) -> [u8; 24] {
        let (_, mem) = run(d, &[ccw(0x04, 0x3000, 0, 24)], &[]);
        let mut s = [0u8; 24];
        mem.read(0x3000, &mut s).unwrap();
        s
    }

    /// Writes "A" x 80, a tape mark, "B" x 10, and rewinds.
    fn write_file(d: &mut Drive) {
        let (s, _) = run(
            d,
            &[
                ccw(0x01, 0x2000, CC, 80),
                ccw(0x1F, 0, CC, 1),
                ccw(0x01, 0x2100, CC, 10),
                ccw(0x07, 0, 0, 1),
            ],
            &[(0x2000, &[0xC1; 80]), (0x2100, &[0xC2; 10])],
        );
        assert_eq!(status(s), (END, 0, 1));
    }

    #[test]
    fn writes_reads_and_spaces() {
        let mut d = drive();
        write_file(&mut d);
        assert!(d.tape().unwrap().at_load_point());
        // Read 80; the tape mark: unit exception, the count untouched,
        // incorrect length without SLI.
        let (s, mem) = run(&mut d, &[ccw(0x02, 0x3000, 0, 80)], &[]);
        assert_eq!(status(s), (END, 0, 0));
        assert_eq!(mem.read_u8(0x304F).unwrap(), 0xC1);
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, 0, 80)], &[]);
        assert_eq!(
            status(s),
            (
                END | unit::UNIT_EXCEPTION,
                ferrite_ccw::channel::INCORRECT_LENGTH,
                80
            )
        );
        // A short block with SLI; then no more data: data check, noise.
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 20)], &[]);
        assert_eq!(status(s), (END, 0, 10));
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 20)], &[]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[..2], [DATA_CHECK, NOISE | STATUS_A]);
        // Read Backward: the block ends at the data address.
        let (s, mem) = run(&mut d, &[ccw(0x0C, 0x3013, SLI, 20)], &[]);
        assert_eq!(status(s), (END, 0, 10));
        assert_eq!(mem.read_u8(0x300A).unwrap(), 0xC2);
        assert_eq!(mem.read_u8(0x3009).unwrap(), 0);
        assert_eq!(sense(&mut d)[3] & BACKWARD, BACKWARD);
        // Backspace Block over the tape mark: unit exception with device
        // end; Backspace File to the load point: unit check there. Each
        // with control-unit end, the channel end having come first (D217
        // Q3; [0021] p. 37).
        const CUE: u8 = unit::CONTROL_UNIT_END;
        let (s, _) = run(&mut d, &[ccw(0x27, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_EXCEPTION, 0, 0));
        let (s, _) = run(&mut d, &[ccw(0x2F, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_CHECK, 0, 0));
        assert_eq!(sense(&mut d)[..2], [0, STATUS_A | LOAD_POINT]);
        // Forward Space File: over the tape mark, without unit exception.
        let (s, _) = run(&mut d, &[ccw(0x3F, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END, 0, 0));
        let (_, mem) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 20)], &[]);
        assert_eq!(mem.read_u8(0x3000).unwrap(), 0xC2);
    }

    /// A motion command's later device end brings control unit end when
    /// unit check or unit exception comes with it; a Write past the
    /// end-of-tape marker ends at once, with channel end, and without it
    /// (D217 Q3; [0021] p. 37).
    #[test]
    fn control_unit_end_with_a_motions_exception() {
        const CUE: u8 = unit::CONTROL_UNIT_END;
        let mut d = drive();
        write_file(&mut d);
        // Forward Space Block over the first block, then over the tape
        // mark: unit exception with control unit end.
        let (s, _) = run(&mut d, &[ccw(0x37, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END, 0, 0));
        let (s, _) = run(&mut d, &[ccw(0x37, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_EXCEPTION, 0, 0));
        // Over the last block, then past the recorded data: unit check
        // (data check) with control unit end.
        let (s, _) = run(&mut d, &[ccw(0x37, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END, 0, 0));
        let (s, _) = run(&mut d, &[ccw(0x37, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_CHECK, 0, 0));
        assert_eq!(sense(&mut d)[0], DATA_CHECK);
        // Past the end-of-tape marker: Write Tape Mark and Erase Gap end
        // with unit exception and control unit end; a Write ends with unit
        // exception alone, chained or not.
        d.set_end_of_tape(Some(50));
        let (s, _) = run(&mut d, &[ccw(0x1F, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_EXCEPTION, 0, 0));
        let (s, _) = run(&mut d, &[ccw(0x17, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END | CUE | unit::UNIT_EXCEPTION, 0, 0));
        let (s, _) = run(&mut d, &[ccw(0x01, 0x2000, 0, 80)], &[]);
        assert_eq!(status(s), (END | unit::UNIT_EXCEPTION, 0, 0));
        let (s, _) = run(
            &mut d,
            &[ccw(0x01, 0x2000, CC, 80), ccw(0x1F, 0, 0, 1)],
            &[],
        );
        assert_eq!(status(s), (END | unit::UNIT_EXCEPTION, 0, 0));
    }

    /// A tape mounted after a Rewind Unload gives device end, with no
    /// command between the two; the operator's own unmount and mount of a
    /// unit no program asked for give none.
    #[test]
    fn a_mount_after_an_unload_gives_device_end() {
        let blank = || TapeImage::open(Cursor::new(Vec::new()));
        let mut d = drive();
        assert!(d.unload().is_some());
        d.mount(blank(), false);
        assert_eq!(d.status(), None);
        let (s, _) = run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert_eq!(status(s).0, END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[0], INTERVENTION_REQUIRED);
        assert_eq!(d.status(), None);
        d.mount(blank(), false);
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        assert_eq!(d.status(), None);
        // A system reset clears the device end of a mount before it, not
        // the one of a mount after it.
        for mounted_first in [true, false] {
            run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
            if mounted_first {
                d.mount(blank(), false);
                d.reset();
                assert_eq!(d.status(), None);
            } else {
                d.reset();
                d.mount(blank(), false);
                assert_eq!(d.status(), Some(unit::DEVICE_END));
            }
        }
    }

    /// A program's Rewind Unload is told to the operator once, with the
    /// image's name; the operator's own unload and a Rewind Unload of an
    /// empty drive are not.
    #[test]
    fn a_rewind_unload_is_told() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&told);
        let mut d = drive().with_unloads(Unloads::new(move |name| {
            to.lock().unwrap().push(name.to_owned());
        }));
        assert!(d.unload().is_some());
        run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert!(told.lock().unwrap().is_empty());
        let named = TapeImage::open(Cursor::new(Vec::new())).named("a.aws".into());
        d.mount(named, false);
        run(&mut d, &[ccw(0x07, 0, 0, 1)], &[]);
        assert!(told.lock().unwrap().is_empty());
        run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert!(d.tape().is_none());
        assert_eq!(*told.lock().unwrap(), ["a.aws"]);
    }

    #[test]
    fn protection_readiness_and_erase() {
        // Without a write-enable ring: command reject for a write.
        let mut d = Tape::new(Some(TapeImage::open(Cursor::new(Vec::new()))), true);
        let (s, _) = run(&mut d, &[ccw(0x1F, 0, 0, 1)], &[]);
        assert_eq!(status(s), (unit::UNIT_CHECK, 0, 0));
        assert_eq!(
            sense(&mut d)[..2],
            [COMMAND_REJECT, STATUS_A | LOAD_POINT | FILE_PROTECT]
        );
        // Data Security Erase only right after Erase Gap.
        let mut d = drive();
        let (s, _) = run(&mut d, &[ccw(0x97, 0, 0, 1)], &[]);
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        let (s, _) = run(&mut d, &[ccw(0x17, 0, CC, 1), ccw(0x97, 0, 0, 1)], &[]);
        assert_eq!(status(s), (END, 0, 1));
        // Rewind Unload: device end, control unit end and unit check
        // later; then not ready, and device end once a tape is mounted.
        let (s, _) = run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert_eq!(status(s).0, END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK);
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 20)], &[]);
        assert_eq!(status(s), (unit::UNIT_CHECK, 0, 0));
        assert_eq!(
            sense(&mut d)[..2],
            [INTERVENTION_REQUIRED, STATUS_B | FILE_PROTECT]
        );
        assert_eq!(d.status(), None);
        d.mount(TapeImage::open(Cursor::new(Vec::new())), false);
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        assert_eq!(d.status(), None);
        // Past the end-of-tape marker: unit exception on writes.
        d.set_end_of_tape(Some(50));
        let (s, _) = run(
            &mut d,
            &[ccw(0x01, 0x2000, CC, 80), ccw(0x1F, 0, 0, 1)],
            &[],
        );
        assert_eq!(status(s), (END | unit::UNIT_EXCEPTION, 0, 0));
        assert_eq!(sense(&mut d)[4] & TAPE_INDICATE, TAPE_INDICATE);
        // Sense ID is not a command of the 3803.
        let (s, _) = run(&mut d, &[ccw(0xE4, 0x3000, 0, 7)], &[]);
        assert_eq!(status(s), (unit::UNIT_CHECK, 0, 0));
    }

    #[test]
    fn initial_program_load_from_the_current_position() {
        let mut d = drive();
        // The first block: a PSW and a CCW that reads the second block to
        // X'2000'.
        let mut first = vec![0, 0, 0, 0, 0, 0, 0x20, 0];
        first.extend_from_slice(&ccw(0x02, 0x2000, SLI, 100));
        first.extend_from_slice(&[0; 8]);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x01, 0x2000, CC, 24),
                ccw(0x01, 0x2100, CC, 4),
                ccw(0x07, 0, 0, 1),
            ],
            &[(0x2000, &first), (0x2100, &[0x82, 0, 0, 0])],
        );
        assert_eq!(status(s).0, END);
        let mem = MainStorage::new(64 * 1024);
        match initial_program_load(&mem, &mut d) {
            Start::Completed(c) => assert_eq!((c.unit, c.channel), (END, 0)),
            other => panic!("{other:?}"),
        }
        assert_eq!(mem.read_u64(0).unwrap(), 0x2000);
        assert_eq!(mem.read_u32(0x2000).unwrap(), 0x8200_0000);
        // A tape mark first: unit exception, the IPL fails.
        let mut d = drive();
        run(&mut d, &[ccw(0x1F, 0, CC, 1), ccw(0x07, 0, 0, 1)], &[]);
        match initial_program_load(&MainStorage::new(64 * 1024), &mut d) {
            Start::Completed(c) => assert_eq!(c.unit, END | unit::UNIT_EXCEPTION),
            other => panic!("{other:?}"),
        }
    }

    /// Bytes to fetch, for a command executed directly.
    struct Bytes(Vec<u8>);

    impl DataTransfer for Bytes {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            n
        }

        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
    }

    /// The drive through one of its interfaces.
    struct On<'a>(&'a mut Drive, Interface);

    impl Device for On<'_> {
        fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
            self.0.execute_from(self.1, command, data)
        }

        fn deferred(&mut self) -> Option<(u64, u8)> {
            self.0.deferred()
        }

        fn elapsed(&mut self) -> u64 {
            self.0.elapsed()
        }
    }

    /// One command through `interface`, its program ended: its status.
    fn one(d: &mut Drive, interface: Interface, command: u8) -> u8 {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccw(command, 0x3000, SLI, 24)).unwrap();
        let s = start(&mem, 0x100, &mut On(d, interface));
        d.chain_end_from(interface);
        status(s).0
    }

    /// The sense bytes through `interface`.
    fn sense_on(d: &mut Drive, interface: Interface) -> [u8; 24] {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccw(0x04, 0x3000, 0, 24)).unwrap();
        start(&mem, 0x100, &mut On(d, interface));
        d.chain_end_from(interface);
        let mut s = [0u8; 24];
        mem.read(0x3000, &mut s).unwrap();
        s
    }

    /// The 3420 on a 3803 with the Two-Channel Switch, reached through two
    /// channels (D216 Q1 to Q3, Q5; [0021] pp. 15-16, 23-24, 28, 40-41,
    /// 48): sense byte 17 shows the feature; Sense Reserve and Sense
    /// Release are still rejected; a program of one path holds the drive
    /// between its commands, a unit check until that path's next command
    /// but a No-op; the other is busy alone, owed a device end, told when
    /// it is due; a reset of one path ends its program and its unit
    /// check's sense bytes, nothing of the other's.
    #[test]
    fn a_3420_on_two_channels() {
        let told: std::sync::Arc<std::sync::Mutex<Vec<Interface>>> = Default::default();
        let to = std::sync::Arc::clone(&told);
        let mut d = drive().with_two_channel_switch();
        assert!(!d.holders.shared());
        d.on_due(std::sync::Arc::new(move |i| to.lock().unwrap().push(i)));
        const B: Interface = ferrite_ccw::PATHS;
        assert_eq!(sense_on(&mut d, LOCAL)[17], TWO_CHANNEL_SWITCH);
        assert_eq!(sense(&mut drive())[17], 0);
        for command in [0xF4, 0xD4] {
            assert_eq!(one(&mut d, B, command), unit::UNIT_CHECK);
            assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        }
        // B's program between its commands.
        assert_eq!(d.execute_from(B, 0x03, &mut Bytes(vec![])), END);
        assert_eq!(one(&mut d, LOCAL, 0x03), unit::BUSY);
        assert_eq!(d.busy_elsewhere(), unit::BUSY);
        assert!(told.lock().unwrap().is_empty());
        d.chain_end_from(B);
        assert_eq!(*told.lock().unwrap(), [LOCAL]);
        assert_eq!(Device::status(&mut d), Some(unit::DEVICE_END));
        assert_eq!(Device::status(&mut d), None);
        assert_eq!(d.busy_elsewhere(), 0);
        // B's unit check holds the drive past a No-op, to B's Sense.
        told.lock().unwrap().clear();
        assert_eq!(one(&mut d, B, 0xF4), unit::UNIT_CHECK);
        assert_eq!(one(&mut d, LOCAL, 0x04), unit::BUSY);
        assert_eq!(one(&mut d, B, 0x03), END);
        assert_eq!(one(&mut d, LOCAL, 0x03), unit::BUSY);
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        assert_eq!(*told.lock().unwrap(), [LOCAL]);
        assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END);
        // LOCAL's motion: busy to B until LOCAL's program ends.
        assert_eq!(
            d.execute_from(LOCAL, 0x07, &mut Bytes(vec![])),
            unit::CHANNEL_END
        );
        assert!(d.deferred().is_some());
        assert_eq!(one(&mut d, B, 0x03), unit::BUSY);
        assert_eq!(d.busy_from(B), unit::BUSY);
        // A reset of B: B's unit check's sense bytes go; LOCAL's program
        // stays, and B is still owed its device end.
        assert!(!d.reset_from(B));
        assert_eq!(one(&mut d, B, 0x03), unit::BUSY);
        d.chain_end_from(LOCAL);
        assert_eq!(d.owed_from(B), unit::DEVICE_END);
        assert_eq!(one(&mut d, B, 0xF4), unit::UNIT_CHECK);
        assert!(!d.reset_from(B));
        assert_eq!(sense_on(&mut d, LOCAL)[0], 0);
        // LOCAL's reset ends LOCAL's program.
        assert_eq!(d.execute_from(LOCAL, 0x03, &mut Bytes(vec![])), END);
        d.reset();
        assert_eq!(one(&mut d, B, 0x03), END);
    }

    /// A drive on one channel keeps its sense bytes over a system reset,
    /// as before D216 (Q5 is for a drive of several interfaces).
    #[test]
    fn one_channel_keeps_its_sense_over_a_reset() {
        let mut d = drive();
        let (s, _) = run(&mut d, &[ccw(0xF4, 0x3000, SLI, 24)], &[]);
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        d.reset();
        assert_eq!(sense(&mut d)[0], COMMAND_REJECT);
    }
}
