//! System/370: PSW in BC and EC mode, DAT, prefixing, interruptions and the
//! S/370 channel I/O frontend.
//!
//! Behaviour is implemented from IBM System/370 Principles of Operation
//! (GA22-7000).
//!
//! See [`cpu`] for what is implemented.

mod acache;
pub mod alter;
mod asn;
mod assist_check;
mod assists;
pub mod compare;
mod control;
mod cpa;
pub mod cpu;
mod dat;
mod decimal;
mod diagnose;
pub mod display;
mod float;
mod general;
mod icache;
mod io;
mod lead;
mod linkage;
pub mod mp;
mod per;
pub mod psw;
mod signal_log;
pub mod stats;
pub mod stepped;
mod tcpip;
pub mod timer;
mod trace;
mod vma;
mod x370;

pub use alter::{AlterError, RegisterSet};
pub use cpu::{
    Cpu, DEFAULT_CPU_ID, NotInstalled, ProgramException, RateControl, Reset, RunState, Step,
};
pub use dat::extended_real_addressing;
pub use diagnose::{Answer, Diagnose8, MAX_RESPONSE, MAX_TEXT, NEW_LINE};
pub use ferrite_isa::{
    Facility, FacilitySet, FacilityState, Installed, S370_FACILITIES, S370_STANDARD_FACILITIES,
};
pub use io::{ChannelType, Io, IplError, WRITE_BACK_AGE};
pub use lead::Waits;
pub use mp::{Configuration, configuration};
pub use psw::Psw;
pub use stepped::Stepped;
pub use tcpip::{MAX_CONVERSATIONS, MAX_REQUEST, SocketCalls, Tcpip};
pub use timer::{HostClock, TodClock, TodState};

/// The facilities of an S/370 configuration (D56): the standard ones of
/// the facility catalogue (`ferrite-isa`, `catalog/s370-facilities.toml`),
/// changed by `changes`, the list `facilities` of `cpc.toml`.
pub fn facilities(changes: &[String]) -> Result<ferrite_isa::Installed, String> {
    facilities_of_model("", changes)
}

/// [`facilities`] of a configuration whose processor model is `model`, as
/// `cpc.toml` has it: a facility that every machine of the model had
/// cannot be removed.
pub fn facilities_of_model(
    model: &str,
    changes: &[String],
) -> Result<ferrite_isa::Installed, String> {
    ferrite_isa::facilities(S370_FACILITIES, model, changes)
}
