//! The CPC's own tasks, which no command of `ferrite run` names (D246
//! step 2): power-on, a power-on reset (`por`) and deactivate as jobs,
//! waited for as `activate` is and not done where a message of the job
//! carries an error; the lockout of the CPC's disruptive tasks; and a job
//! cancelled. A disruptive task passes the console's guard first (D240
//! Q2); `lockout off` is how the user lifts it, and is no task.

use ferrite_se_api::{CpcSettings, DeactivateRequest, PowerOnResetRequest};
use ferrite_se_client::{Client, Request};
use serde_json::Value;

use crate::args::Args;
use crate::commands::{answer, guard, job_request, op, record, yes_no};
use crate::outcome::{End, Fail};

/// `power-on <cpc>`: the CPC has power; its process starts with the
/// power-on reset.
pub fn power_on(c: &Client, args: &Args, cpc: &str) -> Result<End, Fail> {
    let task = op("powerOn");
    guard(c, cpc, task, false)?;
    job_request(c, Ok(Request::operation(task, &[cpc])), args)
}

/// `por <cpc>`: a power-on reset, with the reset profile, the IOCDS slot
/// and the force the request names.
pub fn por(c: &Client, args: &Args, cpc: &str, request: &PowerOnResetRequest) -> Result<End, Fail> {
    let task = op("powerOnReset");
    guard(c, cpc, task, false)?;
    let r = Request::operation(task, &[cpc]).json(request);
    job_request(c, r, args)
}

/// `deactivate <cpc>`: the CPC's images ended and its power off, forced
/// where a system runs.
pub fn deactivate(
    c: &Client,
    args: &Args,
    cpc: &str,
    request: &DeactivateRequest,
) -> Result<End, Fail> {
    let task = op("deactivate");
    guard(c, cpc, task, false)?;
    let r = Request::operation(task, &[cpc]).json(request);
    job_request(c, r, args)
}

/// `lockout <cpc> on|off`: the SE's setting, as the CPC then has it.
pub fn lockout(c: &Client, cpc: &str, on: bool) -> Result<End, Fail> {
    let settings = CpcSettings {
        lockout_disruptive_tasks: Some(on),
        ..CpcSettings::default()
    };
    let id = "changeCpcSettings";
    let r = Request::operation(op(id), &[cpc]).json(&settings);
    let (state, value): (ferrite_se_api::Cpc, Value) = answer(c, r, id)?;
    let locked = state.lockout_disruptive_tasks;
    let table = match locked {
        Some(true) => format!("{}: disruptive tasks locked out\n", state.name),
        Some(false) => format!("{}: disruptive tasks not locked out\n", state.name),
        None => format!("{}: the lockout is not shown\n", state.name),
    };
    let plain = record(&[state.name.clone(), yes_no(locked)]);
    Ok(End::ok(value, table, plain))
}

/// `cancel <job>`: the SE is asked to cancel the job (202); its end is
/// the job's, which `job` reads.
pub fn cancel(c: &Client, job: &str) -> Result<End, Fail> {
    let response = c.send(Request::operation(op("cancelJob"), &[job]))?;
    Ok(End::ok(
        Value::Null,
        format!("job {job}: cancel asked; ferritectl job {job} reads its end\n"),
        record(&[job.to_owned(), "cancelling".into()]),
    )
    .with("status", response.status))
}
