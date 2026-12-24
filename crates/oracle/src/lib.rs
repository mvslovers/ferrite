//! Differential testing against a reference implementation (the "oracle").
//!
//! The oracle is SDL Hercules with a small loadable module, the oracle shim,
//! that serves the protocol of [`protocol`]. This crate provides the wire
//! format and a blocking client; the lockstep harness that compares Ferrite
//! with the oracle builds on it.

pub mod client;
pub mod protocol;
pub mod record;

pub use client::{Client, ServerInfo, StepResult};
pub use protocol::{Arch, CpuState, ProtocolError, StopReason};
pub use record::{MISFIT, REPLAYED, Recorded};
