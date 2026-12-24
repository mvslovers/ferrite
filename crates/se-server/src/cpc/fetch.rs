//! The download of a system's release to the SE's host (D247 Q8, step
//! 5e): `fetchRelease`, and `addImage` with `fetch`, by the code of
//! `ferrite systems fetch` ([`ferrite_system::fetch`]).
//!
//! The SE fetches the release of a system built into ferrite and of no
//! other: a client chooses among the addresses that ferrite was built
//! with, and one that `$FERRITE_HOME/systems/` or a release directory
//! names stays the word of who works on the SE's host, also where that
//! system has a built-in one's name.
//!
//! The job's progress is the bytes fetched, told once a second. Its
//! cancel ends the fetch at once, and nothing is left of it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_se_api::{self as api, Problem, ProblemType};
use ferrite_system::catalogue::Source;
use ferrite_system::{System, fetch};

use super::message;
use super::put_on::Places;
use crate::jobs::{Origin, Outcome, Running};
use crate::{Se, failed, job_failed, no_space, problem};

/// How often a fetch tells its progress.
const EVERY: Duration = Duration::from_secs(1);

/// The fetches that run: the job of each system's.
#[derive(Debug, Default)]
pub(crate) struct Fetches(Mutex<BTreeMap<String, String>>);

impl Fetches {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The fetch of the release of `system` by the job `job`, noted until
    /// the value goes, where no other is.
    fn note(&self, system: &str, job: &str) -> Noted<'_> {
        self.lock()
            .entry(system.to_string())
            .or_insert_with(|| job.to_string());
        Noted {
            fetches: self,
            job: job.to_string(),
        }
    }
}

/// A fetch under way, noted in [`Fetches`].
struct Noted<'a> {
    fetches: &'a Fetches,
    job: String,
}

impl Drop for Noted<'_> {
    fn drop(&mut self) {
        self.fetches.lock().retain(|_, job| *job != self.job);
    }
}

/// Whether the SE fetches the release of `system`.
pub(super) fn fetchable(system: &System) -> bool {
    matches!(system.source, Source::BuiltIn) && fetch::fetchable(system)
}

impl Se {
    /// 409 `object-busy` while a job of the SE fetches the release of
    /// `system`.
    pub(super) fn not_fetching(&self, system: &System) -> Result<(), Problem> {
        let name = &system.manifest.system;
        self.unfetched(&self.fetches.lock(), name)
    }

    /// 507 `no-space` where the host has no room for the release of
    /// `system`, and with `bases`, their directory, for its bases with it.
    pub(super) fn room_to_fetch(
        &self,
        system: &System,
        places: &Places,
        bases: Option<&Path>,
    ) -> Result<(), Problem> {
        self.starter
            .fetch_room(system, &places.downloads(), bases)
            .map_err(no_space)
    }

    fn unfetched(&self, fetches: &BTreeMap<String, String>, name: &str) -> Result<(), Problem> {
        let Some(job) = fetches.get(name) else {
            return Ok(());
        };
        let mut p = problem(
            ProblemType::ObjectBusy,
            409,
            format!("the job {job} fetches the release of {name}: wait for its end"),
        );
        p.job = Some(job.clone());
        Err(p)
    }

    /// Fetches the release of the system `name` (`fetchRelease`): checked
    /// here, carried out by a job, which the CPC knows nothing of.
    pub(crate) fn fetch_release(
        self: &Arc<Self>,
        name: &str,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let system = self.system_named(name)?;
        let m = &system.manifest;
        if !fetchable(&system) {
            return Err(problem(
                ProblemType::WrongState,
                409,
                format!(
                    "the SE fetches the release of a system built into ferrite, and {name} is \
                     none: get {} from {} and unpack it on the SE's host{}",
                    m.archive,
                    m.page,
                    if fetch::fetchable(&system) {
                        format!(", or run `ferrite systems fetch {name}` there")
                    } else {
                        String::new()
                    }
                ),
            ));
        }
        let places = self.places()?;
        let downloads = places.downloads();
        let dir = fetch::release_dir(&system, &downloads);
        if std::fs::symlink_metadata(&dir).is_ok() {
            let there = fetch::Error::There(dir).to_string();
            return Err(problem(ProblemType::Exists, 409, there));
        }
        self.room_to_fetch(&system, &places, None)?;
        // Noted with the job's start, so that a second request finds it.
        let mut fetches = self.fetches.lock();
        self.unfetched(&fetches, name)?;
        let target = format!("{}/systems/{name}", api::V1);
        let (running, job) = self
            .jobs
            .start(&self.events, "fetchRelease", &target, origin, true);
        fetches.insert(name.to_string(), running.id.clone());
        drop(fetches);
        let se = Arc::clone(self);
        let id = running.id.clone();
        thread::Builder::new()
            .name("fetch-release".into())
            .spawn(move || {
                let mut said = Vec::new();
                let result = se.fetched(&running, &system, &downloads, &mut |m| {
                    said.push(m);
                });
                let outcome = match result {
                    Ok(_) => Outcome::Succeeded(said),
                    Err(fetch::Error::Cancelled) => Outcome::Cancelled(said),
                    Err(e) => {
                        let p = Problem {
                            title: Some("The release was not fetched".into()),
                            detail: Some(e.to_string()),
                            ..Problem::default()
                        };
                        Outcome::Failed(job_failed(p, &downloads), said)
                    }
                };
                se.jobs.end(&se.events, &running.id, outcome);
            })
            .map_err(|e| {
                drop(self.fetches.note(name, &id));
                let p = failed(format!("the job's thread: {e}"));
                let ended = Outcome::Failed(p.clone(), Vec::new());
                self.jobs.end(&self.events, &id, ended);
                p
            })?;
        Ok(job)
    }

    /// The release of `system` fetched into `downloads` for the job
    /// `running`: its directory. The job tells the progress, and its
    /// messages go to `said`.
    pub(super) fn fetched(
        &self,
        running: &Running,
        system: &System,
        downloads: &Path,
        said: &mut dyn FnMut(api::Message),
    ) -> Result<PathBuf, fetch::Error> {
        let _noted = self.fetches.note(&system.manifest.system, &running.id);
        let mut last: Option<Instant> = None;
        self.starter.fetch(
            system,
            downloads,
            &mut fetch::Caller {
                version: &self.version,
                cancelled: &|| running.cancelled(),
                progress: &mut |done, size| {
                    if done < size && last.is_some_and(|t| t.elapsed() < EVERY) {
                        return;
                    }
                    last = Some(Instant::now());
                    let progress = progress(done, size);
                    self.jobs.progress(&self.events, &running.id, &progress);
                },
                out: &mut |m| said(message(&m)),
            },
        )
    }
}

/// `done` of the `size` bytes of an archive, as a job's progress.
fn progress(done: u64, size: u64) -> String {
    let all = size.div_ceil(1 << 20);
    let done = if done < size { done >> 20 } else { all };
    format!("{done} of {all} MiB fetched")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_ends_with_all_of_it() {
        let size = (5 << 20) + 1;
        assert_eq!(progress(0, size), "0 of 6 MiB fetched");
        assert_eq!(progress(size - 1, size), "5 of 6 MiB fetched");
        assert_eq!(progress(size, size), "6 of 6 MiB fetched");
    }

    #[test]
    fn a_fetch_is_noted_until_it_ends() {
        let fetches = Fetches::default();
        let first = fetches.note("a", "1");
        // Another of the same system leaves the first's note.
        drop(fetches.note("a", "2"));
        assert_eq!(fetches.lock().get("a").map(String::as_str), Some("1"));
        drop(first);
        assert!(fetches.lock().is_empty());
    }
}
