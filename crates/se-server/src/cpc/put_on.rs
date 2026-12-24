//! A system put on the CPC as its image, and taken off again (D247 Q4,
//! step 5c): `addImage` and `removeImage`, jobs that do what `ferrite
//! image new` and `ferrite image remove` do, by the same code
//! ([`ferrite_system::image`]).
//!
//! Both need a CPC without power, and what can be refused is refused
//! before the job starts, nothing written. While the job runs the CPC is
//! busy with it (`busy_job`), power on refused too, and the job holds the
//! power lock. The bases of a system are hashed in full, which can take
//! minutes; the lock of the configuration files is taken only after it,
//! for the writing, so that a write of one waits for no hash. With
//! `fetch`, the job fetches the release first where it needs it, and can
//! be cancelled as long as it does.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::thread;

use ferrite_command::message::{Message, Severity, number};
use ferrite_se::config::{CpcDirectory, ImageEntries, ImageEntry};
use ferrite_se_api::{self as api, AddImage, CpcStateName, Problem, ProblemType};
use ferrite_system::image::{self, AddRequest};
use ferrite_system::storage::Roots;
use ferrite_system::{System, catalogue::Source, compose, fetch, place};

use super::fetch::fetchable;
use super::{State, message};
use crate::jobs::{Origin, Outcome, Running};
use crate::{Se, failed, job_failed, no_space, problem};

/// Why the SE of `ferrite run --api` takes neither.
const WITHIN: &str = "the CPC of `ferrite run --api` has the image it was started with; a system \
                      is put on and taken off through `ferrite se`, or by `ferrite image` after \
                      the run";

fn wrong_state(detail: impl Into<String>) -> Problem {
    problem(ProblemType::WrongState, 409, detail)
}

/// The home and the storage roots, for the bases and the downloads.
pub(super) struct Places {
    home: PathBuf,
    roots: Roots,
}

/// How the work of an image's job ends unasked.
enum Ended {
    /// Cancelled, while it fetched the release.
    Cancelled,
    /// Failed, with why, and the directory it wrote to, whose free space
    /// is told where that is full.
    Failed(String, PathBuf),
}

impl Places {
    /// The directory of the downloads.
    pub(super) fn downloads(&self) -> PathBuf {
        self.roots.downloads(&self.home)
    }

    /// The directory of the bases.
    pub(super) fn bases(&self) -> PathBuf {
        self.roots.bases(&self.home)
    }
}

impl Se {
    /// 409 where the CPC has power, or an image is put on or taken off.
    fn without_power(&self, s: &State) -> Result<(), Problem> {
        if s.name != CpcStateName::NoPower {
            return Err(wrong_state(format!(
                "the CPC is powered on ({}): power it off first",
                s.name.name()
            )));
        }
        match &s.busy_job {
            Some(job) => Err(self.busy(job)),
            None => Ok(()),
        }
    }

    /// The CPC directory of a CPC whose image may change now: it has no
    /// power, and no process of another Ferrite uses its files.
    fn changeable(&self) -> Result<CpcDirectory, Problem> {
        if self.starter.within() {
            return Err(wrong_state(WITHIN));
        }
        self.refresh();
        self.without_power(&self.state())?;
        let cpc = self.directory().map_err(|e| self.unread(&e))?;
        image::operating(&cpc).map_err(wrong_state)?;
        Ok(cpc)
    }

    fn unread(&self, why: &str) -> Problem {
        wrong_state(format!("the CPC directory cannot be read: {why}"))
    }

    /// Starts the job `operation` on `target`, with which the CPC is busy,
    /// and which `work` carries out: its result, or why it failed. The
    /// images are looked at again before it ends.
    fn change_image(
        self: &Arc<Self>,
        operation: &str,
        target: &str,
        origin: &Origin,
        work: impl FnOnce(&Se, &Running, &mut Vec<api::Message>) -> Result<(), Ended> + Send + 'static,
    ) -> Result<api::Job, Problem> {
        let mut s = self.state();
        // Once more: the checks before were not under the state's lock.
        self.without_power(&s)?;
        let target = format!("{}/cpcs/{}/images{target}", api::V1, self.name);
        let (running, job) = self
            .jobs
            .start(&self.events, operation, &target, origin, false);
        s.busy_job = Some(running.id.clone());
        self.publish_status(&s);
        drop(s);
        let se = Arc::clone(self);
        let id = running.id.clone();
        thread::Builder::new()
            .name("image".into())
            .spawn(move || {
                let _power = se.power.lock().unwrap_or_else(PoisonError::into_inner);
                let mut said = Vec::new();
                let outcome = match work(&se, &running, &mut said) {
                    Ok(()) => Outcome::Succeeded(said),
                    Err(Ended::Cancelled) => Outcome::Cancelled(said),
                    Err(Ended::Failed(why, dir)) => {
                        let p = Problem {
                            title: Some("The CPC's image was not changed as asked".into()),
                            detail: Some(why),
                            ..Problem::default()
                        };
                        Outcome::Failed(job_failed(p, &dir), said)
                    }
                };
                se.look_at_images();
                let mut s = se.state();
                s.done(&running.id);
                se.publish_status(&s);
                drop(s);
                se.jobs.end(&se.events, &running.id, outcome);
            })
            .map_err(|e| self.not_started(&id, &e))?;
        Ok(job)
    }

    /// Puts a system on the CPC as its image (`addImage`): checked here,
    /// carried out by a job.
    pub(crate) fn add_image(
        self: &Arc<Self>,
        request: &AddImage,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let cpc = self.changeable()?;
        self.imageless(&cpc)?;
        let system = self.system_named(&request.system)?;
        let check = self.checked(&system)?;
        if check.errors > 0 {
            let mut p = problem(
                ProblemType::HardwareMismatch,
                422,
                place::not_fitting(
                    &system,
                    &format!("the CPC {}", self.name),
                    check.errors as usize,
                ),
            );
            p.check = Some(Box::new(check));
            return Err(p);
        }
        image::new_files(&self.dir, &system).map_err(|e| problem(ProblemType::Exists, 409, e))?;
        let places = self.places()?;
        // Where the bases go: the image's own, or the storage root.
        let standalone = request.standalone == Some(true);
        let bases = if standalone {
            let image = request.image.as_ref().unwrap_or(&system.manifest.image);
            let own = compose::image_bases(&image.to_ascii_uppercase());
            self.dir.join(own)
        } else {
            places.bases()
        };
        let release = match &system.source {
            Source::Release(dir) => Some(dir.clone()),
            _ => None,
        };
        let fetch = request.fetch == Some(true) && fetchable(&system);
        if release.is_none()
            && !place::all_placed(&system, &places.bases())
            && fetch::fetched(&system, &places.downloads()).is_none()
        {
            if !fetch {
                return Err(self.release_missing(&system));
            }
            self.not_fetching(&system)?;
            self.room_to_fetch(&system, &places, Some(&bases))?;
        }
        place::room(&system, &bases).map_err(no_space)?;
        let profile = self.state().settings.activation_profile().to_owned();
        let ask = AddRequest {
            image: request.image.clone(),
            release,
            home: places.home.clone(),
            settings: self.settings.clone(),
            profile: Some(profile),
            version: self.version.clone(),
            standalone,
        };
        self.change_image("addImage", "", origin, move |se, running, said| {
            se.put_on(running, &system, &ask, fetch, &bases, said)
        })
    }

    /// The directories of the bases and the downloads: 500 for an SE
    /// without a home.
    pub(super) fn places(&self) -> Result<Places, Problem> {
        let Some((roots, home)) = self.storage_roots()? else {
            return Err(failed(
                "the SE has neither $FERRITE_HOME nor a home directory: no place for a release \
                 or its bases",
            ));
        };
        Ok(Places { home, roots })
    }

    /// 409 `exists` for a CPC that has an image of `images/`, or none of
    /// a system (Q9).
    fn imageless(&self, cpc: &CpcDirectory) -> Result<(), Problem> {
        let exists = |detail: String| Err(problem(ProblemType::Exists, 409, detail));
        match cpc.image_entries().map_err(|e| self.unread(&e))? {
            ImageEntries::Own(own) => exists(format!(
                "the CPC has no images/ directory (made by hand or by an import): its one \
                 image, {own}, is its own, and its devices are that image's. A system goes onto \
                 a CPC of a template: `ferrite cpc new <name> --template <template>`"
            )),
            ImageEntries::Listed(entries) => match entries.first() {
                Some(ImageEntry::Image(name) | ImageEntry::Unavailable { name, .. }) => {
                    exists(format!(
                        "the CPC has the image {name} already, and one is all it has in basic \
                         mode: take it off first (removeImage)"
                    ))
                }
                None => Ok(()),
            },
        }
    }

    /// 409 `release-missing`, with the way to the release.
    fn release_missing(&self, system: &System) -> Problem {
        let m = &system.manifest;
        let way = if fetchable(system) {
            "have the SE fetch it (fetchRelease, or addImage with `fetch`), or get"
        } else {
            "get"
        };
        problem(
            ProblemType::ReleaseMissing,
            409,
            format!(
                "the bases of {} {} are not placed, and its release is not on the SE's host: {way} \
                 {} from {}, unpack it there, and with the CPC powered off run `ferrite image new \
                 --cpc <name|cpc-directory> --system {} <release-directory>`{}",
                m.title,
                m.version,
                m.archive,
                m.page,
                m.system,
                if fetch::fetchable(system) && !fetchable(system) {
                    format!(
                        "; or have Ferrite fetch it there, `ferrite systems fetch {}`, and ask \
                         again",
                        m.system
                    )
                } else {
                    String::new()
                }
            ),
        )
    }

    /// The work of `addImage`'s job.
    fn put_on(
        &self,
        running: &Running,
        system: &System,
        ask: &AddRequest,
        fetch: bool,
        bases: &Path,
        said: &mut Vec<api::Message>,
    ) -> Result<(), Ended> {
        let said = RefCell::new(said);
        let mut out = |m: Message| {
            // The steps of the bases are the job's progress.
            let step = m.severity == Severity::Info
                && !matches!(m.number, number::CHECK_RESULT | number::IMAGE_ADDED);
            if step {
                self.jobs.progress(&self.events, &running.id, &m.text);
            } else {
                said.borrow_mut().push(message(&m));
            }
        };
        let mut cancelled = false;
        // The job can be cancelled while it fetches, and not after it.
        let mut release = |system: &System, downloads: &Path, _: &Path| {
            if !fetch {
                return Ok(None);
            }
            self.jobs.allow_cancel(&running.id);
            let result = self.fetched(running, system, downloads, &mut |m| {
                said.borrow_mut().push(m);
            });
            cancelled = self.jobs.end_cancel(&running.id);
            // Also one that came as the fetch ended: its release stays, and
            // no base is hashed or placed for a job that ends cancelled.
            if cancelled {
                return Err(fetch::Error::Cancelled.to_string());
            }
            result.map(Some).map_err(|e| e.to_string())
        };
        let prepared = image::prepare_image(&self.dir, system, ask, &mut release, &mut out);
        if cancelled {
            return Err(Ended::Cancelled);
        }
        let prepared = prepared.map_err(|e| Ended::Failed(e, bases.to_owned()))?;
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let image = prepared
            .write(&mut out)
            .map_err(|e| Ended::Failed(e, self.dir.clone()))?;
        let mut result = toml::Table::new();
        result.insert("image".into(), image.into());
        self.jobs.set_result(&running.id, result);
        Ok(())
    }

    /// Takes the image `name`, one the CPC shows, off the CPC
    /// (`removeImage`), with its shadow files where `discard`: checked
    /// here, carried out by a job.
    pub(crate) fn remove_image(
        self: &Arc<Self>,
        name: &str,
        discard: bool,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let cpc = self.changeable()?;
        if self.seen_images().iter().any(|i| i.own && i.name == name) {
            return Err(wrong_state(format!(
                "{name} is the CPC's own image, with no system put on it: nothing to take off"
            )));
        }
        image::available(&cpc, name).map_err(wrong_state)?;
        let removal = image::removal(&cpc, name).map_err(wrong_state)?;
        if !removal.only_bases() && !discard {
            let mut p = problem(
                ProblemType::HasShadows,
                409,
                kept_files(name, removal.shadows.len(), removal.others.len()),
            );
            let named = |files: Vec<&Path>| {
                (!files.is_empty()).then(|| files.into_iter().map(slashed).collect())
            };
            p.shadows = named(removal.shadow_names());
            p.files = named(removal.other_names());
            return Err(p);
        }
        let image = name.to_string();
        // The roots of now, which the job's texts may name.
        self.storage_roots().ok();
        self.change_image(
            "removeImage",
            &format!("/{name}"),
            origin,
            move |se, _, said| {
                let _writing = se
                    .files_written
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                // Bases of its own go without a word: the release has them.
                let mut confirm = |going: &image::Removal| discard || going.only_bases();
                image::remove_image(&se.dir, &image, &mut confirm, &mut |m| {
                    said.push(message(&m));
                })
                .map_err(|e| Ended::Failed(e, se.dir.clone()))
            },
        )
    }
}

/// Why an image with files of the operator's is not taken off unasked.
fn kept_files(name: &str, shadows: usize, others: usize) -> String {
    let counted = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut has = Vec::new();
    if shadows > 0 {
        has.push(format!(
            "{} with the changes made to its volumes",
            counted(shadows, "shadow file")
        ));
    }
    if others > 0 {
        has.push(format!(
            "{} in its directory that no system put there",
            counted(others, "file")
        ));
    }
    format!(
        "the image {name} has {}: discard_changes=true removes them with it",
        has.join(", and ")
    )
}

/// A relative path with `/` between its parts.
fn slashed(path: &Path) -> String {
    let parts: Vec<_> = path.iter().map(|p| p.to_string_lossy()).collect();
    parts.join("/")
}
