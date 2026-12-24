//! The Support Element of Ferrite: so far the IOCP compiler for System/370
//! configurations, the IOCDS of a slot and the IOCP's reports (D223), the
//! configuration files of a CPC directory, and the writer of a new CPC
//! directory, whole or not at all (D234 N1).

pub mod config;
pub mod create;
pub mod iocds;
pub mod iocp;
pub mod report;
