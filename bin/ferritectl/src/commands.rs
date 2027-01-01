//! The commands: their requests through `se-client`, and their results
//! rendered for a person and for a script.

use std::io::IsTerminal;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ferrite_hmc::inventory::same;
use ferrite_se_api::{
    Console, ConsoleBackend, ConsoleLine, Cpc, CpcSummary, CpuAddress, CpuState, Image, Job,
    JobState, ListJobsQuery, Operation, ProblemType, Severity, SinceQuery, operation,
};
use ferrite_se_client::{Client, Options, Request};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::args::{Args, Command, Format, ImageOrder};
use crate::orders::image_of;
use crate::outcome::{End, Fail, NOT_SENT, Outcome, SHOWS};
use crate::reach::{Known, Places, Reached, SeFrom};
use crate::{config, images, lists, media, stream, tasks};

/// The first pause between two looks at a running job; it doubles up to
/// [`POLL_MAX`].
const POLL_FIRST: Duration = Duration::from_millis(50);
/// The longest pause between two looks at a running job.
const POLL_MAX: Duration = Duration::from_secs(1);

/// The client of the SE `se`.
fn client(args: &Args, se: &Reached) -> Client {
    Client::new(
        Arc::new(se.tcp()),
        Options {
            acting_user: args.user.clone(),
            token: se.token.clone(),
            ..Options::default()
        },
    )
}

/// Runs the command at the SE `se`.
pub fn run(args: &Args, se: &Reached) -> End {
    let client = client(args, se);
    named(&client, args, se)
        .and_then(|cpc| at(&client, args, se, cpc.as_deref()))
        .unwrap_or_else(|end| *end)
}

/// Runs the command at the CPC `cpc`; none for the SE's own command.
fn at(client: &Client, args: &Args, se: &Reached, cpc: Option<&str>) -> Result<End, Fail> {
    let only = cpc;
    let cpc = cpc.unwrap_or_default();
    match &args.command {
        Command::Help
        | Command::Build
        | Command::DoHelp(_)
        | Command::Login { .. }
        | Command::Logout { .. } => {
            unreachable!("answered before an SE is looked up")
        }
        Command::List => list(client, &se.address),
        Command::Status => status(client, cpc, se.alias.as_deref()),
        Command::Activate { request } => guard(client, cpc, op("activate"), false).and_then(|()| {
            let r = Request::operation(op("activate"), &[cpc]).json(request);
            job_request(client, r, args)
        }),
        Command::Load { image, request } => guard(client, cpc, op("load"), false).and_then(|()| {
            let image = match image {
                Some(i) => i.clone(),
                None => image_of(client, cpc)?,
            };
            let r = Request::operation(op("load"), &[cpc, &image]).json(request);
            job_request(client, r, args)
        }),
        Command::Console {
            device,
            since,
            lines,
            follow: false,
            ..
        } => console(client, cpc, device.as_deref(), *since, *lines, args.format),
        Command::Console {
            device,
            since,
            instance,
            lines,
            follow: true,
        } => stream::follow(
            client,
            args.format,
            cpc,
            device.as_deref(),
            *since,
            instance.as_deref(),
            *lines,
        ),
        Command::Do { planned, whole, .. } => {
            // Where the first word was no CPC of the SE, it is the line's.
            let planned = match whole {
                Some(whole) if only != args.cpc.as_deref() => whole,
                _ => planned,
            };
            crate::orders::run(client, args, cpc, planned)
        }
        Command::Job { id } => job(client, id),
        Command::Jobs { request_id } => jobs(client, request_id.clone()),
        Command::PowerOn => tasks::power_on(client, args, cpc),
        Command::Por { request } => tasks::por(client, args, cpc, request),
        Command::Deactivate { request } => tasks::deactivate(client, args, cpc, request),
        Command::Lockout { on } => tasks::lockout(client, cpc, *on),
        Command::Cancel { job } => tasks::cancel(client, job),
        Command::Devices { device } => lists::devices(client, cpc, device.as_deref()),
        Command::Consoles => lists::consoles(client, cpc),
        Command::Cpus { image } => lists::cpus(client, cpc, image.as_deref()),
        Command::Images { order } => match order {
            ImageOrder::List => lists::images(client, cpc),
            ImageOrder::Check(system) => lists::check_system(client, cpc, system),
            ImageOrder::New(request) => images::put_on(client, args, cpc, request),
            ImageOrder::Remove { image, discard } => {
                images::take_off(client, args, cpc, image, *discard)
            }
        },
        Command::Systems { fetch: None } => lists::systems(client),
        Command::Systems {
            fetch: Some(system),
        } => images::fetch(client, args, system),
        Command::Messages { delete } => lists::messages(client, cpc, *delete),
        Command::Log { query } => lists::log(client, cpc, query),
        Command::Version => lists::version(client),
        Command::Host => lists::host(client),
        Command::Events {
            topics,
            since,
            instance,
        } => stream::events(
            client,
            args.format,
            only,
            topics,
            *since,
            instance.as_deref(),
        ),
        Command::Config { order } => config::run(client, args, cpc, order),
        Command::Media { order } => media::run(client, args, cpc, order),
    }
}

/// The CPC the command goes to at the SE `se`; none for the SE's own
/// command that names none. One left out is the SE's only CPC (D251 M5).
/// One that is named with the SE's own command is a check where the SE is
/// named as well: another SE's job of that number is not cancelled. A
/// first word of `do` that can be the command's too is the CPC only where
/// the SE has one of that name.
fn named(c: &Client, args: &Args, se: &Reached) -> Result<Option<String>, Fail> {
    let own = args.command.of_the_se();
    let typed = matches!(se.from, SeFrom::Option | SeFrom::Environment);
    let both = matches!(args.command, Command::Do { whole: Some(_), .. });
    let asked = own && !matches!(args.command, Command::Events { .. }) || both;
    match &args.cpc {
        None if own => return Ok(None),
        Some(cpc) if !typed || !asked => return Ok(Some(cpc.clone())),
        _ => {}
    }
    let (cpcs, _): (Vec<CpcSummary>, _) = get(c, "listCpcs", &[], None)
        .map_err(|end| unsent(end, "the read of the SE's CPCs failed"))?;
    let names: Vec<&str> = cpcs.iter().map(|c| c.name.as_str()).collect();
    // In any case, as the SE finds it; a word that can be the command's too
    // only as written, so that `do store status` is no CPC STORE's status.
    let its = args.cpc.as_ref().and_then(|cpc| {
        let exact = names.iter().find(|n| *n == cpc);
        exact.or_else(|| names.iter().find(|n| !both && same(n, cpc)))
    });
    if let Some(its) = its {
        return Ok(Some((*its).to_owned()));
    }
    match (args.cpc.as_ref().filter(|_| !both), &names[..]) {
        (Some(cpc), names) => Err(Box::new(End::fail(
            Outcome::Refused,
            format!(
                "refused, not sent: the SE {} has no CPC {cpc} (it has {})",
                se.address,
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            ),
        ))),
        (None, [one]) => Ok(Some((*one).to_owned())),
        (None, []) => Err(Box::new(End::fail(
            Outcome::Refused,
            format!("refused, not sent: the SE {} has no CPC", se.address),
        ))),
        (None, more) => Err(Box::new(End::fail(
            Outcome::Usage,
            format!(
                "no CPC is named, and the SE {} has several: {}",
                se.address,
                more.join(", ")
            ),
        ))),
    }
}

/// The end of a read before a command, where its answer was lost: the
/// command itself was not sent, as `what` says.
pub(crate) fn unsent(mut end: Fail, what: &str) -> Fail {
    if end.outcome == Outcome::Unknown {
        end.outcome = Outcome::NotSent;
        end.message = Some(format!(
            "not sent, nothing done: {what}: {}",
            end.message.as_deref().unwrap_or_default()
        ));
    }
    end
}

/// An operation of the table, by its operationId.
pub(crate) fn op(id: &str) -> &'static Operation {
    operation(id).expect("an operation of se-api's table")
}

/// The console's guard (D240 Q2): a disruptive task is not sent while
/// the CPC's disruptive tasks are locked out, which the SE itself does
/// not refuse; the user turns the setting off to do it. `cpu_named`:
/// the task names a CPU (`do <cpc> stop 1`), which makes a start or a
/// stop not disruptive. Where the CPC cannot be read, the task is not
/// sent either.
pub(crate) fn guard(c: &Client, cpc: &str, task: &Operation, cpu_named: bool) -> Result<(), Fail> {
    if !task.disruptive(cpu_named) {
        return Ok(());
    }
    let (state, _): (Cpc, Value) = get(c, "getCpc", &[cpc], None).map_err(|end| {
        let what = format!("{} needs {cpc}'s lockout, and its read failed", task.id);
        unsent(end, &what)
    })?;
    if state.lockout_disruptive_tasks == Some(true) {
        return Err(End::fail(
            Outcome::Refused,
            format!(
                "refused, not sent: {cpc}'s disruptive tasks are locked out \
                 (lockout_disruptive_tasks), and {} is one",
                task.id
            ),
        )
        .into());
    }
    Ok(())
}

/// A GET of an operation, as the SE's JSON and as the API's type: an
/// answer that is not of the type is not the API's.
pub(crate) fn get<T: DeserializeOwned>(
    c: &Client,
    id: &str,
    values: &[&str],
    query: Option<&dyn Fn(Request) -> Request>,
) -> Result<(T, Value), Fail> {
    let mut request = Request::operation(op(id), values);
    if let Some(q) = query {
        request = q(request);
    }
    answer(c, Ok(request), id)
}

/// A request of the operation `id` and its answer, as the SE's JSON and
/// as the API's type: an answer that is not of the type is not the API's.
pub(crate) fn answer<T: DeserializeOwned>(
    c: &Client,
    request: Result<Request, ferrite_se_client::Error>,
    id: &str,
) -> Result<(T, Value), Fail> {
    let response = c.send(request?)?;
    let value: Value = response.json()?;
    let typed = serde_json::from_value(value.clone()).map_err(|e| {
        End::fail(
            Outcome::Invalid,
            format!("an answer not of the API ({}): {id}: {e}", response.status),
        )
        .with("status", response.status)
    })?;
    Ok((typed, value))
}

/// Aligned columns, two spaces apart; the last column is not padded.
pub(crate) fn columns(rows: &[Vec<String>]) -> String {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..n)
        .map(|i| {
            rows.iter()
                .filter_map(|r| r.get(i))
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in rows {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            if i + 1 < row.len() {
                line.push_str(&format!("{cell:<w$}  ", w = widths[i]));
            } else {
                line.push_str(cell);
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// A record of `--plain`: tab-separated, a tab or line end in a field
/// written as a space.
pub(crate) fn record(fields: &[String]) -> String {
    let fields: Vec<String> = fields
        .iter()
        .map(|f| f.replace(['\t', '\n', '\r'], " "))
        .collect();
    format!("{}\n", fields.join("\t"))
}

/// An optional field: `-` when absent.
pub(crate) fn or_dash<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |v| v.to_string())
}

pub(crate) fn yes_no(v: Option<bool>) -> String {
    or_dash(v.map(|b| if b { "yes" } else { "no" }))
}

/// An optional measure to one decimal, as the SE gives utilization and
/// I/O rates (D249 Q4): `-` when absent.
pub(crate) fn tenths(v: Option<f64>) -> String {
    or_dash(v.map(|v| format!("{v:.1}")))
}

fn list(c: &Client, address: &str) -> Result<End, Fail> {
    let (cpcs, value): (Vec<CpcSummary>, _) = get(c, "listCpcs", &[], None)?;
    let rows = cpcs.iter().map(|cpc| listed(&cpc.name, Some(cpc), address));
    Ok(list_end(value, rows.collect()))
}

/// A row of `list`: the CPC by the name `name`, `-` for what is not known.
fn listed(name: &str, cpc: Option<&CpcSummary>, address: &str) -> Vec<String> {
    vec![
        name.to_owned(),
        or_dash(cpc.map(|c| &c.state)),
        yes_no(cpc.and_then(|c| c.exceptions)),
        or_dash(cpc.and_then(|c| c.hardware_messages)),
        address.to_owned(),
    ]
}

fn list_end(value: Value, mut rows: Vec<Vec<String>>) -> End {
    let plain = rows.iter().map(|r| record(r)).collect();
    let head = ["CPC", "STATE", "EXCEPTIONS", "MESSAGES", "SE"];
    rows.insert(0, head.map(str::to_owned).to_vec());
    End::ok(value, columns(&rows), plain)
}

/// `list` without an SE named: every CPC known, each asked of its own SE,
/// all at once (D251 Q2). One whose SE does not answer has its row too, and
/// its reason on standard error.
pub fn list_known(args: &Args, places: Places<'_>) -> Result<End, Fail> {
    let known = Known::all(args, places)?;
    let names = known.listed();
    let asked: Vec<Asked> = thread::scope(|s| {
        let threads: Vec<_> = names
            .iter()
            .map(|name| s.spawn(|| ask(args, &known, name)))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("no panic in the question to an SE"))
            .collect()
    });
    let mut rows = Vec::new();
    let mut values = Vec::new();
    // Whether an SE was reached, whatever it answered.
    let reached = asked.iter().any(|(_, answer)| match answer {
        Ok(_) => true,
        Err(end) => !matches!(end.outcome, Outcome::NotSent | Outcome::Unknown),
    });
    for (name, (address, answer)) in names.iter().zip(asked) {
        let mut value = match answer {
            Ok((cpc, value)) => {
                rows.push(listed(name, Some(&cpc), &address));
                value
            }
            Err(end) => {
                let why = end.message.as_deref().unwrap_or_default();
                let why = why.strip_prefix(NOT_SENT).unwrap_or(why);
                crate::write(std::io::stderr(), &format!("ferritectl: {name}: {why}\n"));
                rows.push(listed(name, None, &address));
                json!({ "error": why })
            }
        };
        // The SE's own name for it, where that is another.
        if value["name"].is_string() && value["name"] != *name {
            value["cpc_name"] = value["name"].take();
        }
        value["name"] = name.clone().into();
        if address != "-" {
            value["se"] = address.into();
        }
        values.push(value);
    }
    let mut end = list_end(Value::Array(values), rows);
    if !reached {
        end.outcome = Outcome::NotSent;
    }
    Ok(end)
}

/// The address of a CPC's SE, `-` where it is not known, and the CPC as
/// that SE lists it.
type Asked = (String, Result<(CpcSummary, Value), Fail>);

/// Asks the SE of the CPC known as `name`.
fn ask(args: &Args, known: &Known<'_>, name: &str) -> Asked {
    let se = match known.reach(name) {
        Ok(se) => se,
        Err(end) => return ("-".into(), Err(end)),
    };
    let its = se.cpc.as_deref().unwrap_or(name);
    let answer = get::<Vec<CpcSummary>>(&client(args, &se), "listCpcs", &[], None);
    let found = answer.and_then(|(cpcs, value)| {
        cpcs.into_iter()
            .enumerate()
            .find(|(_, c)| same(&c.name, its))
            .map(|(i, c)| (c, value[i].clone()))
            .ok_or_else(|| {
                Box::new(End::fail(
                    Outcome::Refused,
                    format!("its SE has no CPC {its}"),
                ))
            })
    });
    let found = found.map_err(|mut end| {
        se.told(&mut end);
        end
    });
    (se.address, found)
}

/// `status`: the CPC `name`, with the name `alias` of its entry too, where
/// that is another.
fn status(c: &Client, name: &str, alias: Option<&str>) -> Result<End, Fail> {
    let (cpc, value): (Cpc, _) = get(c, "getCpc", &[name], None)?;
    let mut table = String::new();
    let mut plain = record(&[
        "cpc".into(),
        cpc.name.clone(),
        cpc.state.to_string(),
        or_dash(cpc.model.as_ref()),
        or_dash(cpc.activation_profile.as_ref()),
        or_dash(cpc.busy_job.as_ref()),
        or_dash(cpc.serial.as_ref()),
    ]);
    let mut facts = vec![vec!["cpc".to_owned(), cpc.name.clone()]];
    if let Some(alias) = alias {
        facts.push(vec!["known as".into(), alias.to_owned()]);
    }
    facts.push(vec!["state".into(), cpc.state.to_string()]);
    if let Some(m) = &cpc.model {
        facts.push(vec!["model".into(), m.clone()]);
    }
    if let Some(s) = &cpc.serial {
        facts.push(vec!["serial".into(), s.clone()]);
    }
    if let Some(p) = &cpc.activation_profile {
        facts.push(vec!["activation profile".into(), p.clone()]);
    }
    if let Some(j) = &cpc.busy_job {
        facts.push(vec!["busy with job".into(), j.clone()]);
    }
    table.push_str(&columns(&facts));
    for image in cpc.images.iter().flatten() {
        table.push('\n');
        image_rendered(&cpc.name, image, None, &mut table, &mut plain);
    }
    Ok(End::ok(value, table, plain))
}

/// An image of the CPC `cpc` and its CPUs, or only the CPU `only`, as
/// `status` renders them: a head and a column of CPUs for a person, an
/// `image` record and a `cpu` record each for a script. A person sees below
/// what a stopped CPU did in its last instruction step.
pub(crate) fn image_rendered(
    cpc: &str,
    image: &Image,
    only: Option<CpuAddress>,
    table: &mut String,
    plain: &mut String,
) {
    plain.push_str(&record(&[
        "image".into(),
        cpc.to_owned(),
        image.name.clone(),
        image.state.to_string(),
        or_dash(image.mode.as_ref()),
        or_dash(image.loaded_from.as_ref()),
        tenths(image.io_rate),
    ]));
    let mut head = format!("image {}: {}", image.name, image.state);
    if let Some(m) = &image.mode {
        head.push_str(&format!(", {m}"));
    }
    if let Some(l) = &image.loaded_from {
        head.push_str(&format!(", loaded with {l}"));
    }
    if let Some(r) = image.io_rate {
        head.push_str(&format!(", {r:.1} io/s"));
    }
    table.push_str(&head);
    table.push('\n');
    let mut rows = vec![cpu_head()];
    let mut steps = String::new();
    for cpu in image
        .cpus
        .iter()
        .filter(|c| only.is_none_or(|a| a == c.address))
    {
        steps.push_str(&step_rendered(cpu));
        let (r, row) = cpu_rendered(cpc, &image.name, cpu);
        plain.push_str(&r);
        rows.push(row);
    }
    table.push_str(&columns(&rows));
    table.push_str(&steps);
}

/// What a CPU did in its last instruction step, for a person; nothing for
/// one whose last stop ended none.
pub(crate) fn step_rendered(cpu: &CpuState) -> String {
    let Some(lines) = &cpu.step else {
        return String::new();
    };
    let mut s = format!("CPU {}, last step:\n", cpu.address);
    for l in lines {
        s.push_str(&format!("  {l}\n"));
    }
    s
}

/// The head of a column of CPUs, as `status` and `cpus` write them.
pub(crate) fn cpu_head() -> Vec<String> {
    vec!["CPU".into(), "STATE".into(), "UTIL%".into(), "PSW".into()]
}

/// A CPU of the image `image` of the CPC `cpc`, as `status` and `cpus`
/// write it: its `cpu` record for a script, and its row for a person, its
/// state with `(wait)` or `(disabled wait)` and its utilization of the
/// SE's last second (D249 Q4).
pub(crate) fn cpu_rendered(cpc: &str, image: &str, cpu: &CpuState) -> (String, Vec<String>) {
    let mut state = cpu.state.to_string();
    if cpu.disabled_wait == Some(true) {
        state.push_str(" (disabled wait)");
    } else if cpu.wait == Some(true) {
        state.push_str(" (wait)");
    }
    let r = record(&[
        "cpu".into(),
        cpc.to_owned(),
        image.to_owned(),
        cpu.address.to_string(),
        cpu.state.to_string(),
        yes_no(cpu.wait),
        or_dash(cpu.psw.as_ref()),
        tenths(cpu.utilization),
    ]);
    let row = vec![
        cpu.address.to_string(),
        state,
        tenths(cpu.utilization),
        or_dash(cpu.psw.as_ref()),
    ];
    (r, row)
}

/// A job as a record of `--plain`.
fn job_record(job: &Job) -> String {
    record(&[
        job.id.clone(),
        job.state.to_string(),
        job.operation.clone(),
        or_dash(job.target.as_ref()),
        or_dash(job.request_id.as_ref()),
        or_dash(job.acting_user.as_ref()),
    ])
}

/// A job in a line for a person.
fn job_line(job: &Job) -> String {
    let mut line = format!("job {} {}: {}", job.id, job.state, job.operation);
    if let Some(t) = &job.target {
        line.push_str(&format!(" {t}"));
    }
    if let Some(r) = &job.request_id {
        line.push_str(&format!(" (request id {r})"));
    }
    line.push('\n');
    line
}

/// A job's problem in a few words.
fn job_error(job: &Job) -> String {
    let Some(p) = &job.error else {
        return String::new();
    };
    let kind = p
        .problem_type()
        .map(|t| t.name().to_owned())
        .or_else(|| p.kind.clone());
    match (kind, p.detail.as_ref().or(p.title.as_ref())) {
        (Some(k), Some(t)) => format!(": {k}: {t}"),
        (Some(k), None) => format!(": {k}"),
        (None, Some(t)) => format!(": {t}"),
        (None, None) => String::new(),
    }
}

/// The warnings of a job that are written though the job succeeded: the
/// I/O configuration in use is not the one of the changed source
/// (FE0813W), which nothing else would tell the user. The other warnings
/// of a power-on reset, such as a drive not attached (FE0104W), are
/// hardware messages, which `list` counts and `messages` shows.
const NOTED: [&str; 1] = ["FE0813W"];

/// The load of a job waits for a client, which the user has to connect
/// while the command waits for the job (FE0241I).
const WAITS: &str = "FE0241I";

/// The load of a job no longer waits for a client, and why (FE0242I).
const WAIT_ENDED: &str = "FE0242I";

/// A job as the command's end: done when it succeeded or still runs as
/// asked, failed when it failed or was cancelled; unknown when it failed
/// with `outcome-unknown`, the connection to the CPC process ended while
/// the SE's order was out (D240 Q4).
fn job_end(job: &Job, value: Value) -> End {
    let table = job_line(job);
    let plain = job_record(job);
    let unknown =
        job.error.as_ref().and_then(|p| p.problem_type()) == Some(ProblemType::OutcomeUnknown);
    let outcome = match &job.state {
        JobState::Failed if unknown => Outcome::Unknown,
        JobState::Failed | JobState::Cancelled => Outcome::Failed,
        _ => Outcome::Ok,
    };
    let mut end = End::ok(value, table, plain);
    end.notes = job
        .messages
        .iter()
        .flatten()
        .filter(|m| NOTED.contains(&m.id.as_str()))
        .map(|m| format!("{} {}", m.id, m.text))
        .collect();
    let mut failed = format!("job {} {}{}", job.id, job.state, job_error(job));
    // A cancelled job has no error: that a load no longer waits says why.
    if job.state == JobState::Cancelled
        && let Some(m) = job.messages.iter().flatten().find(|m| m.id == WAIT_ENDED)
    {
        failed.push_str(&format!(": {} {}", m.id, m.text));
    }
    match outcome {
        Outcome::Failed => {
            end.outcome = outcome;
            end.message = Some(failed);
        }
        Outcome::Unknown => {
            end.outcome = outcome;
            end.message = Some(format!("outcome unknown: {failed}; {SHOWS}"));
            end = end.with("job_id", job.id.clone());
            if let Some(id) = &job.request_id {
                end = end.with("request_id", id.clone());
            }
        }
        _ => {}
    }
    end
}

/// A job's end, not done when its messages carry an error (`FE…E`, or a
/// fatal one), even where the job succeeded, such as a power-on reset
/// that left a drive not attached: the rule of every command that waits
/// for a job ([`job_request`]).
pub(crate) fn said(mut end: End) -> End {
    if end.outcome != Outcome::Ok {
        return end;
    }
    let Some(job) = end
        .result
        .as_ref()
        .and_then(|v| serde_json::from_value::<Job>(v.clone()).ok())
    else {
        return end;
    };
    let errors: Vec<String> = job
        .messages
        .iter()
        .flatten()
        .filter(|m| matches!(m.severity, Severity::Error | Severity::Fatal))
        .map(|m| format!("{} {}", m.id, m.text))
        .collect();
    if !errors.is_empty() {
        end.outcome = Outcome::Failed;
        end.message = Some(format!(
            "job {} {} with {}",
            job.id,
            job.state,
            errors.join("; ")
        ));
    }
    end
}

/// A POST that starts a job (202), and the wait for its end; exit code 1
/// also for one that succeeded with an error among its messages
/// ([`said`]).
pub(crate) fn job_request(
    c: &Client,
    request: Result<Request, ferrite_se_client::Error>,
    args: &Args,
) -> Result<End, Fail> {
    job_waited(c, request, args).map(said)
}

/// [`job_request`] without a look at the job's messages, for a command
/// that first does more with the job's result; it ends with [`said`].
pub(crate) fn job_waited(
    c: &Client,
    request: Result<Request, ferrite_se_client::Error>,
    args: &Args,
) -> Result<End, Fail> {
    let response = c.send(request?)?;
    let request_id = response.request_id.clone();
    let value: Value = response.json()?;
    let job: Job = match serde_json::from_value(value.clone()) {
        Ok(job) if response.status == 202 => job,
        Ok(_) => {
            return Err(End::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({}): not a job", response.status),
            )
            .with("status", response.status)
            .into());
        }
        Err(e) => {
            return Err(End::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({}): {e}", response.status),
            )
            .with("status", response.status)
            .into());
        }
    };
    if !args.wait {
        return Ok(job_end(&job, value));
    }
    // The job was started: an end not seen leaves its outcome unknown.
    let lost = |what: String| -> Fail {
        let mut end = End::fail(Outcome::Unknown, what).with("job_id", job.id.clone());
        if let Some(id) = &request_id {
            end = end.with("request_id", id.clone());
        }
        Box::new(end)
    };
    let start = Instant::now();
    let mut pause = POLL_FIRST;
    let mut told = false;
    loop {
        let (now, value): (Job, Value) = match get(c, "getJob", &[&job.id], None) {
            Ok(read) => read,
            Err(end) => {
                // Of the read, not of the job, which was sent.
                let why = end.message.clone().unwrap_or_default();
                let why = why.strip_prefix(NOT_SENT).unwrap_or(&why);
                return Err(lost(format!(
                    "outcome unknown: job {} started, its end lost: {why}; \
                         ferritectl job {} reads it",
                    job.id, job.id
                )));
            }
        };
        match &now.state {
            JobState::Running | JobState::Cancelling => {
                let waits = now.messages.iter().flatten().find(|m| m.id == WAITS);
                if let Some(m) = waits
                    && !std::mem::replace(&mut told, true)
                {
                    let line = format!("ferritectl: job {}: {} {}\n", now.id, m.id, m.text);
                    crate::write(std::io::stderr(), &line);
                }
            }
            JobState::Succeeded | JobState::Failed | JobState::Cancelled => {
                return Ok(job_end(&now, value));
            }
            JobState::Unknown(state) => {
                let mut end = Box::new(
                    End::fail(
                        Outcome::Invalid,
                        format!("job {}: a state not of the API: {state}", now.id),
                    )
                    .with("job_id", now.id.clone()),
                );
                end.result = Some(value);
                return Err(end);
            }
        }
        let waited = start.elapsed();
        if let Some(t) = args.timeout {
            if waited >= t {
                let mut end = lost(format!(
                    "outcome unknown: job {} still {} after {:.1} s; \
                     ferritectl job {} reads it",
                    now.id,
                    now.state,
                    t.as_secs_f64(),
                    now.id
                ));
                end.table = job_line(&now);
                end.plain = job_record(&now);
                end.result = Some(value);
                return Err(end);
            }
            thread::sleep(pause.min(t - waited));
        } else {
            thread::sleep(pause);
        }
        pause = (pause * 2).min(POLL_MAX);
    }
}

fn job(c: &Client, id: &str) -> Result<End, Fail> {
    let (job, value): (Job, _) = get(c, "getJob", &[id], None)?;
    let mut facts = vec![
        vec!["job".to_owned(), job.id.clone()],
        vec!["operation".into(), job.operation.clone()],
        vec!["state".into(), job.state.to_string()],
    ];
    let optional = [
        ("target", job.target.clone()),
        ("acting user", job.acting_user.clone()),
        ("request id", job.request_id.clone()),
        ("created", job.created.clone()),
        ("ended", job.ended.clone()),
        ("progress", job.progress.clone()),
        (
            "error",
            job.error
                .as_ref()
                .map(|_| job_error(&job).trim_start_matches(": ").to_owned()),
        ),
    ];
    for (k, v) in optional {
        if let Some(v) = v {
            facts.push(vec![k.into(), v]);
        }
    }
    Ok(End::ok(value, columns(&facts), job_record(&job)))
}

fn jobs(c: &Client, request_id: Option<String>) -> Result<End, Fail> {
    let query = ListJobsQuery { request_id };
    let with = |r: Request| r.query(&query);
    let (jobs, value): (Vec<Job>, _) = get(c, "listJobs", &[], Some(&with))?;
    let mut rows = vec![vec![
        "JOB".into(),
        "STATE".into(),
        "OPERATION".into(),
        "TARGET".into(),
        "USER".into(),
    ]];
    let mut plain = String::new();
    for job in &jobs {
        plain.push_str(&job_record(job));
        rows.push(vec![
            job.id.clone(),
            job.state.to_string(),
            job.operation.clone(),
            or_dash(job.target.as_ref()),
            or_dash(job.acting_user.as_ref()),
        ]);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// The console named, or the CPC's only one, or of several the integrated
/// one (D251 Q7).
pub(crate) fn console_device(c: &Client, cpc: &str, device: Option<&str>) -> Result<String, Fail> {
    if let Some(d) = device {
        return Ok(d.to_owned());
    }
    let (consoles, _): (Vec<Console>, _) = get(c, "listConsoles", &[cpc], None)?;
    let integrated = consoles
        .iter()
        .find(|k| k.backend == ConsoleBackend::Integrated)
        .map(|k| &k.device);
    let devices: Vec<String> = consoles.iter().map(|c| c.device.0.clone()).collect();
    match devices.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(End::fail(Outcome::Refused, format!("{cpc} has no console")).into()),
        _ if integrated.is_some() => Ok(integrated.expect("one is there").0.clone()),
        more => Err(End::fail(
            Outcome::Usage,
            format!("{cpc} has consoles {}; name one", more.join(", ")),
        )
        .into()),
    }
}

/// The lines `console` shows where standard output is no terminal, or for a
/// script.
const DEFAULT_LINES: usize = 20;

/// The first of a console's lines `all` that is shown, of the last `lines`
/// (0: all of them); without a number those that fit the terminal, for a
/// person (D251 Q7).
pub(crate) fn first_shown(all: &[ConsoleLine], lines: Option<usize>, format: Format) -> usize {
    let screen = match lines {
        None if format == Format::Table && std::io::stdout().is_terminal() => {
            crossterm::terminal::size().ok()
        }
        _ => None,
    };
    match (lines, screen) {
        (Some(0), _) => 0,
        (Some(n), _) => all.len().saturating_sub(n),
        // The row of the prompt after them is left.
        (None, Some((columns, rows))) if columns > 0 && rows > 1 => {
            fitting(all, columns.into(), usize::from(rows) - 1)
        }
        (None, _) => all.len().saturating_sub(DEFAULT_LINES),
    }
}

/// The first of the last lines of `all` that take `rows` rows at most, a
/// line longer than `columns` more than one; the last line always.
fn fitting(all: &[ConsoleLine], columns: usize, rows: usize) -> usize {
    let mut left = rows;
    let mut first = all.len();
    for line in all.iter().rev() {
        let length = line.text.chars().count();
        let takes = length.div_ceil(columns).max(1);
        if takes > left && first < all.len() {
            break;
        }
        left = left.saturating_sub(takes);
        first -= 1;
    }
    first
}

fn console(
    c: &Client,
    cpc: &str,
    device: Option<&str>,
    since: Option<u64>,
    lines: Option<usize>,
    format: Format,
) -> Result<End, Fail> {
    let device = console_device(c, cpc, device)?;
    let query = SinceQuery {
        since,
        instance: None,
    };
    let with = |r: Request| r.query(&query);
    let (all, value): (Vec<ConsoleLine>, _) =
        get(c, "consoleOutput", &[cpc, &device], Some(&with))?;
    let from = first_shown(&all, lines, format);
    let shown = &all[from..];
    let value = match value {
        Value::Array(mut a) => Value::Array(a.split_off(from.min(a.len()))),
        other => other,
    };
    let mut table = String::new();
    let mut plain = String::new();
    for line in shown {
        table.push_str(&line.text);
        table.push('\n');
        plain.push_str(&record(&[
            line.sequence.to_string(),
            line.time.clone(),
            line.device.0.clone(),
            line.text.clone(),
        ]));
    }
    Ok(End::ok(value, table, plain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_that_fit() {
        let all: Vec<ConsoleLine> = [10, 200, 80, 81, 0]
            .iter()
            .map(|n| ConsoleLine {
                sequence: 1,
                time: String::new(),
                device: ferrite_se_api::DeviceNumber("009".into()),
                source: ferrite_se_api::LineSource::System,
                attention: None,
                text: "x".repeat(*n),
            })
            .collect();
        // From the last one: 1, 2, 1, 3 and 1 rows of 80 columns.
        for (rows, first) in [
            (1, 4),
            (2, 4),
            (3, 3),
            (4, 2),
            (6, 2),
            (7, 1),
            (8, 0),
            (99, 0),
        ] {
            assert_eq!(fitting(&all, 80, rows), first, "{rows}");
        }
        // The last line, however long.
        assert_eq!(fitting(&all[..2], 10, 5), 1);
        assert_eq!(fitting(&[], 80, 24), 0);
    }
}
