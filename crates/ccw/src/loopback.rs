//! A device for testing the channel: it keeps the record written last and
//! returns it on read. It is not a model of a real device.
//!
//! Commands: X'01' write a record, X'02' read it, X'0C' read it backward,
//! X'03' no operation (immediate), X'04' sense (one byte), X'07' a control
//! command that ends with status modifier, X'0A' read a line that the
//! test types ([`Loopback::line`]): it waits until there is one
//! ([`Device::waiting`]). Any other command is rejected with unit check
//! and the command-reject sense bit. With [`Loopback::device_end_after`]
//! set, write ends with channel end and presents device end that much
//! later.

use crate::{DataTransfer, Device, unit};

/// Sense byte 0, bit 0: command reject.
pub const COMMAND_REJECT: u8 = 0x80;

/// The test device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loopback {
    /// The record length the device transfers.
    pub length: usize,
    /// The record.
    pub record: Vec<u8>,
    /// Sense byte 0.
    pub sense: u8,
    /// The commands executed.
    pub commands: Vec<u8>,
    /// The delay of device end after a write, in TOD-clock units.
    pub device_end_after: Option<u64>,
    /// The line typed for X'0A', taken by the read.
    pub line: Option<Vec<u8>>,
    /// A read X'0A' waits for a line.
    pub waits: bool,
    /// The channel programs ended ([`Device::chain_end`]).
    pub chains: u32,
    /// The reads halted ([`Device::halt`]).
    pub halts: u32,
}

impl Loopback {
    /// A device with records of `length` bytes.
    pub fn new(length: usize) -> Self {
        Self {
            length,
            record: vec![0; length],
            ..Self::default()
        }
    }
}

impl Device for Loopback {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        self.commands.push(command);
        if command != 0x04 {
            self.sense = 0;
        }
        match command {
            0x01 => {
                let mut buf = vec![0; self.length];
                let n = data.fetch(&mut buf);
                buf.truncate(n);
                buf.resize(self.length, 0);
                self.record = buf;
                if self.device_end_after.is_some() {
                    unit::CHANNEL_END
                } else {
                    END
                }
            }
            0x02 => {
                data.store(&self.record);
                END
            }
            0x0C => {
                let reversed: Vec<u8> = self.record.iter().rev().copied().collect();
                data.store(&reversed);
                END
            }
            0x03 => END,
            0x04 => {
                data.store(&[self.sense]);
                self.sense = 0;
                END
            }
            0x07 => END | unit::STATUS_MODIFIER,
            0x0A => match self.line.take() {
                Some(line) => {
                    self.waits = false;
                    data.store(&line);
                    END
                }
                None => {
                    self.waits = true;
                    0
                }
            },
            _ => {
                self.sense = COMMAND_REJECT;
                unit::UNIT_CHECK
            }
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.device_end_after.map(|d| (d, unit::DEVICE_END))
    }

    fn chain_end(&mut self) {
        self.chains += 1;
    }

    fn waiting(&mut self) -> bool {
        self.waits && self.line.is_none()
    }

    fn halt(&mut self) -> u8 {
        self.waits = false;
        self.halts += 1;
        unit::CHANNEL_END | unit::DEVICE_END
    }

    fn reset(&mut self) {
        self.sense = 0;
        self.waits = false;
    }
}
