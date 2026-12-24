//! The 3270 terminal without I/O (D128 step 5): what the CPC's displays
//! and the HMC's terminal share, so that both read the 3270 data stream
//! with one implementation.
//!
//! - [`telnet`]: the Telnet protocol, bytes in and events out.
//! - [`client`]: the client's side of a session: the negotiation of
//!   TN3270E or TN3270, and the records.
//! - [`tn3270e`]: the TN3270E subnegotiation codes and the framing of a
//!   3270 record.
//! - [`ds3270`]: the 3270 data stream on the buffer of a display.
//! - [`terminal`]: a console's 3270 terminal (the HMC's window's until
//!   D250): the program's records, the query replies, the keyboard, the
//!   OIA and what is drawn.
//! - [`replay`]: streams of records replayed on a display, and its
//!   answers: the pins of the CPC's displays.
//!
//! `crates/host` (the TN3270 server) and `crates/devices` (the display)
//! re-export these under their old paths.

pub mod client;
pub mod ds3270;
pub mod replay;
pub mod telnet;
pub mod terminal;
pub mod tn3270e;
