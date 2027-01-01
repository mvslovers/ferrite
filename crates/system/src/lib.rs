//! Hardware templates and systems (D247), the recipes of D234 split in
//! two, and the new CPCs made of them.
//!
//! - A **template** ([`Template`]) is a CPC without a system: its
//!   `template.toml` (name, title, description, architecture), `cpc.toml`,
//!   the IOCP source of each IOCDS slot, `emio.toml` for the devices that
//!   carry no medium (consoles, displays, readers, printers, punches,
//!   lines), and a README. Its DASD devices are in the IOCDS and not
//!   attached until a system puts its volumes on them.
//! - A **system** ([`System`]) is a release's volumes by name, size and
//!   SHA-256, what the system needs of the hardware (`[requires]`: the
//!   architecture, the CPUs, the storage, the facilities; `[wants]`), the
//!   devices of its generation (`volume` and `device`), the template it
//!   was accepted on, the image's name offered by default, and its own
//!   files: a README, its load profiles and scripts. No byte of the
//!   release is in it; the user gets the release from its publisher.
//!
//! [`catalogue`] finds them: built into the binary (the ones its gate
//! tested), in `$FERRITE_HOME/templates/` and `$FERRITE_HOME/systems/`,
//! by a path, and in a release directory that carries its own
//! `ferrite-system.toml` (Q7). [`check`] checks a system against a CPC's
//! hardware (Q3), [`compose`] writes a template's files with a system's
//! volumes on it as its image, and [`place`] makes the CPC directory: the
//! system's release files checked and placed as read-only bases of the
//! shared media library, then the CPC written by `ferrite_se::create`
//! (D234 N1). [`image`] puts a system on a CPC that is there, as its
//! image, and takes it off again (Q4, Q6). [`storage`] reads the storage
//! roots of `ferrite.toml` (Q6; D251 M3), which both follow, and
//! [`fetch`] downloads a release from its publisher at the user's word
//! (Q8).
//!
//! The command line (`ferrite cpc new`, `ferrite image`, `ferrite
//! templates`, `ferrite systems`) and later the Support Element (D247
//! step 5) share it (H1).

pub mod catalogue;
pub mod check;
pub mod compose;
pub mod fetch;
pub mod files;
pub mod image;
pub mod name;
pub mod place;
pub mod ports;
pub mod space;
pub mod stamp;
pub mod storage;
pub mod system;
pub mod template;

pub use catalogue::Source;
pub use ferrite_se_api::places;
pub use system::System;
pub use template::Template;

#[cfg(test)]
#[path = "../../host/src/free_port.rs"]
mod free_port;
#[cfg(test)]
mod tests;
