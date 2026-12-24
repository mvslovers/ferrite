//! The CPC's own tasks and reads as the fake SE does them (D246 step 2):
//! power-on, a power-on reset, power-off and deactivate as jobs, the SE's
//! settings for the CPC (`changeCpcSettings`), the images, a device, the
//! log ([`World::log`]) and a job cancelled, each answered and refused as
//! the real SE does, in its order, where a client's test needs it (D246
//! step 2).

use ferrite_http::head::RequestHead;
use ferrite_se_api::{
    AddImage, CheckSystemRequest, CpcSettings, CpcStateName, CpuStateName, FieldError, JobState,
    LogQuery, Operation, PathParams, Pointer, PowerOffRequest, PowerOnResetRequest, Problem,
    ProblemType, Query, RemoveImageQuery, Severity, System, SystemCheck, SystemSource,
};

use crate::{
    Effect, Reply, World, accepted, body, iocds, job, json,
    machine::{is_reset, no_process},
    not_found, param, problem, refuse, required,
};

/// The operations of this module, answered; `None` for another.
pub(crate) fn handle(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Option<Reply> {
    let cpc = param(params, "cpc").to_owned();
    let reply = match op.id {
        "powerOn" => power_on(world, op, &cpc, head, fails),
        "powerOnReset" => power_on_reset(world, op, &cpc, head, raw, fails),
        "powerOff" | "deactivate" => power_off(world, op, &cpc, head, raw, fails),
        "changeCpcSettings" => settings(world, &cpc, raw),
        "listImages" => match world.cpc(&cpc) {
            Some(c) => json(200, &c.images.clone().unwrap_or_default()),
            None => not_found(format!("no CPC {cpc}")),
        },
        "checkSystem" => match required::<CheckSystemRequest>(raw) {
            _ if world.cpc(&cpc).is_none() => not_found(format!("no CPC {cpc}")),
            Ok(request) => check_system(world, &request.system),
            Err(reply) => reply,
        },
        "fetchRelease" => fetch_release(world, op, param(params, "system"), head, fails),
        "addImage" => add_image(world, op, &cpc, head, raw, fails),
        "removeImage" => remove_image(world, op, params, query, head, fails),
        "getDevice" => {
            let device = param(params, "device");
            // As the real SE: without an IOCDS in use there is nothing to
            // find the device in, which is not that it is not there.
            match world.cpc(&cpc) {
                None => return Some(not_found(format!("no CPC {cpc}"))),
                Some(c) if !is_reset(c) => return Some(no_process()),
                Some(_) => {}
            }
            match world.device(&cpc, device) {
                Some(d) => json(200, d),
                None => not_found(format!("device {device} is not in the IOCDS in use")),
            }
        }
        "getLog" => log(world, &cpc, query),
        "cancelJob" => cancel(world, param(params, "job")),
        _ => return None,
    };
    Some(reply)
}

/// The check of a system the fake lists: the answer the test set, else
/// one without a line; 404 for another system, or one that is unusable.
fn check_system(world: &World, name: &str) -> Reply {
    match usable(world, name) {
        Ok(system) => json(200, &checked(world, system)),
        Err(reply) => reply,
    }
}

/// A system the fake lists, and can use; 404 otherwise.
fn usable<'a>(world: &'a World, name: &str) -> Result<&'a System, Reply> {
    let Some(system) = world.systems.iter().find(|s| s.name == name) else {
        return Err(not_found(format!(
            "no system {name}: listSystems lists them"
        )));
    };
    match &system.unusable {
        Some(why) => Err(not_found(format!(
            "the system {name} cannot be used: {why}"
        ))),
        None => Ok(system),
    }
}

/// The check of a system: the test's, else one without a line.
fn checked(world: &World, system: &System) -> SystemCheck {
    let set = world.system_checks.iter().find(|c| c.system == system.name);
    set.cloned().unwrap_or_else(|| SystemCheck {
        system: system.name.clone(),
        version: system.version.clone(),
        slot: Some("A0".into()),
        ..SystemCheck::default()
    })
}

/// Why an image cannot change now: 404 for no CPC, 409 `wrong-state` for
/// one with power, and 409 `object-busy`.
fn unchangeable(world: &mut World, cpc: &str) -> Option<Reply> {
    let Some(c) = world.cpc(cpc) else {
        return Some(not_found(format!("no CPC {cpc}")));
    };
    if c.state != CpcStateName::NoPower {
        let detail = format!("the CPC is powered on ({}): power it off first", c.state);
        return Some(refuse(ProblemType::WrongState, 409, detail));
    }
    busy(world, cpc)
}

/// A system put on the CPC as its image, refused in the real SE's order:
/// 422 for the body, 404 for the CPC, 409 with power or a job, 409 `exists` for a CPC with an image of a system, 404 for the
/// system, 422 `hardware-mismatch` with the check, and 409
/// `release-missing` for one whose bases are not placed and that is no
/// release on the SE's host.
fn add_image(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Reply {
    let request: AddImage = match required(raw) {
        Ok(r) => r,
        Err(reply) => return reply,
    };
    if let Some(reply) = unchangeable(world, cpc) {
        return reply;
    }
    let images = world.cpc(cpc).and_then(|c| c.images.clone());
    if let Some(i) = images.iter().flatten().find(|i| i.system.is_some()) {
        return refuse(
            ProblemType::Exists,
            409,
            format!(
                "the CPC has the image {} already: take it off first (removeImage)",
                i.name
            ),
        );
    }
    let system = match usable(world, &request.system) {
        Ok(s) => s.clone(),
        Err(reply) => return reply,
    };
    let check = checked(world, &system);
    if check.errors > 0 {
        return problem(Problem {
            detail: Some(format!("{} does not fit the CPC {cpc}", system.name)),
            check: Some(Box::new(check)),
            ..Problem::new(ProblemType::HardwareMismatch, 422)
        });
    }
    let there = system.placed == Some(true)
        || system.source == SystemSource::Release
        || world.releases.contains(&system.name);
    let fetchable = system.fetchable == Some(true);
    let fetch = request.fetch == Some(true) && fetchable;
    if !there && !fetch {
        let way = if fetchable {
            ": have the SE fetch it (fetchRelease, or addImage with `fetch`)"
        } else {
            ""
        };
        return refuse(
            ProblemType::ReleaseMissing,
            409,
            format!(
                "the bases of {} are not placed, and its release is not on the SE's host{way}",
                system.name
            ),
        );
    }
    if !there && let Some(reply) = fetching(world, &system.name) {
        return reply;
    }
    let image = request
        .image
        .or(system.image)
        .unwrap_or_else(|| cpc.to_owned())
        .to_ascii_uppercase();
    let effect = Effect::AddImage {
        cpc: cpc.into(),
        image,
        system: system.name,
        version: system.version,
        fetched: !there,
    };
    job(world, op, cpc, head, effect, fails)
}

/// 409 `object-busy` while a job fetches the release of `system`.
fn fetching(world: &World, system: &str) -> Option<Reply> {
    let job = world.jobs.iter().find(|j| {
        matches!(j.state, JobState::Running | JobState::Cancelling)
            && j.operation == "fetchRelease"
            && j.target.as_deref() == Some(&format!("/api/v1/systems/{system}"))
    })?;
    Some(problem(Problem {
        detail: Some(format!(
            "the job {} fetches the release of {system}: wait for its end",
            job.id
        )),
        job: Some(job.id.clone()),
        ..Problem::new(ProblemType::ObjectBusy, 409)
    }))
}

/// A release fetched to the SE's host ([`World::releases`]), refused in
/// the real SE's order: 404 for the system, 409 `wrong-state` for one not
/// `fetchable`, `exists` for one that is there, and `object-busy`.
fn fetch_release(
    world: &mut World,
    op: &Operation,
    system: &str,
    head: &RequestHead,
    fails: Option<Problem>,
) -> Reply {
    let fetchable = match usable(world, system) {
        Ok(s) => s.fetchable == Some(true),
        Err(reply) => return reply,
    };
    if !fetchable {
        return refuse(
            ProblemType::WrongState,
            409,
            format!(
                "the SE fetches the release of a system built into ferrite, and {system} is none"
            ),
        );
    }
    if world.releases.iter().any(|r| r == system) {
        return refuse(
            ProblemType::Exists,
            409,
            format!("downloads/{system}: there already; remove it to fetch the release again"),
        );
    }
    if let Some(reply) = fetching(world, system) {
        return reply;
    }
    let cpc = world.cpcs.first().map(|c| c.name.clone());
    let cpc = cpc.unwrap_or_default();
    let effect = Effect::Fetch {
        cpc: cpc.clone(),
        system: system.into(),
    };
    job(world, op, &cpc, head, effect, fails)
}

/// An image taken off the CPC, refused in the real SE's order: 404 for the
/// CPC and the image, 422 for the query, 409 with power or a job, 409
/// `wrong-state` for the CPC's own image, and 409 `has-shadows` with the
/// files ([`World::image_shadows`], [`World::image_files`]) without
/// `discard_changes`.
fn remove_image(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query: &str,
    head: &RequestHead,
    fails: Option<Problem>,
) -> Reply {
    let (cpc, name) = (param(params, "cpc"), param(params, "image"));
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    let mut images = c.images.iter().flatten();
    let Some(image) = images.find(|i| i.name.eq_ignore_ascii_case(name)).cloned() else {
        return not_found(format!("no image {name} of {cpc}"));
    };
    let discard = match RemoveImageQuery::parse(query) {
        Ok(q) => q.discard_changes == Some(true),
        Err(errors) => return problem(Problem::invalid(errors)),
    };
    if let Some(reply) = unchangeable(world, cpc) {
        return reply;
    }
    let name = image.name;
    if image.system.is_none() {
        return refuse(
            ProblemType::WrongState,
            409,
            format!("{name} is the CPC's own image, with no system put on it: nothing to take off"),
        );
    }
    let (shadows, files) = (&world.image_shadows, &world.image_files);
    if !(discard || shadows.is_empty() && files.is_empty()) {
        let named = |files: &Vec<String>| (!files.is_empty()).then(|| files.clone().into());
        return problem(Problem {
            detail: Some(format!(
                "the image {name} has {} shadow files and {} other files: discard_changes=true \
                 removes them with it",
                shadows.len(),
                files.len()
            )),
            shadows: named(shadows),
            files: named(files),
            ..Problem::new(ProblemType::HasShadows, 409)
        });
    }
    let effect = Effect::RemoveImage {
        cpc: cpc.into(),
        image: name,
    };
    job(world, op, cpc, head, effect, fails)
}

/// 409 `object-busy` while a job of the CPC runs.
fn busy(world: &mut World, cpc: &str) -> Option<Reply> {
    let job = world.cpc(cpc)?.busy_job.clone()?;
    Some(problem(Problem {
        detail: Some(format!("{cpc} is busy with job {job}")),
        job: Some(job),
        ..Problem::new(ProblemType::ObjectBusy, 409)
    }))
}

/// Whether a system runs on the CPC: a CPU operating, not in a disabled
/// wait (D183).
fn system_up(world: &mut World, cpc: &str) -> bool {
    world.cpc(cpc).is_some_and(|c| {
        c.images.iter().flatten().any(|i| {
            i.cpus
                .iter()
                .any(|u| u.state == CpuStateName::Operating && u.disabled_wait != Some(true))
        })
    })
}

/// Whether the reset profile `name` exists: `default` always, another
/// as its file ([`World::files`]).
fn reset_profile(world: &World, cpc: &str, name: &str) -> bool {
    name == "default"
        || world
            .files
            .contains_key(&format!("{cpc}/profiles/reset/{name}"))
}

/// Power-on: the CPC process starts, powered and not reset; 409
/// `wrong-state` where it runs.
fn power_on(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    fails: Option<Problem>,
) -> Reply {
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    if c.state != CpcStateName::NoPower {
        return refuse(
            ProblemType::WrongState,
            409,
            format!("{cpc} is powered ({})", c.state),
        );
    }
    if let Some(reply) = busy(world, cpc) {
        return reply;
    }
    let effect = Effect::PowerOn { cpc: cpc.into() };
    job(world, op, cpc, head, effect, fails)
}

/// Whether `name` can name a profile: letters, digits, `-`, `_` and
/// `.`, not `.` first, as the real SE's rule.
fn profile_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// A power-on reset with the reset profile (default the CPC's
/// activation profile) and its IOCDS slot or the request's, refused in
/// the real SE's order: 422 for a name that is no profile's or no slot's,
/// 404 for a reset profile that does not exist and for a slot named
/// without its IOCDS or source, 409 `wrong-state` without power,
/// `object-busy` while a job of the CPC runs, and `system-operating`
/// while a system runs and the request does not force it.
fn power_on_reset(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Reply {
    let request: PowerOnResetRequest = match body(raw) {
        Ok(r) => r,
        Err(reply) => return reply,
    };
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    let profile = request
        .reset_profile
        .clone()
        .or_else(|| c.activation_profile.clone())
        .unwrap_or_else(|| "default".into());
    if !profile_name(&profile) {
        return problem(Problem::invalid(vec![FieldError::member(
            &Pointer::root().child("reset_profile"),
            "not a profile's name",
        )]));
    }
    if let Some(slot) = &request.iocds
        && !iocds::slot_name(slot)
    {
        return problem(Problem::invalid(vec![FieldError::member(
            &Pointer::root().child("iocds"),
            "not an IOCDS slot's name: 1 to 8 letters and digits, as A0",
        )]));
    }
    if !reset_profile(world, cpc, &profile) {
        return not_found(format!("no reset profile {profile} of {cpc}"));
    }
    let slot = match &request.iocds {
        Some(slot) if !iocds::held(world, cpc, slot) => {
            return not_found(format!(
                "IOCDS slot {slot}: there is neither iocds/{slot}.iocds nor its source \
                 iocds/{slot}.iocp"
            ));
        }
        Some(slot) => slot.clone(),
        None => iocds::profile_slot(world, cpc, &profile),
    };
    if world
        .cpc(cpc)
        .is_some_and(|c| c.state == CpcStateName::NoPower)
    {
        return refuse(
            ProblemType::WrongState,
            409,
            "the CPC has no power: power it on first".into(),
        );
    }
    if let Some(reply) = busy(world, cpc) {
        return reply;
    }
    if system_up(world, cpc) && request.force != Some(true) {
        return refuse(
            ProblemType::SystemOperating,
            409,
            "a system is up: a CPU operates and is not in a disabled wait".into(),
        );
    }
    let effect = Effect::PowerOnReset {
        cpc: cpc.into(),
        profile,
        iocds: Some(slot),
    };
    job(world, op, cpc, head, effect, fails)
}

/// Power-off and deactivate (D183), as the real SE's: 409 `wrong-state`
/// without power, `system-operating` while a system runs and the request
/// does not force it; never `object-busy`: the job the CPC is busy with
/// ends, cancelled (D240 Q3), and the power-off makes the CPC busy.
fn power_off(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Reply {
    let request: PowerOffRequest = match body(raw) {
        Ok(r) => r,
        Err(reply) => return reply,
    };
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    if c.state == CpcStateName::NoPower {
        return refuse(ProblemType::WrongState, 409, "the CPC has no power".into());
    }
    let busy = c.busy_job.clone();
    if system_up(world, cpc) && request.force != Some(true) {
        return refuse(
            ProblemType::SystemOperating,
            409,
            "a system is up: a CPU operates and is not in a disabled wait; power off with \
             force to end it"
                .into(),
        );
    }
    if let Some(id) = busy {
        world.cancelled(&id);
    }
    let effect = Effect::PowerOff { cpc: cpc.into() };
    job(world, op, cpc, head, effect, fails)
}

/// The SE's settings for the CPC, the members given: an empty
/// description removes it, and an activation profile must be a reset
/// profile that exists (422 at `/activation_profile`). The CPC's status
/// is an event where they change.
fn settings(world: &mut World, cpc: &str, raw: &[u8]) -> Reply {
    let request: CpcSettings = match body(raw) {
        Ok(r) => r,
        Err(reply) => return reply,
    };
    if world.cpc(cpc).is_none() {
        return not_found(format!("no CPC {cpc}"));
    }
    if let Some(p) = &request.activation_profile
        && !reset_profile(world, cpc, p)
    {
        return problem(Problem::invalid(vec![FieldError::member(
            &Pointer::root().child("activation_profile"),
            format!("no reset profile {p}"),
        )]));
    }
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    let before = c.clone();
    if let Some(d) = request.description {
        c.description = (!d.is_empty()).then_some(d);
    }
    if let Some(l) = request.lockout_disruptive_tasks {
        c.lockout_disruptive_tasks = Some(l);
    }
    if let Some(p) = request.activation_profile {
        c.activation_profile = Some(p);
    }
    let shown = c.clone();
    if shown != before {
        world.status(cpc);
    }
    json(200, &shown)
}

/// A severity's rank: I < W < E < F; one not known, below them all.
fn rank(s: &Severity) -> u8 {
    match s {
        Severity::Info => 1,
        Severity::Warning => 2,
        Severity::Error => 3,
        Severity::Fatal => 4,
        Severity::Unknown(_) => 0,
    }
}

/// The CPC's log ([`World::log`]): the entries at or after `since` (the
/// times compared as text, RFC 3339 in one zone), of `severity` or
/// worse, the `last` of them.
fn log(world: &mut World, cpc: &str, query: &str) -> Reply {
    let q = match LogQuery::parse(query) {
        Ok(q) => q,
        Err(errors) => return problem(Problem::invalid(errors)),
    };
    if world.cpc(cpc).is_none() {
        return not_found(format!("no CPC {cpc}"));
    }
    let least = q.severity.as_ref().map_or(0, rank);
    let mut entries: Vec<_> = world
        .log
        .iter()
        .filter(|(c, _)| c == cpc)
        .map(|(_, m)| m)
        .filter(|m| {
            q.since
                .as_deref()
                .is_none_or(|s| m.time.as_deref().is_some_and(|t| t >= s))
        })
        .filter(|m| rank(&m.severity) >= least)
        .collect();
    if let Some(last) = q.last {
        let from = entries.len().saturating_sub(last as usize);
        entries.drain(..from);
    }
    json(200, &entries)
}

/// Cancels the job `id`: a running one ends at once, cancelled, its
/// effect not done (202, no body), where its operation can be cancelled
/// ([`Effect::cancellable`]); 404 for a job the SE does not know, 409
/// `wrong-state` for one that has ended and for one that cannot be
/// cancelled, as the real SE's. The real SE's job is cancelling until
/// its script stops; the fake SE's ends at once.
fn cancel(world: &mut World, id: &str) -> Reply {
    let Some((state, operation)) = world
        .jobs
        .iter()
        .find(|j| j.id == id)
        .map(|j| (j.state.clone(), j.operation.clone()))
    else {
        return not_found(format!("no job {id}"));
    };
    if !matches!(state, JobState::Running | JobState::Cancelling) {
        return refuse(
            ProblemType::WrongState,
            409,
            format!("job {id} has ended ({state})"),
        );
    }
    let Some(p) = world.pending.iter().find(|p| p.id == id) else {
        return refuse(ProblemType::WrongState, 409, format!("job {id} is ending"));
    };
    if !p.effect.cancellable() {
        return refuse(
            ProblemType::WrongState,
            409,
            format!("a {operation} cannot be cancelled"),
        );
    }
    world.cancelled(id);
    accepted()
}
