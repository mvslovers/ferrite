//! The DASD jobs (D231 step 4): `newDasd`, `checkDasd` and `copyDasd`,
//! `ferrite dasd`'s `init`, `check` and `copy` (`crates/dasd`) run as
//! jobs (`jobs.rs`) on the files of the media libraries.
//!
//! Each names its files by MediaRefs, checked at the request by
//! [`resolve`]; what can be refused at once is refused before the job
//! starts: a name (422, 403), a host path, for now (403), a file that is
//! not there (404), a new file whose name is there or differs from one
//! there only in case, or whose sidecar or tracks file of an earlier
//! volume is there (409 `exists`), a volume a CPC has attached that a
//! repair would write, or that a copy would read while a device writes it
//! (409 `in-use`), and a file another of
//! these jobs holds (409 `object-busy`, naming the job). A job holds its
//! files, the shadow files of a template among them, from its start to its
//! end, against the other jobs, uploads and deletes. It is never the CPC's
//! disruptive job (D240 Q3): the CPC goes on as it is. The tool's lines are
//! the job's messages, a library's path in place of the host's (D227 (3)
//! (c)); its failure is the job's problem, FE0824E.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use ferrite_dasd::{CheckRequest, CopyRequest, ImageFormat, InitRequest};
use ferrite_media::lock::Lock;
use ferrite_media::name::{Library, shadow_name};
use ferrite_se_api::{
    self as api, CheckMeaning, DasdCheck, DasdCheckResult, DasdCopy, DasdFormat, DasdInit,
    FieldError, MediaRef, Pointer, Problem, ProblemType,
};

use super::list::lexical;
use super::resolve::resolve;
use super::serve::{case_twin, no_file};
use crate::jobs::{Origin, Outcome};
use crate::{Se, number, problem};

/// The files the DASD jobs hold, each with its job's id.
#[derive(Debug, Default)]
pub(crate) struct Held(Mutex<BTreeMap<PathBuf, String>>);

impl Held {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<PathBuf, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The job that holds `path`, if one does.
    fn holder(&self, path: &Path) -> Option<String> {
        self.lock().get(&lexical(path)).cloned()
    }
}

/// A job's hold on its files: released when the job's thread ends, before
/// the job does, so that whoever sees its end can take them.
struct Holding {
    se: Arc<Se>,
    job: String,
}

impl Drop for Holding {
    fn drop(&mut self) {
        let job = &self.job;
        self.se.held.lock().retain(|_, j| j != job);
    }
}

/// A file a MediaRef names, resolved.
#[derive(Debug)]
struct Named {
    /// On the disk.
    path: PathBuf,
    /// Its library.
    library: Library,
    /// Its path in the library, as the client named it.
    name: String,
}

impl Named {
    /// As a message names it: the path, with its library unless it is
    /// the CPC's.
    fn shown(&self) -> String {
        super::shown(self.library, &self.name)
    }
}

/// A template of shadow files (D133) and the shadow files there are.
#[derive(Debug)]
struct Shadows {
    template: Named,
    files: Vec<Named>,
}

/// 422 for the member `member` of the body.
fn invalid(member: &str, detail: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldError::member(
        &Pointer::root().child(member),
        detail,
    )])
}

/// The library of `r`.
pub(crate) fn library(r: &MediaRef, member: &str) -> Result<Library, Problem> {
    match &r.library {
        None | Some(api::MediaLibrary::Cpc) => Ok(Library::Cpc),
        Some(api::MediaLibrary::Shared) => Ok(Library::Shared),
        Some(api::MediaLibrary::Image) => Ok(Library::Image),
        Some(other) => Err(invalid(member, format!("library {:?}", other.name()))),
    }
}

/// The CKD and FBA formats; 422 for one the device type does not take.
fn format_of(format: Option<&DasdFormat>, ckd: bool) -> Result<Option<ImageFormat>, Problem> {
    let Some(f) = format else {
        return Ok(None);
    };
    let parsed = ImageFormat::parse(f.name());
    let fits = match parsed {
        Some(ImageFormat::Ckd | ImageFormat::Cckd | ImageFormat::Cckd64) => ckd,
        Some(ImageFormat::Fba | ImageFormat::Cfba) => !ckd,
        None => false,
    };
    if fits {
        Ok(parsed)
    } else if ckd {
        Err(invalid("format", "ckd, cckd or cckd64 for a CKD volume"))
    } else {
        Err(invalid("format", "fba or cfba for an FBA volume"))
    }
}

/// FE0824E: the tool failed; `why` is its message.
fn tool_failed(why: String) -> Problem {
    Problem {
        title: Some("The DASD tool failed".into()),
        detail: Some(why),
        message_id: Some(format!("FE{:04}E", number::DASD_FAILED)),
        ..Problem::default()
    }
}

/// The tool's lines as a job's messages, collected: each host path of
/// `names` as the client named it, a check's warnings and errors as
/// FE0822W and FE0823E, the rest FE0821I.
struct Lines {
    names: Vec<(String, String)>,
    messages: Vec<api::Message>,
}

impl Lines {
    fn new<'a>(named: impl IntoIterator<Item = &'a Named>) -> Self {
        let mut names: Vec<(String, String)> = named
            .into_iter()
            .map(|n| (n.path.display().to_string(), n.shown()))
            .collect();
        // The longest first, so that a path is not taken for its prefix.
        names.sort_by_key(|(host, _)| std::cmp::Reverse(host.len()));
        Self {
            names,
            messages: Vec::new(),
        }
    }

    /// `text` with the host's paths replaced.
    fn shown(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (host, shown) in &self.names {
            text = text.replace(host.as_str(), shown);
        }
        text
    }

    fn line(&mut self, line: String) {
        let text = self.shown(&line);
        let (number, severity) = if text.contains(": error: ") {
            (number::DASD_ERROR, api::Severity::Error)
        } else if text.contains(": warning: ") {
            (number::DASD_WARNING, api::Severity::Warning)
        } else {
            (number::DASD_SAID, api::Severity::Info)
        };
        self.messages.push(super::message(number, severity, text));
    }

    /// The problem of the tool that failed with `why`, writing to a file
    /// in `dir`: `no-space` where that is full.
    fn failed(&self, why: &str, dir: &Path) -> Problem {
        crate::job_failed(tool_failed(self.shown(why)), dir)
    }
}

impl Se {
    /// 409 `object-busy` for `shown`, which the job `job` holds.
    fn held_by(&self, job: &str, shown: &str) -> Problem {
        let operation = self
            .jobs
            .get(job)
            .map_or_else(|| "a DASD job".to_string(), |j| j.operation);
        let mut p = problem(
            ProblemType::ObjectBusy,
            409,
            format!(
                "{shown}: the job {job} ({operation}) holds it: wait for its end ({}/jobs/{job})",
                api::V1
            ),
        );
        p.job = Some(job.to_string());
        p
    }

    /// 409 `object-busy` if a DASD job holds `path`.
    pub(crate) fn not_held(&self, path: &Path, shown: &str) -> Result<(), Problem> {
        match self.held.holder(path) {
            Some(job) => Err(self.held_by(&job, shown)),
            None => Ok(()),
        }
    }

    /// The root of `r`'s library and `r`'s library.
    fn root_of(&self, r: &MediaRef, member: &str) -> Result<(PathBuf, Library), Problem> {
        let library = library(r, member)?;
        Ok((self.library_root(library)?, library))
    }

    /// An existing file `r` names: 404 for none, or a directory.
    fn existing_file(&self, r: &MediaRef, member: &str) -> Result<Named, Problem> {
        let (root, library) = self.root_of(r, member)?;
        let found = resolve(&root, library, &r.path, false)?;
        match &found.metadata {
            Some(m) if m.is_file() => Ok(Named {
                path: found.path,
                library,
                name: r.path.clone(),
            }),
            m => Err(no_file(&r.path, m.as_ref())),
        }
    }

    /// A new file `r` names, with the directories its path names and are
    /// not there: 409 `exists` for a name that is there, or that differs
    /// from one there only in case (D231 R4); by Windows' rules on every
    /// host (D231 Q4).
    fn new_file(&self, r: &MediaRef, member: &str) -> Result<Named, Problem> {
        let (root, library) = self.root_of(r, member)?;
        let exists = |what: &str| {
            problem(
                ProblemType::Exists,
                409,
                format!("{}: {what}: the tool never writes over a file", r.path),
            )
        };
        match resolve(&root, library, &r.path, false) {
            Ok(found) if found.metadata.is_some() => return Err(exists("it exists")),
            Ok(_) => {}
            Err(p) if p.problem_type() == Some(ProblemType::NotFound) => {}
            Err(p) => return Err(p),
        }
        let found = resolve(&root, library, &r.path, true)?;
        if let Some(twin) = case_twin(&found.path) {
            let mut named = found.components.clone();
            named.pop();
            named.push(twin);
            return Err(exists(&format!(
                "the library has {}, a name that differs only in case, which Windows and \
                 macOS take for the same file",
                named.join("/")
            )));
        }
        // As the tool refuses it (D199 N1), at the request.
        if let Some((_, named)) = super::companions(&found.path, &r.path).first() {
            return Err(exists(&format!(
                "{named} is there, of a volume that was there: delete it first"
            )));
        }
        Ok(Named {
            path: found.path,
            library,
            name: r.path.clone(),
        })
    }

    /// The template `r` names and its shadow files there are, 1 to 8 in
    /// turn (D133): each one a file of the library, no link.
    fn shadows(&self, r: &MediaRef, member: &str) -> Result<Shadows, Problem> {
        let (root, library) = self.root_of(r, member)?;
        let found = match resolve(&root, library, &r.path, false) {
            Ok(found) => found,
            Err(p) if p.problem_type() == Some(ProblemType::NotFound) => {
                resolve(&root, library, &r.path, true)?
            }
            Err(p) => return Err(p),
        };
        let mut files = Vec::new();
        let (dir, _) = r.path.rsplit_once('/').unwrap_or(("", &r.path));
        for n in 1..=8 {
            let file = shadow_name(&found.path, n);
            let Some(name) = file.file_name().and_then(|f| f.to_str()) else {
                break;
            };
            let path = if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            let shadow = match resolve(&root, library, &path, false) {
                Ok(s) => s,
                Err(p) if p.problem_type() == Some(ProblemType::NotFound) => break,
                Err(p) => return Err(p),
            };
            match &shadow.metadata {
                None => break,
                Some(m) if m.is_file() => files.push(Named {
                    path: shadow.path,
                    library,
                    name: path,
                }),
                m => return Err(no_file(&path, m.as_ref())),
            }
        }
        Ok(Shadows {
            template: Named {
                path: found.path,
                library,
                name: r.path.clone(),
            },
            files,
        })
    }

    /// The devices of this SE's CPC that hold one of `files`, or only
    /// those that write it for a job that `reads`, as 409 `in-use` for the
    /// first such file.
    fn attached(&self, files: &[&Named], reads: bool, why: &str) -> Result<(), Problem> {
        let devices = self.devices();
        for f in files {
            let by = if reads {
                devices.writing(&f.path)
            } else {
                devices.holding(&f.path)
            };
            if let Some(by) = by {
                let mut p = problem(ProblemType::InUse, 409, format!("{}: {why}", f.shown()));
                p.in_use_by = Some(by.into());
                return Err(p);
            }
        }
        Ok(())
    }

    /// Starts the job `operation` on `files`, which it holds until its
    /// thread ends: 409 `object-busy` if another job holds one of them.
    /// `work` is the job's thread: its outcome, its result, if any, set
    /// first.
    fn dasd_job(
        self: &Arc<Self>,
        operation: &'static str,
        target: &Named,
        files: &[&Named],
        origin: &Origin,
        work: impl FnOnce(&Arc<Se>, &str) -> Outcome + Send + 'static,
    ) -> Result<api::Job, Problem> {
        let library = super::wire(target.library);
        let target_url = format!(
            "{}/cpcs/{}/media/files?{}",
            api::V1,
            self.name,
            api::encode_query(&[
                ("library", library.name().into()),
                ("path", target.name.clone())
            ])
        );
        let (running, job) = {
            let mut held = self.held.lock();
            for f in files {
                if let Some(job) = held.get(&lexical(&f.path)) {
                    let job = job.clone();
                    drop(held);
                    return Err(self.held_by(&job, &f.shown()));
                }
            }
            let (running, job) =
                self.jobs
                    .start(&self.events, operation, &target_url, origin, false);
            for f in files {
                held.insert(lexical(&f.path), running.id.clone());
            }
            (running, job)
        };
        let holding = Holding {
            se: Arc::clone(self),
            job: running.id.clone(),
        };
        let se = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name(operation.into())
            .spawn(move || {
                let outcome = work(&se, &running.id);
                drop(holding);
                se.jobs.end(&se.events, &running.id, outcome);
            });
        if let Err(e) = spawned {
            // The closure, the hold with it, is gone: the job ends here.
            let p = crate::failed(format!("the job's thread: {e}"));
            self.jobs.end(
                &self.events,
                &job.id,
                Outcome::Failed(p.clone(), Vec::new()),
            );
            return Err(p);
        }
        Ok(job)
    }

    /// `newDasd`: a new volume, `ferrite dasd init` (D46).
    pub(crate) fn new_dasd(
        self: &Arc<Self>,
        req: &DasdInit,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let device = req.kind.0.clone();
        let ckd = ferrite_dasd::device_type(&device).is_some();
        let size = match (ckd, req.cylinders, req.blocks) {
            (true, _, Some(_)) => return Err(invalid("blocks", "for an FBA volume")),
            (false, Some(_), _) => return Err(invalid("cylinders", "for a CKD volume")),
            (true, Some(c), None) => Some(
                Some(c)
                    .filter(|c| (1..=u32::from(u16::MAX)).contains(c))
                    .ok_or_else(|| invalid("cylinders", "1 to 65535"))?,
            ),
            (false, None, Some(b)) => Some(
                u32::try_from(b)
                    .ok()
                    .filter(|&b| b > 0)
                    .ok_or_else(|| invalid("blocks", format!("1 to {}", u32::MAX)))?,
            ),
            (_, None, None) => None,
        };
        let vtoc = match req.vtoc {
            Some(_) if !ckd => return Err(invalid("vtoc", "for a CKD volume")),
            Some(v) => Some(
                u16::try_from(v)
                    .ok()
                    .filter(|&v| v > 0)
                    .ok_or_else(|| invalid("vtoc", "1 to 65535 tracks"))?,
            ),
            None => None,
        };
        let format = format_of(req.format.as_ref(), ckd)?;
        let compress = req
            .compress
            .as_ref()
            .map(|c| ferrite_dasd::compression(c.name()))
            .transpose()
            .map_err(|e| invalid("compress", e))?;
        let file = self.new_file(&req.file, "file")?;
        self.not_held(&file.path, &file.shown())?;
        let request = InitRequest {
            path: file.path.clone(),
            device,
            size,
            volser: req.volser.clone(),
            vtoc,
            raw: req.raw.unwrap_or(false),
            format,
            compress,
        };
        let mut lines = Lines::new([&file]);
        lines
            .messages
            .extend(super::long_path(&file.shown(), &file.path));
        self.dasd_job("newDasd", &file, &[&file], origin, move |_, _| {
            let dir = request.path.parent().unwrap_or(Path::new(""));
            let made = match dirs_on_disk(dir) {
                Ok(made) => made,
                Err(e) => {
                    let problem = lines.failed(&e, dir);
                    return Outcome::Failed(problem, lines.messages);
                }
            };
            let done = ferrite_dasd::init(&request, &mut |l| lines.line(l));
            match done {
                Ok(()) => Outcome::Succeeded(lines.messages),
                Err(why) => {
                    // A partial image stays (the tool's rule), and with it
                    // its directories; empty ones go.
                    super::unmake_dirs(&made);
                    Outcome::Failed(lines.failed(&why, dir), lines.messages)
                }
            }
        })
    }

    /// `checkDasd`: a check of a volume, `ferrite dasd check` (D59); its
    /// result a [`DasdCheckResult`]. A volume a device of this SE's CPC
    /// writes is not checked, exit code 12, as the command finds its lock
    /// held (D59, D60); one only read (attached read-only, or a base image
    /// under shadow files) is, under a shared lock as the device's. A
    /// repair of an attached one is refused, 409 `in-use`, and so is one
    /// of a file another process holds.
    pub(crate) fn check_dasd(
        self: &Arc<Self>,
        req: &DasdCheck,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let repair = req.repair.unwrap_or(false);
        if repair && req.shadow.is_some() {
            return Err(invalid("shadow", "a repair takes one image, not a chain"));
        }
        let file = self.existing_file(&req.file, "file")?;
        let shadows = req
            .shadow
            .as_ref()
            .map(|s| self.shadows(s, "shadow"))
            .transpose()?;
        let mut files = vec![&file];
        if let Some(s) = &shadows {
            files.extend(&s.files);
        }
        for f in &files {
            self.not_held(&f.path, &f.shown())?;
        }
        if repair {
            self.not_placed(file.library, &file.path, &file.shown())?;
            self.attached(
                &files,
                false,
                "a device of the CPC has it attached: no repair",
            )?;
            drop(self.locked(&file.path, &file.shown(), Lock::Exclusive)?);
        }
        let devices = self.devices();
        let attached: Vec<(String, Vec<api::InUse>)> = files
            .iter()
            .filter_map(|f| devices.writing(&f.path).map(|by| (f.shown(), by)))
            .collect();
        let request = CheckRequest {
            path: file.path.clone(),
            shadow: shadows.as_ref().map(|s| s.template.path.clone()),
            repair,
        };
        let mut named = files.clone();
        if let Some(s) = &shadows {
            named.push(&s.template);
        }
        let mut lines = Lines::new(named);
        self.dasd_job("checkDasd", &file, &files, origin, move |se, id| {
            let checked = if let Some((shown, by)) = attached.first() {
                let devices: Vec<_> = by
                    .iter()
                    .map(|u| format!("{} of the CPC {}", u.device, u.cpc))
                    .collect();
                lines.line(format!(
                    "{shown}: not checked: attached to {} (its lock is held)",
                    devices.join(", ")
                ));
                Ok(ferrite_dasd::Checked {
                    code: 12,
                    repaired: false,
                })
            } else {
                ferrite_dasd::check(&request, &mut |l| lines.line(l))
            };
            match checked {
                Ok(c) => {
                    let result = DasdCheckResult {
                        exit_code: c.code,
                        meaning: Some(match c.code {
                            0 => CheckMeaning::Clean,
                            4 => CheckMeaning::Warnings,
                            8 => CheckMeaning::Errors,
                            _ => CheckMeaning::Locked,
                        }),
                        repaired: Some(c.repaired),
                    };
                    if let Ok(toml::Value::Table(t)) = toml::Value::try_from(&result) {
                        se.jobs.set_result(id, t);
                    }
                    Outcome::Succeeded(lines.messages)
                }
                Err(why) => {
                    let dir = request.path.parent().unwrap_or(Path::new(""));
                    Outcome::Failed(lines.failed(&why, dir), lines.messages)
                }
            }
        })
    }

    /// `copyDasd`: a volume, its shadow files merged (D133), into a new
    /// image, `ferrite dasd copy`: 409 `in-use` while a CPC has the volume
    /// attached, `exists` if the new file's name is there.
    pub(crate) fn copy_dasd(
        self: &Arc<Self>,
        req: &DasdCopy,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        let from = self.existing_file(&req.from, "from")?;
        let shadows = req
            .shadow
            .as_ref()
            .map(|s| self.shadows(s, "shadow"))
            .transpose()?;
        let to = self.new_file(&req.to, "to")?;
        let mut files = vec![&from];
        if let Some(s) = &shadows {
            files.extend(&s.files);
        }
        for f in files.iter().chain([&&to]) {
            self.not_held(&f.path, &f.shown())?;
        }
        self.attached(&files, true, "a device of the CPC writes it: no copy")?;
        drop(self.locked(&from.path, &from.shown(), Lock::Shared)?);
        // The new image's format: by the volume's, which the tool reads.
        let format = req
            .format
            .as_ref()
            .map(|f| {
                ImageFormat::parse(f.name())
                    .ok_or_else(|| invalid("format", "ckd, cckd, cckd64, fba or cfba"))
            })
            .transpose()?;
        let compress = req
            .compress
            .as_ref()
            .map(|c| ferrite_dasd::compression(c.name()))
            .transpose()
            .map_err(|e| invalid("compress", e))?;
        let request = CopyRequest {
            from: from.path.clone(),
            to: to.path.clone(),
            shadow: shadows.as_ref().map(|s| s.template.path.clone()),
            format,
            compress,
        };
        let mut named = files.clone();
        named.push(&to);
        if let Some(s) = &shadows {
            named.push(&s.template);
        }
        let mut lines = Lines::new(named);
        lines
            .messages
            .extend(super::long_path(&to.shown(), &to.path));
        let mut held = files.clone();
        held.push(&to);
        self.dasd_job("copyDasd", &to, &held, origin, move |_, _| {
            let dir = request.to.parent().unwrap_or(Path::new(""));
            let made = match dirs_on_disk(dir) {
                Ok(made) => made,
                Err(e) => {
                    let problem = lines.failed(&e, dir);
                    return Outcome::Failed(problem, lines.messages);
                }
            };
            match ferrite_dasd::copy(&request, &mut |l| lines.line(l)) {
                Ok(()) => Outcome::Succeeded(lines.messages),
                Err(why) => {
                    super::unmake_dirs(&made);
                    Outcome::Failed(lines.failed(&why, dir), lines.messages)
                }
            }
        })
    }
}

/// Makes the directory of a new volume and those above it that are not
/// there ([`super::make_dirs`]), their names on the host's disk: the volume
/// is found again after a failure of the host.
fn dirs_on_disk(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let made = super::make_dirs(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Err(e) = made.iter().try_for_each(|d| ferrite_dasd::sync_name(d)) {
        super::unmake_dirs(&made);
        return Err(e);
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_fits_its_device_type() {
        assert_eq!(
            format_of(Some(&DasdFormat::Cckd64), true).unwrap(),
            Some(ImageFormat::Cckd64)
        );
        assert_eq!(
            format_of(Some(&DasdFormat::Cfba), false).unwrap(),
            Some(ImageFormat::Cfba)
        );
        assert_eq!(format_of(None, true).unwrap(), None);
        for (f, ckd) in [(DasdFormat::Fba, true), (DasdFormat::Ckd, false)] {
            let p = format_of(Some(&f), ckd).unwrap_err();
            assert_eq!(p.status, Some(422), "{f:?}");
        }
    }

    /// The API's FBA device types are those the tool does not size in
    /// cylinders: the fake SE takes a type's kind from the API
    /// (`DasdType::is_fba`), this SE from the tool (D246 step 4).
    #[test]
    fn the_api_and_the_tool_agree_on_fba() {
        for t in api::DasdType::KNOWN {
            assert_eq!(
                api::DasdType((*t).into()).is_fba(),
                ferrite_dasd::device_type(t).is_none(),
                "{t}"
            );
        }
    }

    #[test]
    fn the_lines_name_the_libraries_paths() {
        let named = [
            Named {
                path: PathBuf::from("/h/cpcs/C/mvs/A.cckd"),
                library: Library::Cpc,
                name: "mvs/A.cckd".into(),
            },
            Named {
                path: PathBuf::from("/h/cpcs/C/mvs/A.cckd.new"),
                library: Library::Shared,
                name: "A.cckd.new".into(),
            },
        ];
        let mut lines = Lines::new(&named);
        lines.line("/h/cpcs/C/mvs/A.cckd.new: from /h/cpcs/C/mvs/A.cckd".into());
        lines.line("/h/cpcs/C/mvs/A.cckd: warning: free space".into());
        lines.line("/h/cpcs/C/mvs/A.cckd: error: track 0 1".into());
        let m = &lines.messages;
        assert_eq!(m[0].text, "shared:A.cckd.new: from mvs/A.cckd");
        assert_eq!(m[0].id, "FE0821I");
        assert_eq!(m[1].id, "FE0822W");
        assert_eq!(m[2].id, "FE0823E");
        assert_eq!(m[2].text, "mvs/A.cckd: error: track 0 1");
        let p = lines.failed("/h/cpcs/C/mvs/A.cckd: broken", Path::new("/h"));
        assert_eq!(p.detail.as_deref(), Some("mvs/A.cckd: broken"));
        assert_eq!(p.message_id.as_deref(), Some("FE0824E"));
    }
}
