//! Device models of Ferrite. Each implements [`ferrite_ccw::Device`]; the
//! CCW engine handles chaining and storage, the device its commands,
//! status and sense.
//!
//! So far: the 3215 console printer-keyboard, the 3505 card reader, the 2540 punch and the 1403 printer on
//! the 2821 control unit, the 3525 card punch, the 3211 printer on the
//! 3811, the 3203 printer, the 2314 disk storage on its storage control, the 3330 disk
//! storage on the 3830 storage control, the 3350 and
//! 3380 on the 3880, the 3380 and 3390 on the 3990, the 3420 tape unit on
//! the 3803, the 3480 tape subsystem, the 3278 display on a local 3274 with the 3270 data
//! stream, the channel-to-channel adapter, and start/stop lines of the
//! 2703 transmission control. Times of the mechanical operations are in TOD-clock units (bit
//! 63) of virtual time.

pub mod console;
pub mod ctca;
pub mod ctce;
pub mod ctci;
pub mod ctct;
pub mod dasd;
pub mod display;
#[cfg(test)]
#[path = "../../host/src/free_port.rs"]
mod free_port;
pub use ferrite_tn3270::ds3270;
pub mod fba;
pub mod ibm2703;
pub mod ibm3480;
pub mod printer;
pub mod punch;
pub mod reader;
pub mod shared;
pub mod tape;

/// TOD-clock units per millisecond.
pub const MILLISECOND: u64 = 1000 << 12;
