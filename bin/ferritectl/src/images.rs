//! A system put on a CPC as its image and taken off it (D247 step 5c):
//! `images <cpc> new` and `images <cpc> remove`, jobs waited for as
//! `activate` is, with what `ferrite image new` and `ferrite image
//! remove` say on the SE's host; and `systems <cpc> fetch`, a system's
//! release downloaded there (step 5e). What the SE refuses before the job is
//! shown with its reasons: the check of a system that does not fit, and
//! the files that go with the image, its shadow files with the changes
//! and others in its directory.

use ferrite_se_api::{AddImage, Job, Problem, ProblemType, RemoveImageQuery};
use ferrite_se_client::{Client, Request};

use crate::args::Args;
use crate::commands::{guard, job_request, op, record};
use crate::lists::check_rendered;
use crate::outcome::{End, Fail};

/// `systems <cpc> fetch <system>`: its release fetched to the SE's host.
pub fn fetch(c: &Client, args: &Args, system: &str) -> Result<End, Fail> {
    let r = Request::operation(op("fetchRelease"), &[system]);
    job_request(c, Ok(r), args).map(told)
}

/// `images <cpc> new <system>`.
pub fn put_on(c: &Client, args: &Args, cpc: &str, request: &AddImage) -> Result<End, Fail> {
    let task = op("addImage");
    guard(c, cpc, task, false)?;
    let r = Request::operation(task, &[cpc]).json(request);
    job_request(c, r, args).map(told).map_err(|mut end| {
        let p = refused(&end).unwrap_or_default();
        // A release that the SE can fetch: with a word more.
        let fetchable = p
            .detail
            .as_ref()
            .is_some_and(|d| d.contains("fetchRelease"));
        if p.problem_type() == Some(ProblemType::ReleaseMissing)
            && fetchable
            && let Some(message) = &mut end.message
        {
            message.push_str(" (--fetch)");
        }
        if let Some(check) = p.check {
            (end.table, end.plain) = check_rendered(cpc, &check);
        }
        end
    })
}

/// `images <cpc> remove <IMAGE>`: with `discard`, the changes made to its
/// volumes and the other files in its directory too.
pub fn take_off(
    c: &Client,
    args: &Args,
    cpc: &str,
    image: &str,
    discard: bool,
) -> Result<End, Fail> {
    let task = op("removeImage");
    guard(c, cpc, task, false)?;
    let query = RemoveImageQuery {
        discard_changes: discard.then_some(true),
    };
    let r = Request::operation(task, &[cpc, image]).query(&query);
    job_request(c, Ok(r), args).map(told).map_err(|mut end| {
        let p = refused(&end).unwrap_or_default();
        if p.shadows.is_some() || p.files.is_some() {
            for (kind, paths) in [("shadow", &p.shadows), ("file", &p.files)] {
                for path in paths.iter().flatten() {
                    end.table.push_str(&format!("{kind} {path}\n"));
                    end.plain.push_str(&record(&[kind.into(), path.clone()]));
                }
            }
            if let Some(message) = &mut end.message {
                message.push_str(" (--discard-changes)");
            }
        }
        end
    })
}

/// The problem of a request the SE refused.
fn refused(end: &End) -> Option<Problem> {
    serde_json::from_value(end.details.get("problem")?.clone()).ok()
}

/// The job's end with its messages after its line: the check's findings
/// and what was put on, taken off or fetched.
fn told(mut end: End) -> End {
    let job = end
        .result
        .as_ref()
        .and_then(|v| serde_json::from_value::<Job>(v.clone()).ok());
    for m in job.iter().flat_map(|j| j.messages.iter().flatten()) {
        end.table.push_str(&format!("{} {}\n", m.id, m.text));
        end.plain
            .push_str(&record(&["message".into(), m.id.clone(), m.text.clone()]));
    }
    end
}
