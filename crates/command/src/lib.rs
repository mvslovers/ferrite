//! The operator's commands (D45), as `ferrite run` and the Support
//! Element give them: a command line is parsed and carried out by the
//! CPC's orders (D224) through [`console::Orders`], so that nothing here
//! needs the machine itself. `ferrite run` gives the orders to the CPC in
//! its process, the Support Element through the control connection to the
//! CPC's process; both run the same commands and scripts (D229).
//!
//! The CPC's side of each order, which needs the CPUs and storage, is
//! `ferrite`'s (`bin/ferrite/src/orders.rs`, `inspect.rs`, `compare.rs`).

pub mod compare;
pub mod console;
pub mod ended;
pub mod help;
pub mod inspect;
pub mod message;
pub mod rates;
pub mod script;
pub mod short;
pub mod wait;
