//! The IOCDS slots through the API (D242 Q3, Q4).
//!
//! - The slots are A0 to A3 always, as the real SE has them, and each
//!   other slot the CPC directory names: by a file of its own
//!   (`iocds/<slot>.iocp`, `.iocds` or `.report`), by a reset profile's
//!   `iocds`, or by its write protection. A file's name is the slot's
//!   spelling, so that `a1.iocp` makes the slot `a1`, not A1; a slot's
//!   name that differs from a slot's file there only in case is 422 at the
//!   parameter `slot`, as Windows and macOS take both for the same file.
//! - A slot shows its IOCDS's name (ID MSG1), whether the last power-on
//!   reset used it (`active`), its write protection (the SE's settings,
//!   `run/settings.toml`), when its IOCDS was built and from which source
//!   (the IOCDS's header, D223), whether that source is still the one
//!   there (`current`, by `iocds::examine`), and why an IOCDS there cannot
//!   be used, where it cannot. Its ETag is the FNV-1a hash of the slot as
//!   served, so that a change of any of them changes it.
//! - buildIocds is the SE's job: the slot's source compiled and, without
//!   errors, its IOCDS and its report written (D223 Q8, IOCP's WRTCDS=);
//!   with `check` the report is the job's result and nothing is written.
//!   A second build of a slot while one runs is 409 `object-busy`, a
//!   build of a write-protected slot 409 `write-protected` (not with
//!   `check`). A build of the active slot takes effect at the next
//!   power-on reset, as the CPC holds its IOCDS.
//! - Before a power-on reset starts the CPC process, the SE looks at the
//!   slot ([`Se::ready_slot`]): a slot that has its source alone is built
//!   first, a Ferrite extension, as the real power-on reset needs a valid
//!   IOCDS there; a source changed since the build is said with FE0813W
//!   and the IOCDS as built is used (D223 Q6); an IOCDS edited by hand,
//!   newer or unreadable fails the reset (FE0118E, FE0119E). The CPC
//!   process reads the slot as built (`ferrite cpc --as-built`) and never
//!   writes one.
//! - The builds, the erase and the power-on reset's look at the slot hold
//!   the lock of the CPC directory's writes, so that none of them sees a
//!   slot half written by another.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use ferrite_command::message::number as said;
use ferrite_control::{Message, Severity};
use ferrite_se::iocds::{self as slot_iocds, Slot, Source, Unusable};
use ferrite_se::{iocp, report};
use ferrite_se_api::{
    self as api, BuildIocdsRequest, ChangeIocdsSlotRequest, FieldError, IocdsSlot, Problem,
    ProblemType,
};

use super::files::{Preconditions, etag, name_twin};
use super::settings::FILE;
use super::{message, slot_name};
use crate::jobs::{Origin, Outcome};
use crate::{Se, failed, job_failed, number, problem};

/// The slots every CPC has.
const ALWAYS: [&str; 4] = ["A0", "A1", "A2", "A3"];

/// The kinds of a slot's files: its source, its IOCDS and its report.
const KINDS: [&str; 3] = ["iocp", "iocds", "report"];

/// The builds that run: each slot's job.
#[derive(Debug, Default)]
pub(crate) struct Builds(Mutex<BTreeMap<String, String>>);

impl Builds {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The slot a path names: 422 for no slot's name, and for one that
/// differs from a slot's file there only in case.
fn parameter(dir: &Path, slot: &str) -> Result<String, Problem> {
    if !slot_name(slot) {
        return Err(Problem::invalid(vec![FieldError::parameter(
            "slot",
            "an IOCDS slot's name is 1 to 8 letters and digits",
        )]));
    }
    if let Some(twin) = name_twin(&dir.join("iocds"), slot, false) {
        return Err(Problem::invalid(vec![FieldError::parameter(
            "slot",
            format!(
                "{twin} is there, a slot's name that differs only in case, which Windows and \
                 macOS take for the same"
            ),
        )]));
    }
    Ok(slot.to_string())
}

/// Adds `name` to `names` unless it is there in any case.
fn add(names: &mut Vec<String>, name: &str) {
    if slot_name(name) && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        names.push(name.to_string());
    }
}

/// Why a slot's IOCDS is not used, with its message's identifier, as
/// `ferrite run` says it (FE0118E, FE0119E).
fn unusable(slot: &str, why: &Unusable) -> String {
    let n = match why {
        Unusable::Edited { .. } => said::IOCDS_EDITED,
        _ => said::IOCDS_UNREADABLE,
    };
    Message::new(n, Severity::Error, format!("IOCDS {slot} not used: {why}")).to_string()
}

/// The IOCP compiler's messages as the SE's (FE0815W, FE0815E).
fn compiler(messages: &[iocp::Message]) -> Vec<api::Message> {
    messages
        .iter()
        .map(|m| {
            let severity = match m.severity {
                iocp::Severity::Warning => Severity::Warning,
                iocp::Severity::Error => Severity::Error,
            };
            let mut out = message(&Message::new(number::IOCP, severity, m.to_string()));
            // The IOCP source line, from 1; absent for checks after all input.
            out.line = u32::try_from(m.line).ok().filter(|&n| n > 0);
            out
        })
        .collect()
}

/// A build's return code, as IOCP's and `ferrite iocp`'s: 0 without
/// messages, 4 built with warnings, 8 not built.
fn return_code(built: bool, messages: &[iocp::Message]) -> i64 {
    match (built, messages.is_empty()) {
        (true, true) => 0,
        (true, false) => 4,
        (false, _) => 8,
    }
}

/// A build that failed, as its job's error.
fn build_failed(slot: &str, detail: impl Into<String>, id: Option<String>) -> Problem {
    Problem {
        title: Some(format!("The build of IOCDS {slot} failed")),
        detail: Some(detail.into()),
        message_id: id,
        ..Problem::default()
    }
}

/// `If-Match` alone, for a change of a slot: 428 without it.
fn if_match(pre: &Preconditions, what: &str) -> Result<Preconditions, Problem> {
    if pre.if_match.is_none() {
        return Err(problem(
            ProblemType::PreconditionRequired,
            428,
            format!("{what} without If-Match"),
        ));
    }
    Ok(Preconditions {
        if_match: pre.if_match.clone(),
        if_none_match: None,
    })
}

impl Se {
    /// A file of the slot `slot`.
    fn slot_path(&self, slot: &str, kind: &str) -> PathBuf {
        self.dir.join("iocds").join(format!("{slot}.{kind}"))
    }

    /// A file of the slot `slot`, `None` where there is none.
    fn slot_bytes(&self, slot: &str, kind: &str) -> Result<Option<Vec<u8>>, String> {
        match fs::read(self.slot_path(slot, kind)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("iocds/{slot}.{kind}: {e}")),
        }
    }

    /// What the slot `slot` holds (D223 Q6).
    fn examine(&self, slot: &str) -> Result<Slot, String> {
        let iocds = self.slot_bytes(slot, "iocds")?;
        let source = self.slot_bytes(slot, "iocp")?;
        let text = match iocds.map(String::from_utf8) {
            None => None,
            Some(Ok(text)) => Some(text),
            Some(Err(_)) => {
                return Ok(Slot::Unusable(Unusable::Unreadable(
                    "it is not UTF-8".into(),
                )));
            }
        };
        Ok(slot_iocds::examine(text.as_deref(), source.as_deref()))
    }

    /// The slots' names: the files' spellings first, then A0 to A3, the
    /// reset profiles' slots and those write-protected, each once in
    /// whatever case it comes first; in order.
    fn slot_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(entries) = fs::read_dir(self.dir.join("iocds")) {
            let mut files: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            files.sort();
            for f in &files {
                if let Some((stem, kind)) = f.rsplit_once('.')
                    && KINDS.contains(&kind)
                {
                    add(&mut names, stem);
                }
            }
        }
        for slot in ALWAYS {
            add(&mut names, slot);
        }
        for (_, profile) in self.reset_profiles() {
            add(&mut names, &profile.iocds);
        }
        let protected = self.state().settings.iocds.write_protected.clone();
        for slot in &protected {
            add(&mut names, slot);
        }
        names.sort();
        names
    }

    /// The slot `slot` as the API shows it.
    fn slot_view(&self, slot: &str) -> Result<IocdsSlot, Problem> {
        let examined = self.examine(slot).map_err(failed)?;
        let s = self.state();
        let mut view = IocdsSlot {
            slot: slot.to_string(),
            active: s.last_reset.as_ref().and_then(|r| r.iocds.as_deref()) == Some(slot),
            write_protected: s.settings.iocds.protected(slot),
            ..IocdsSlot::default()
        };
        drop(s);
        match examined {
            Slot::Built { stored, source } => {
                let name = stored.iocds.name.trim();
                view.name = (!name.is_empty()).then(|| name.to_string());
                view.built = Some(stored.generated.at.to_string());
                view.source_checksum = Some(stored.generated.source.clone());
                view.current = match source {
                    Source::Current => Some(true),
                    Source::Changed => Some(false),
                    Source::Missing => None,
                };
            }
            Slot::Unusable(why) => view.unusable = Some(unusable(slot, &why)),
            Slot::Empty { .. } => {}
        }
        Ok(view)
    }

    /// The slot `slot`, which must be one of the CPC's (404), and its
    /// ETag.
    fn existing_slot(&self, slot: &str) -> Result<(IocdsSlot, String), Problem> {
        if !self.slot_names().iter().any(|n| n == slot) {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!(
                    "no IOCDS slot {slot}: the slots are A0 to A3 and those the CPC directory \
                     names"
                ),
            ));
        }
        let view = self.slot_view(slot)?;
        let tag = etag(&serde_json::to_vec(&view).map_err(|e| failed(e.to_string()))?);
        Ok((view, tag))
    }

    /// The slots (listIocds).
    pub(crate) fn slots(&self) -> Result<Vec<IocdsSlot>, Problem> {
        self.slot_names()
            .iter()
            .map(|slot| self.slot_view(slot))
            .collect()
    }

    /// A slot and its ETag (getIocdsSlot).
    pub(crate) fn slot(&self, slot: &str) -> Result<(IocdsSlot, String), Problem> {
        let slot = parameter(&self.dir, slot)?;
        self.existing_slot(&slot)
    }

    /// Changes a slot's write protection (changeIocdsSlot), with
    /// `If-Match`: stored in the SE's settings before the answer, which is
    /// the slot with its ETag.
    pub(crate) fn change_slot(
        &self,
        slot: &str,
        request: &ChangeIocdsSlotRequest,
        pre: &Preconditions,
    ) -> Result<(IocdsSlot, String), Problem> {
        let slot = parameter(&self.dir, slot)?;
        let pre = if_match(pre, "a change of a slot")?;
        // One change of the settings at a time, so that the file holds
        // the last.
        let _writing = self
            .settings_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (_, tag) = self.existing_slot(&slot)?;
        pre.met(Some(&tag), true, &format!("IOCDS slot {slot}"))?;
        if let Some(protected) = request.write_protected {
            let mut next = self.state().settings.clone();
            next.iocds.protect(&slot, protected);
            if next != self.state().settings {
                next.write(&self.dir)
                    .map_err(|e| crate::not_written(&format!("run/{FILE}"), None, &self.dir, &e))?;
                self.state().settings = next;
            }
        }
        self.existing_slot(&slot)
    }

    /// Erases a slot's IOCDS and its report (eraseIocds), with `If-Match`,
    /// keeping its source: 409 `wrong-state` for the active slot and
    /// `write-protected` for a protected one, 404 where it has neither.
    pub(crate) fn erase_iocds(&self, slot: &str, pre: &Preconditions) -> Result<(), Problem> {
        let slot = parameter(&self.dir, slot)?;
        let pre = if_match(pre, "an erase")?;
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (view, tag) = self.existing_slot(&slot)?;
        pre.met(Some(&tag), true, &format!("IOCDS slot {slot}"))?;
        if view.active {
            return Err(problem(
                ProblemType::WrongState,
                409,
                format!(
                    "IOCDS {slot} is active: the last power-on reset used it; it can be erased \
                     after a power off, or a power-on reset with another slot"
                ),
            ));
        }
        if view.write_protected {
            return Err(problem(
                ProblemType::WriteProtected,
                409,
                format!(
                    "IOCDS slot {slot} is write-protected: remove its protection first \
                     (changeIocdsSlot)"
                ),
            ));
        }
        let held: Vec<&str> = ["iocds", "report"]
            .into_iter()
            .filter(|kind| self.slot_path(&slot, kind).is_file())
            .collect();
        if held.is_empty() {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!("IOCDS slot {slot} has no IOCDS and no report"),
            ));
        }
        for kind in held {
            match fs::remove_file(self.slot_path(&slot, kind)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(failed(format!("iocds/{slot}.{kind}: {e}"))),
            }
        }
        Ok(())
    }

    /// A slot's IOCDS as stored (getIocds, `kind` `iocds`) or the report
    /// of its last written build (getIocpReport, `report`): 404 where
    /// there is none.
    pub(crate) fn slot_text(&self, slot: &str, kind: &str) -> Result<String, Problem> {
        let slot = parameter(&self.dir, slot)?;
        let bytes = self.slot_bytes(&slot, kind).map_err(failed)?;
        let bytes = bytes.ok_or_else(|| {
            let what = if kind == "iocds" {
                "IOCDS"
            } else {
                "report: none was built"
            };
            problem(
                ProblemType::NotFound,
                404,
                format!("IOCDS slot {slot} has no {what} (iocds/{slot}.{kind})"),
            )
        })?;
        String::from_utf8(bytes).map_err(|_| failed(format!("iocds/{slot}.{kind} is not UTF-8")))
    }

    /// Builds a slot (buildIocds): checked here, carried out by a job. 404
    /// without its source; 409 `write-protected` for a protected slot, not
    /// with `check`; 409 `object-busy` while a build of the slot runs.
    pub(crate) fn build_iocds(
        self: &Arc<Self>,
        slot: &str,
        request: &BuildIocdsRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let slot = parameter(&self.dir, slot)?;
        let check = request.check == Some(true);
        if !self.slot_path(&slot, "iocp").is_file() {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!(
                    "IOCDS slot {slot} has no source iocds/{slot}.iocp: store it first \
                     (putIocpSource)"
                ),
            ));
        }
        if !check && self.state().settings.iocds.protected(&slot) {
            return Err(problem(
                ProblemType::WriteProtected,
                409,
                format!(
                    "IOCDS slot {slot} is write-protected: remove its protection \
                     (changeIocdsSlot) to build it; a build with `check` writes nothing"
                ),
            ));
        }
        let target = format!("{}/cpcs/{}/iocds/{slot}", api::V1, self.name);
        let (running, job) = {
            let mut builds = self.builds.lock();
            if let Some(id) = builds.get(&slot) {
                let mut p = problem(
                    ProblemType::ObjectBusy,
                    409,
                    format!("the build {id} of IOCDS slot {slot} runs: wait for its end"),
                );
                p.job = Some(id.clone());
                return Err(p);
            }
            let (running, job) =
                self.jobs
                    .start(&self.events, "buildIocds", &target, origin, false);
            builds.insert(slot.clone(), running.id.clone());
            (running, job)
        };
        let se = Arc::clone(self);
        let built = slot.clone();
        let spawned = thread::Builder::new()
            .name("buildIocds".into())
            .spawn(move || {
                let (outcome, result) = se.build_slot(&built, check);
                let outcome = match outcome {
                    Outcome::Failed(p, said) => Outcome::Failed(job_failed(p, &se.dir), said),
                    other => other,
                };
                se.jobs.set_result(&running.id, result);
                // The slot is free before the job's end is published, so
                // that a client that waits for the end can build again.
                se.builds.lock().remove(&built);
                se.jobs.end(&se.events, &running.id, outcome);
            });
        if let Err(e) = spawned {
            self.builds.lock().remove(&slot);
            let p = failed(format!("the job's thread: {e}"));
            self.jobs.end(
                &self.events,
                &job.id,
                Outcome::Failed(p.clone(), Vec::new()),
            );
            return Err(p);
        }
        Ok(job)
    }

    /// A build of the slot `slot` by its job, `check` without writing: how
    /// the job ends, and its result (`return_code`, and the report of a
    /// check).
    fn build_slot(&self, slot: &str, check: bool) -> (Outcome, toml::Table) {
        let mut result = toml::Table::new();
        let directory = match self.directory() {
            Ok(d) => d,
            Err(e) => {
                return (
                    Outcome::Failed(build_failed(slot, e, None), Vec::new()),
                    result,
                );
            }
        };
        let at = slot_iocds::now();
        if check {
            let source = match directory.iocp_source(slot) {
                Ok(source) => source,
                Err(e) => {
                    return (
                        Outcome::Failed(build_failed(slot, e, None), Vec::new()),
                        result,
                    );
                }
            };
            let (iocds, messages) = iocp::compile(&source);
            let heading = report::Heading {
                version: &self.version,
                at: &at,
                input: report::Input::Cards,
            };
            let text = report::report(&heading, Some((&source, &messages)), iocds.as_ref());
            result.insert(
                "return_code".into(),
                return_code(iocds.is_some(), &messages).into(),
            );
            result.insert("report".into(), text.into());
            return (Outcome::Succeeded(compiler(&messages)), result);
        }
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let build = match slot_iocds::build(&directory, slot, &self.version, at) {
            Ok(build) => build,
            Err(e) => {
                return (
                    Outcome::Failed(build_failed(slot, e, None), Vec::new()),
                    result,
                );
            }
        };
        let mut said = compiler(&build.messages);
        result.insert(
            "return_code".into(),
            return_code(build.iocds.is_some(), &build.messages).into(),
        );
        if build.iocds.is_none() {
            let id = Message::error(number::IOCP, "").id();
            let p = build_failed(
                slot,
                format!("IOCDS {slot} has errors: it was not built, and the slot is as it was"),
                Some(id),
            );
            return (Outcome::Failed(p, said), result);
        }
        if let Some(e) = build.unwritten {
            let p = build_failed(
                slot,
                format!("IOCDS {slot} or its report could not be written: {e}"),
                None,
            );
            return (Outcome::Failed(p, said), result);
        }
        said.push(message(&Message::info(
            number::IOCDS_BUILT,
            format!("IOCDS {slot} built from {slot}.iocp"),
        )));
        (Outcome::Succeeded(said), result)
    }

    /// The SE's rule for the IOCDS slot `slot` before a power-on reset
    /// starts the CPC process (D242 Q4), its messages added to `said`:
    /// why the reset fails, if it does. The CPC process then takes the
    /// slot as built.
    pub(super) fn ready_slot(
        &self,
        slot: &str,
        said: &mut Vec<api::Message>,
    ) -> Result<(), String> {
        let _writing = self
            .files_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let why = match self.examine(slot)? {
            // Without its source the CPC process says so (FE0120I).
            Slot::Built {
                source: Source::Current | Source::Missing,
                ..
            } => return Ok(()),
            Slot::Built {
                stored,
                source: Source::Changed,
            } => {
                said.push(message(&Message::warning(
                    number::IOCDS_AS_BUILT,
                    format!(
                        "IOCDS {slot}: {slot}.iocp has changed since the build at {}; the IOCDS \
                         as built is used, not the changed source: build the slot (ferritectl \
                         iocds {} build {slot}), then give the CPC another power-on reset",
                        stored.generated.at, self.name
                    ),
                )));
                return Ok(());
            }
            Slot::Unusable(why) => return Err(unusable(slot, &why)),
            Slot::Empty { unheaded: false } => "there was none",
            Slot::Empty { unheaded: true } => {
                "the one there has no header (written by beta.3 or before)"
            }
        };
        if !self.slot_path(slot, "iocp").is_file() {
            return Err(format!(
                "IOCDS slot {slot} has no IOCDS, and no source iocds/{slot}.iocp to build one from"
            ));
        }
        if self.state().settings.iocds.protected(slot) {
            return Err(format!(
                "IOCDS slot {slot} has no IOCDS and is write-protected, so the SE does not build \
                 it: remove its protection (changeIocdsSlot)"
            ));
        }
        let directory = self.directory()?;
        let build = slot_iocds::build(&directory, slot, &self.version, slot_iocds::now())?;
        said.extend(compiler(&build.messages));
        if build.iocds.is_none() {
            return Err(format!("IOCDS {slot} has errors: it was not built"));
        }
        if let Some(e) = build.unwritten {
            return Err(format!(
                "IOCDS {slot} or its report could not be written ({e}): the CPC process reads \
                 the slot"
            ));
        }
        said.push(message(&Message::info(
            number::IOCDS_BUILT,
            format!("IOCDS {slot} built from {slot}.iocp before the power-on reset: {why}"),
        )));
        Ok(())
    }
}
