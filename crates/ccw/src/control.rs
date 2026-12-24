//! Control units at run time: the devices of a control unit behind one
//! lock.
//!
//! A control unit serves one of its devices at a time. Whoever works with
//! a device holds its control unit ([`ControlUnit::device`]) for as long:
//! the channel that runs a program on it, and what writes the changes of
//! its medium back. Two devices of different control units are worked
//! with at once; two of one control unit are not.
//!
//! The control unit is part of the I/O backend, the same for every
//! architecture: an S/370 channel and a subchannel of the channel
//! subsystem are frontends that refer to a device by its control unit and
//! its unit address there. What crosses this boundary are commands with
//! their data ([`Device::execute`]), so that a control unit with its
//! devices can leave the process one day.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::Device;

/// The devices of a control unit, by unit address.
type Devices = BTreeMap<u8, Box<dyn Device>>;

/// A control unit: its devices by unit address, behind its lock.
pub struct ControlUnit {
    number: Option<u16>,
    devices: Mutex<Devices>,
    /// A device of it is reached by another CPC, or is another CPC's
    /// (shared DASD, D135): only then do TEST I/O and HALT I/O ask the
    /// device whether another interface holds it.
    shared: AtomicBool,
}

impl ControlUnit {
    /// A control unit without devices: with its number in the I/O
    /// configuration (CUNUMBR), or none for the control unit of a device
    /// attached by itself.
    pub fn new(number: Option<u16>) -> Arc<Self> {
        Arc::new(Self {
            number,
            devices: Mutex::new(BTreeMap::new()),
            shared: AtomicBool::new(false),
        })
    }

    /// Marks it shared: a device of it is served to another CPC, or is a
    /// drive of another CPC (D135). Done at power-on reset, before the
    /// CPUs run.
    pub fn share(&self) {
        self.shared.store(true, Ordering::Release);
    }

    /// Whether it is shared ([`Self::share`]). A control unit that is not
    /// runs the path it had before D135: no question to its devices
    /// beyond the program's commands.
    #[inline]
    pub fn shared(&self) -> bool {
        self.shared.load(Ordering::Acquire)
    }

    /// Its number in the I/O configuration, if it has one.
    pub fn number(&self) -> Option<u16> {
        self.number
    }

    /// The devices, locked. A panic while they were locked leaves them as
    /// they were.
    fn lock(&self) -> MutexGuard<'_, Devices> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Attaches `device` at the unit address `unit`: the device that was
    /// there, if any.
    pub fn attach(&self, unit: u8, device: Box<dyn Device>) -> Option<Box<dyn Device>> {
        self.lock().insert(unit, device)
    }

    /// Detaches the device at the unit address `unit`: the device, if
    /// there was one.
    pub fn detach(&self, unit: u8) -> Option<Box<dyn Device>> {
        self.lock().remove(&unit)
    }

    /// The unit addresses of its devices, ascending.
    pub fn units(&self) -> Vec<u8> {
        self.lock().keys().copied().collect()
    }

    /// The device at the unit address `unit`, with the control unit held
    /// until the result is dropped; whoever else asks for a device of
    /// this control unit waits until then.
    ///
    /// # Panics
    ///
    /// If no device is attached there.
    pub fn device(&self, unit: u8) -> Held<'_> {
        self.find(unit)
            .unwrap_or_else(|| panic!("no device at unit address {unit:02X} of the control unit"))
    }

    /// The device at the unit address `unit` as [`Self::device`] gives
    /// it, or none if no device is attached there.
    pub fn find(&self, unit: u8) -> Option<Held<'_>> {
        let devices = self.lock();
        devices
            .contains_key(&unit)
            .then_some(Held { devices, unit })
    }
}

impl fmt::Debug for ControlUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlUnit")
            .field("number", &self.number)
            .field("units", &self.units())
            .finish()
    }
}

/// A device of a control unit, the control unit held for it
/// ([`ControlUnit::device`]).
pub struct Held<'a> {
    devices: MutexGuard<'a, Devices>,
    unit: u8,
}

impl Deref for Held<'_> {
    type Target = dyn Device;

    fn deref(&self) -> &Self::Target {
        self.devices
            .get(&self.unit)
            .expect("the device held")
            .as_ref()
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.devices
            .get_mut(&self.unit)
            .expect("the device held")
            .as_mut()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::loopback::Loopback;
    use crate::{DataTransfer, unit};

    /// A device that answers every command with its own unit status.
    struct Answers(u8);

    impl Device for Answers {
        fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
            self.0
        }
    }

    /// No data: a transfer that takes and gives nothing.
    struct Nothing;

    impl DataTransfer for Nothing {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, _: &[u8]) -> usize {
            0
        }
    }

    #[test]
    fn devices_by_their_unit_addresses() {
        let cu = ControlUnit::new(Some(0x011));
        assert_eq!(cu.number(), Some(0x011));
        assert!(cu.attach(0x51, Box::new(Answers(0x0C))).is_none());
        assert!(cu.attach(0x50, Box::new(Answers(0x02))).is_none());
        assert_eq!(cu.units(), [0x50, 0x51]);
        assert_eq!(cu.device(0x50).execute(0x03, &mut Nothing), 0x02);
        assert_eq!(cu.device(0x51).execute(0x03, &mut Nothing), 0x0C);
        // A device attached where one is replaces it.
        assert!(cu.attach(0x50, Box::new(Answers(0x0E))).is_some());
        assert_eq!(cu.device(0x50).execute(0x03, &mut Nothing), 0x0E);
        assert_eq!(cu.units(), [0x50, 0x51]);
        // Detached, it is gone, and the other stays.
        assert!(cu.detach(0x50).is_some());
        assert!(cu.detach(0x50).is_none());
        assert_eq!(cu.units(), [0x51]);
        assert_eq!(ControlUnit::new(None).number(), None);
    }

    #[test]
    #[should_panic(expected = "no device at unit address 52")]
    fn a_unit_address_without_a_device() {
        let cu = ControlUnit::new(None);
        cu.attach(0x50, Box::new(Loopback::new(80)));
        let _ = cu.device(0x52);
    }

    /// While one device of a control unit is held, another of the same
    /// control unit is waited for; a device of another control unit is
    /// not.
    #[test]
    fn a_control_unit_serves_one_device_at_a_time() {
        let cu = ControlUnit::new(Some(1));
        cu.attach(0, Box::new(Answers(unit::DEVICE_END)));
        cu.attach(1, Box::new(Answers(unit::CHANNEL_END)));
        let other = ControlUnit::new(Some(2));
        other.attach(0, Box::new(Answers(unit::BUSY)));
        let held = cu.device(0);
        // Another control unit is free.
        assert_eq!(other.device(0).execute(0x03, &mut Nothing), unit::BUSY);
        let (told, hears) = mpsc::channel();
        let same = Arc::clone(&cu);
        let waiter = std::thread::spawn(move || {
            let status = same.device(1).execute(0x03, &mut Nothing);
            told.send(status).unwrap();
        });
        assert!(hears.recv_timeout(Duration::from_millis(100)).is_err());
        drop(held);
        assert_eq!(
            hears.recv_timeout(Duration::from_secs(10)),
            Ok(unit::CHANNEL_END)
        );
        waiter.join().unwrap();
    }
}
