//! The CPC's images as its directory has them (D247 Q6, step 5a): the
//! entries of `images/`, with the system put on as each from its
//! `image.toml`, or the CPC's own image where it has none: a CPC in basic
//! mode is an image by itself, which loads from a tape or cards without
//! any system put on. An empty `images/` (a CPC of a template) shows so as
//! a missing one (D234's, an import's) does; `ferrite image new` tells the
//! two apart, as the devices of the second are its own system's (Q9).
//!
//! The SE looks at them at its start and whenever a client reads the CPC
//! or its images, names an image in a path, resets the CPC or activates
//! it ([`Se::look_at_images`]), never under the state's lock, as an image
//! may be on storage that answers slowly or never; what the state's events
//! show is what it saw last, and an operation on the image of a CPC that
//! is reset goes by that too, so that `stop` waits for no storage. An
//! image that becomes unavailable, a link in
//! `images/` to storage that is not there, is told once (FE0842W).
//!
//! In basic mode the CPC has one image: the first that is there. A CPC
//! reset before its image's storage went keeps running, so that its image
//! keeps its CPUs and takes its operations; without a power-on reset an
//! unavailable image takes none, and the power-on reset is refused.

use std::sync::{MutexGuard, PoisonError};

use ferrite_command::message::{Message, Severity};
use ferrite_se::config::{CpcDirectory, ImageEntries, ImageEntry};
use ferrite_se_api::{Problem, ProblemType};
use ferrite_system::image::ImageManifest;

use super::{State, message};
use crate::{Se, number, problem};

/// An image as the SE saw it last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    /// Its name: the CPC's as written for the CPC's own image (D234).
    pub name: String,
    /// The CPC's own image, which is no entry of `images/`.
    pub own: bool,
    /// The system put on as the image, and its release, of its
    /// `image.toml`; none where it has none that can be read.
    pub system: Option<String>,
    pub version: Option<String>,
    /// Why its directory cannot be read.
    pub unavailable: Option<String>,
}

impl Seen {
    /// The CPC's own image, with the CPC's name.
    pub fn own(name: &str) -> Self {
        Self {
            own: true,
            ..Self::entry(name)
        }
    }

    /// The entry `name` of `images/` with nothing known of its system.
    fn entry(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..Self::default()
        }
    }
}

/// The images as the SE saw them last, and its looks at them, which may
/// overlap: each has a number, taken before it reads, so that one that
/// ends late does not replace what a later one saw.
#[derive(Debug)]
pub(crate) struct Looks {
    /// The number of the last look begun.
    begun: u64,
    /// The number of the look that saw `images`.
    seen: u64,
    images: Vec<Seen>,
}

impl Looks {
    /// Before the SE's first look: the own image of the CPC `cpc`.
    pub fn new(cpc: &str) -> Self {
        Self {
            begun: 0,
            seen: 0,
            images: vec![Seen::own(cpc)],
        }
    }

    /// Begins a look: its number.
    fn begin(&mut self) -> u64 {
        self.begun += 1;
        self.begun
    }

    /// Ends the look `number`, which saw `now`: what was seen before it;
    /// none where a later look ended first, which stays.
    fn end(&mut self, number: u64, now: Vec<Seen>) -> Option<Vec<Seen>> {
        if number < self.seen {
            return None;
        }
        self.seen = number;
        Some(std::mem::replace(&mut self.images, now))
    }
}

/// The images of `dir`. Where `images/` itself cannot be read, those of
/// `before` are not there either: each unavailable, with why.
fn images(dir: &CpcDirectory, before: &[Seen]) -> Vec<Seen> {
    let listed = match dir.image_entries() {
        Ok(ImageEntries::Own(name)) => return vec![Seen::own(&name)],
        Ok(ImageEntries::Listed(listed)) if listed.is_empty() => {
            return vec![Seen::own(&dir.cpc.name)];
        }
        Ok(ImageEntries::Listed(listed)) => listed,
        Err(why) => {
            return before
                .iter()
                .map(|seen| Seen {
                    unavailable: Some(why.clone()),
                    ..seen.clone()
                })
                .collect();
        }
    };
    listed
        .into_iter()
        .map(|entry| match entry {
            ImageEntry::Image(name) => {
                let record = ImageManifest::read(&dir.image_dir(&name)).ok().flatten();
                let (system, version) = record.map(|r| (r.system, r.version)).unzip();
                Seen {
                    system,
                    version,
                    ..Seen::entry(&name)
                }
            }
            ImageEntry::Unavailable { name, why } => Seen {
                unavailable: Some(why),
                ..Seen::entry(&name)
            },
        })
        .collect()
}

/// Which of `images` the CPC's CPUs are: the first that is there; with a
/// CPC `held`, reset before its image went, the first.
fn in_use(images: &[Seen], held: bool) -> Option<usize> {
    images
        .iter()
        .position(|i| i.unavailable.is_none())
        .or((held && !images.is_empty()).then_some(0))
}

/// Which of `images` a path's `name` is, in any case.
fn named(images: &[Seen], name: &str) -> Option<usize> {
    images.iter().position(|i| i.name == name).or_else(|| {
        images
            .iter()
            .position(|i| i.name.eq_ignore_ascii_case(name))
    })
}

/// 409 `wrong-state` for an image that is not there now.
fn gone(name: &str, why: &str) -> Problem {
    problem(
        ProblemType::WrongState,
        409,
        format!("image {name} is unavailable until its storage is back: {why}"),
    )
}

impl Se {
    /// The images as the SE saw them last.
    pub(crate) fn seen_images(&self) -> Vec<Seen> {
        self.looks().images.clone()
    }

    fn looks(&self) -> MutexGuard<'_, Looks> {
        self.images.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Looks at the images again: whether they changed, and FE0842W for
    /// each that became unavailable. A CPC directory that cannot be read
    /// changes nothing, nor does a look that a later one overtook.
    pub(crate) fn see_images(&self) -> (bool, Vec<Message>) {
        let (number, before) = {
            let mut looks = self.looks();
            (looks.begin(), looks.images.clone())
        };
        let Ok(dir) = self.directory() else {
            return (false, Vec::new());
        };
        let now = images(&dir, &before);
        let Some(before) = self.looks().end(number, now.clone()) else {
            return (false, Vec::new());
        };
        let gone = |name: &str| {
            before
                .iter()
                .any(|b| b.name == name && b.unavailable.is_some())
        };
        let said = now
            .iter()
            .filter_map(|i| Some((i, i.unavailable.as_ref()?)))
            .filter(|(i, _)| !gone(&i.name))
            .map(|(i, why)| {
                Message::new(
                    number::IMAGE_UNAVAILABLE,
                    Severity::Warning,
                    format!(
                        "image {} of CPC {} is unavailable: {why}; the power-on reset is refused \
                         until its storage is back",
                        i.name, self.name
                    ),
                )
            })
            .collect();
        (before != now, said)
    }

    /// Looks at the images again, says what became of them and publishes
    /// the CPC where they changed. Not under the state's lock.
    pub(crate) fn look_at_images(&self) -> Vec<Seen> {
        let (changed, said) = self.see_images();
        for m in &said {
            self.say(message(m));
        }
        if changed {
            self.publish_status(&self.state());
        }
        self.seen_images()
    }

    /// The images with whether each is the one of the CPC's CPUs.
    pub(super) fn images_of(&self, s: &State) -> Vec<(Seen, bool)> {
        let images = self.seen_images();
        let used = in_use(&images, s.held.is_some());
        images
            .into_iter()
            .enumerate()
            .map(|(i, seen)| (seen, Some(i) == used))
            .collect()
    }

    /// The name of the image of the CPC's CPUs, which the `rate` events
    /// and the jobs' targets name; none where it is not there.
    pub(crate) fn image_name(&self) -> Option<String> {
        let held = self.state().held.is_some();
        let images = self.seen_images();
        in_use(&images, held).map(|i| images[i].name.clone())
    }

    /// The entry of `images/` that is the image of the CPC's CPUs, by its
    /// name, with a look at it first; none where the image is the CPC's
    /// own. 409 for one that is not there.
    pub(crate) fn image_put_on(&self) -> Result<Option<String>, Problem> {
        let images = self.look_at_images();
        let held = self.state().held.is_some();
        match in_use(&images, held).or((!images.is_empty()).then_some(0)) {
            Some(i) if !images[i].own => match &images[i].unavailable {
                Some(why) => Err(gone(&images[i].name, why)),
                None => Ok(Some(images[i].name.clone())),
            },
            _ => Ok(None),
        }
    }

    /// The same as the SE saw it last, there or not.
    pub(crate) fn seen_image_put_on(&self) -> Option<String> {
        let held = self.state().held.is_some();
        let mut images = self.seen_images();
        let i = in_use(&images, held)?;
        (!images[i].own).then(|| images.swap_remove(i).name)
    }

    /// The image a path names, in any case, by its own name: 404 for none
    /// of the CPC's; for an operation that is not `shown` alone, 409 for
    /// one that is not there, or is not the one of the CPC's CPUs. An
    /// operation on the image of a CPC that is reset does not look at
    /// `images/`, whose storage may not answer.
    pub(crate) fn image_at(&self, name: &str, shown: bool) -> Result<String, Problem> {
        if !shown && self.state().held.is_some() {
            let mut seen = self.seen_images();
            if let Some(at) = named(&seen, name)
                && in_use(&seen, true) == Some(at)
            {
                return Ok(seen.swap_remove(at).name);
            }
        }
        let images = self.look_at_images();
        let held = self.state().held.is_some();
        let not_found = |detail| problem(ProblemType::NotFound, 404, detail);
        let at = named(&images, name)
            .ok_or_else(|| not_found(format!("this SE has no image `{name}`")))?;
        let image = &images[at];
        let used = in_use(&images, held);
        if shown || used == Some(at) {
            return Ok(image.name.clone());
        }
        Err(match &image.unavailable {
            Some(why) => gone(&image.name, why),
            None => problem(
                ProblemType::WrongState,
                409,
                format!(
                    "the CPC has one image in basic mode, {}: {} is not in use",
                    used.map_or("", |u| &images[u].name),
                    image.name
                ),
            ),
        })
    }

    /// Refuses the power-on reset of a CPC an image of which is not there
    /// (409 `wrong-state`, naming it).
    pub(crate) fn images_there(&self) -> Result<(), Problem> {
        let images = self.look_at_images();
        images
            .iter()
            .find_map(|i| Some(gone(&i.name, i.unavailable.as_ref()?)))
            .map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_of_the_cpus() {
        let there = Seen::entry("MVS1");
        let away = Seen {
            unavailable: Some("why".into()),
            ..Seen::entry("MVS0")
        };
        assert_eq!(in_use(&[], true), None);
        assert_eq!(in_use(&[there.clone(), there.clone()], false), Some(0));
        assert_eq!(in_use(&[away.clone(), there], true), Some(1));
        // The storage went under a CPC that runs, and before a reset.
        assert_eq!(in_use(std::slice::from_ref(&away), true), Some(0));
        assert_eq!(in_use(&[away], false), None);
    }

    /// Two looks at once, the first of which ends last: the second's
    /// stays, and the next look compares with it.
    #[test]
    fn a_look_that_ends_late_replaces_nothing() {
        let own = vec![Seen::own("TEST")];
        let put_on = vec![Seen::entry("MVS1")];
        let mut looks = Looks::new("TEST");
        let (first, second) = (looks.begin(), looks.begin());
        assert_eq!(looks.end(second, put_on.clone()), Some(own.clone()));
        assert_eq!(looks.end(first, own.clone()), None);
        assert_eq!(looks.images, put_on);
        let third = looks.begin();
        assert_eq!(looks.end(third, own), Some(put_on));
    }
}
