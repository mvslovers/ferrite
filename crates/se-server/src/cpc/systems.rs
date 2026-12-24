//! The systems an image is put on with, and the check of one against the
//! CPC's hardware (D247 Q3, Q7, step 5b): `listSystems` and `checkSystem`,
//! which `ferrite systems` and `ferrite image check` do on the SE's host.
//!
//! The catalogue is read anew for each request: the systems built into
//! ferrite, those of `$FERRITE_HOME/systems/` and those that a release
//! directory in the storage root `downloads` carries. A client names a
//! system by its name alone, and nothing here tells it a path of the SE's
//! host (H6): what a reader says of a file names it from
//! `$FERRITE_HOME/systems/` or `downloads/` on. Neither operation holds
//! the state's lock while it reads, nor writes anything.

use std::path::{MAIN_SEPARATOR, Path};

use ferrite_se_api::{
    CheckLine, CheckSystemRequest, Problem, ProblemType, Severity, System, SystemCheck, SystemCpus,
    SystemRequires, SystemSource,
};
use ferrite_system::catalogue::{self, Entry, Source};
use ferrite_system::check::{self, Hardware};
use ferrite_system::storage::Roots;
use ferrite_system::{name, place};

use crate::{Se, failed, problem};

/// A system as the API lists it; `placed` where its bases are there.
fn listed(entry: &Entry, placed: bool) -> System {
    let source = match entry.source {
        Source::BuiltIn => SystemSource::BuiltIn,
        // Never one of a path: the catalogue lists none.
        Source::Home(_) | Source::Path(_) => SystemSource::Home,
        Source::Release(_) => SystemSource::Release,
    };
    let system = System {
        name: entry.name.clone(),
        title: None,
        version: None,
        publisher: None,
        page: None,
        template: None,
        image: None,
        requires: None,
        source,
        placed: None,
        fetchable: None,
        unusable: None,
    };
    let (m, fetchable) = match &entry.system {
        Ok(s) => (&s.manifest, super::fetch::fetchable(s)),
        Err(why) => {
            return System {
                unusable: Some(why.clone()),
                ..system
            };
        }
    };
    let some = |v: &Vec<String>| (!v.is_empty()).then(|| v.clone());
    let r = &m.requires;
    System {
        title: Some(m.title.clone()),
        version: Some(m.version.clone()),
        publisher: Some(m.publisher.clone()),
        page: Some(m.page.clone()),
        template: Some(m.template.clone()),
        image: Some(m.image.clone()),
        requires: Some(SystemRequires {
            architecture: r.architecture.clone(),
            cpus: SystemCpus {
                min: r.cpus.min,
                max: r.cpus.max,
            },
            storage_mib: r.storage.min,
            facilities: some(&r.facilities),
            models: some(&r.models),
        }),
        placed: placed.then_some(true),
        fetchable: fetchable.then_some(true),
        ..system
    }
}

/// A line of the check as the API has it.
fn line(l: check::Line) -> CheckLine {
    CheckLine {
        severity: match l.severity {
            check::Severity::Error => Severity::Error,
            check::Severity::Warning => Severity::Warning,
        },
        code: l.code.to_string(),
        subject: l.subject,
        text: l.text,
        hint: (!l.hint.is_empty()).then_some(l.hint),
    }
}

impl Se {
    /// The SE's catalogue, each system's name one a client can give, and
    /// no path of the host in why one does not read; with the directory of
    /// the bases, where the SE has a home.
    fn catalogue(&self) -> Result<(Vec<Entry>, Option<std::path::PathBuf>), Problem> {
        let found = self.storage_roots()?;
        let home = found.as_ref().map(|(_, home)| home.as_path());
        let of = |root: fn(&Roots, &Path) -> std::path::PathBuf| {
            found.as_ref().map(|(roots, home)| root(roots, home))
        };
        let downloads = of(Roots::downloads);
        let entries = catalogue::entries(home, downloads.as_deref())
            .map_err(failed)?
            .into_iter()
            .filter(|e| name::catalogue(&e.name).is_ok())
            .map(|e| Entry {
                system: e.system.map_err(|why| self.paths.told(why)),
                ..e
            })
            .collect();
        Ok((entries, of(Roots::bases)))
    }

    /// The systems (listSystems), by name.
    pub(crate) fn systems(&self) -> Result<Vec<System>, Problem> {
        let (entries, bases) = self.catalogue()?;
        Ok(entries
            .iter()
            .map(|e| {
                let placed = match (&e.system, &bases) {
                    (Ok(s), Some(bases)) => place::all_placed(s, bases),
                    _ => false,
                };
                listed(e, placed)
            })
            .collect())
    }

    /// The system `name` of the catalogue: 404 for one it does not list,
    /// or cannot use.
    pub(super) fn system_named(&self, name: &str) -> Result<ferrite_system::System, Problem> {
        let not_found = |detail| problem(ProblemType::NotFound, 404, detail);
        let (entries, _) = self.catalogue()?;
        entries
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| not_found(format!("no system {name}: listSystems lists them")))?
            .system
            .map_err(|why| not_found(format!("the system {name} cannot be used: {why}")))
    }

    /// The hardware of the CPC as its directory has it, with the slot of
    /// the reset profile that a power-on reset without one takes: 404
    /// without the slot's IOCP source, 409 `wrong-state` for a file of it
    /// that does not read.
    fn hardware(&self) -> Result<Hardware, Problem> {
        let profile = self.state().settings.activation_profile().to_owned();
        Hardware::of_profile(&self.dir, &profile).map_err(|why| {
            let slot = self
                .reset_profiles()
                .into_iter()
                .find_map(|(name, p)| (name == profile).then_some(p.iocds));
            if let Some(slot) = slot {
                let source = format!("iocds/{slot}.iocp");
                if !self.dir.join(&source).exists() {
                    return problem(
                        ProblemType::NotFound,
                        404,
                        format!(
                            "no {source}, the IOCP source of the slot of the reset profile \
                             {profile}: store it first (putIocpSource)"
                        ),
                    );
                }
            }
            let dir = self.dir.display().to_string();
            // `<dir>: <file>: ...` and `<dir>/<file>: ...`.
            let why = why
                .strip_prefix(&dir)
                .map(|w| w.trim_start_matches([':', ' ', MAIN_SEPARATOR]))
                .unwrap_or(&why);
            problem(
                ProblemType::WrongState,
                409,
                format!("the CPC's hardware cannot be read: {why}"),
            )
        })
    }

    /// Checks a system against the CPC's hardware (checkSystem), as
    /// `ferrite image check` does.
    pub(crate) fn check_system(
        &self,
        request: &CheckSystemRequest,
    ) -> Result<SystemCheck, Problem> {
        self.checked(&self.system_named(&request.system)?)
    }

    /// The check of `system` against the CPC's hardware.
    pub(super) fn checked(&self, system: &ferrite_system::System) -> Result<SystemCheck, Problem> {
        let hw = self.hardware()?;
        let model = place::template_model(None, system);
        let lines: Vec<CheckLine> = check::check(&system.manifest, &hw, model.as_deref())
            .into_iter()
            .map(line)
            .collect();
        let count = |s: Severity| lines.iter().filter(|l| l.severity == s).count() as u32;
        Ok(SystemCheck {
            system: system.manifest.system.clone(),
            version: Some(system.manifest.version.clone()),
            slot: Some(hw.slot),
            errors: count(Severity::Error),
            warnings: count(Severity::Warning),
            lines,
        })
    }
}
