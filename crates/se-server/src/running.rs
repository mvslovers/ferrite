//! That the SE runs, for the user's programs on this host (D251 M2, Q4):
//! the lock on `run/se.lock` of its CPC directory, taken before anything
//! else at its start and held to its end, and its record in the user's
//! directory of them ([`ferrite_se_api::record`]).
//!
//! The lock also keeps a second SE from the CPC directory, which would
//! make a new token under the first one's clients, or write its port over
//! the first one's. Where the directory's file system has no locks, or
//! `run/se.lock` cannot be made, the SE starts without a record, since a
//! client could not see whether it runs (FE0844I).

use std::fs::File;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ferrite_control::{Message, Severity};
use ferrite_media::lock::{self, Lock, LockError};
use ferrite_se_api::record::{self, Record};

use crate::{host, number};

/// An SE that runs: its lock, which the system releases at the process's
/// end, and its record, until [`Running::end`]; one that stays, as after a
/// kill, tells nothing without the lock.
#[derive(Debug, Default)]
pub struct Running(Mutex<Held>);

#[derive(Debug, Default)]
struct Held {
    lock: Option<File>,
    /// Its address's file and its record.
    written: Vec<PathBuf>,
}

impl Running {
    /// Takes the lock of the CPC directory `dir`: FE0843E where another SE
    /// holds it, after the tries of a second, in which a client's look or
    /// a process being started may hold it; and FE0844I where there is no
    /// lock to take. Then it removes the address that an SE killed before
    /// left, first of all, as with the lock held a client would take what
    /// has the port by now for the SE; where the address stays, the lock is
    /// released again (FE0844I).
    pub(crate) fn take(dir: &Path) -> Result<(Self, Option<Message>), Message> {
        let taken = record::open_lock(dir)
            .map_err(LockError::Io)
            .and_then(|file| lock::lock(&file, Lock::Exclusive).map(|()| file));
        if taken.is_ok()
            && let Err(e) = record::clear_address(dir)
        {
            return Ok((Self::default(), Some(unrecorded(&e))));
        }
        match taken {
            Ok(file) => Ok((
                Self(Mutex::new(Held {
                    lock: Some(file),
                    written: Vec::new(),
                })),
                None,
            )),
            Err(LockError::InUse) => Err(Message::new(
                number::RUNS_ALREADY,
                Severity::Error,
                format!(
                    "an SE runs for {} already: it holds {}",
                    dir.display(),
                    record::lock_file(dir).display()
                ),
            )),
            Err(LockError::Io(e)) => Ok((
                Self::default(),
                Some(unrecorded(&format!(
                    "{}: {e}",
                    record::lock_file(dir).display()
                ))),
            )),
        }
    }

    /// Says where the SE is reached, in its CPC directory `dir`, and records
    /// it in the user's directory of them, `records`; FE0844I where either
    /// cannot be written, or there is no such directory. Nothing without
    /// the lock.
    pub(crate) fn record(
        &self,
        dir: &Path,
        records: Option<&Path>,
        name: &str,
        address: SocketAddr,
        version: &str,
    ) -> Option<Message> {
        let mut held = self.held();
        held.lock.as_ref()?;
        let mut write = || {
            record::write_address(dir, address)?;
            held.written.push(record::address_file(dir));
            let records = records.ok_or_else(|| {
                io::Error::other("the user has no directory for its record (no home directory)")
            })?;
            let full = host::full(dir)?;
            let record = Record::of_this_process(name, &full, address, version)?;
            held.written.push(record.write(records)?);
            io::Result::Ok(())
        };
        write().err().map(|e| unrecorded(&e))
    }

    /// The SE ends: its address and its record are removed. The lock stays
    /// the process's to its end, so that what is removed is never that of
    /// the SE that starts next.
    pub fn end(&self) {
        for file in self.held().written.drain(..) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// [`Self::end`], and the lock released, as at the process's end: for
    /// a test that starts the SE again within its process.
    #[doc(hidden)]
    pub fn release(&self) {
        self.end();
        self.held().lock = None;
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// FE0844I: the user's programs do not find the SE by themselves, for
/// `why`.
fn unrecorded(why: &dyn std::fmt::Display) -> Message {
    Message::info(
        number::UNRECORDED,
        format!(
            "the SE is not recorded as running, and clients do not find it by its CPC's name: {why}"
        ),
    )
}
