//! The SE's jobs (openapi.yaml, `Job`): a long operation answers 202 with
//! one, which a client polls or follows on the event stream (`jobs`).
//! A job that has ended is kept ten minutes, so that a client whose
//! connection dropped finds it, by its id or by its request's
//! `Ferrite-Request-Id`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ferrite_se_api::{EventType, Job, JobState, Message, Problem, ProblemType};

use crate::events::Events;

/// How long an ended job is kept.
pub const KEPT: Duration = Duration::from_secs(600);

/// What a job was asked for, by whom.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    /// `Ferrite-Acting-User`.
    pub acting_user: Option<String>,
    /// `Ferrite-Request-Id`.
    pub request_id: Option<String>,
}

#[derive(Debug)]
struct Entry {
    job: Job,
    /// Set when the job is to be cancelled.
    cancel: Arc<AtomicBool>,
    /// Whether the operation can be cancelled.
    cancellable: bool,
    /// When it ended.
    ended: Option<Instant>,
}

/// The jobs.
#[derive(Debug, Default)]
pub struct Jobs {
    table: Mutex<(u64, Vec<Entry>)>,
    /// Where a job's messages are logged as it ends (D244 Q1).
    log: Option<crate::log::Writer>,
}

/// A running job, as its operation holds it.
#[derive(Clone, Debug)]
pub struct Running {
    /// Its id.
    pub id: String,
    /// Set when it is to be cancelled.
    pub cancel: Arc<AtomicBool>,
}

impl Running {
    /// Whether it is to be cancelled.
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// How a job ended.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Well, with its messages.
    Succeeded(Vec<Message>),
    /// With a problem, and its messages.
    Failed(Problem, Vec<Message>),
    /// Cancelled, with its messages.
    Cancelled(Vec<Message>),
}

impl Jobs {
    /// The jobs, each one's messages logged as it ends.
    pub(crate) fn logged(log: crate::log::Writer) -> Self {
        Self {
            log: Some(log),
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, (u64, Vec<Entry>)> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a job of `operation` on `target`; it is published.
    pub fn start(
        &self,
        events: &Events,
        operation: &str,
        target: &str,
        origin: &Origin,
        cancellable: bool,
    ) -> (Running, Job) {
        let mut table = self.lock();
        forget_old(&mut table.1);
        table.0 += 1;
        let job = Job {
            id: table.0.to_string(),
            operation: operation.to_string(),
            target: Some(target.to_string()),
            state: JobState::Running,
            acting_user: origin.acting_user.clone(),
            created: Some(crate::now()),
            ended: None,
            progress: None,
            result: None,
            error: None,
            messages: None,
            request_id: origin.request_id.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        table.1.push(Entry {
            job: job.clone(),
            cancel: Arc::clone(&cancel),
            cancellable,
            ended: None,
        });
        publish(events, &job);
        drop(table);
        (
            Running {
                id: job.id.clone(),
                cancel,
            },
            job,
        )
    }

    /// Makes a running job one that can be cancelled from now on: a load
    /// or an activation once its script runs (D229 step 3c).
    pub fn allow_cancel(&self, id: &str) {
        if let Some(e) = self.lock().1.iter_mut().find(|e| e.job.id == id) {
            e.cancellable = true;
        }
    }

    /// Makes a running job one that cannot be cancelled any more, as
    /// `addImage` once it has its release (D247 step 5e): whether it was
    /// cancelled before.
    pub(crate) fn end_cancel(&self, id: &str) -> bool {
        let mut table = self.lock();
        let entry = table.1.iter_mut().find(|e| e.job.id == id);
        entry.is_some_and(|e| {
            e.cancellable = false;
            e.cancel.load(Ordering::SeqCst)
        })
    }

    /// Whether the job `id` runs and can be cancelled.
    pub fn cancellable(&self, id: &str) -> bool {
        self.lock()
            .1
            .iter()
            .any(|e| e.job.id == id && e.ended.is_none() && e.cancellable)
    }

    /// Whether the job `id` is asked to end, by its cancel or a power off.
    pub(crate) fn cancelling(&self, id: &str) -> bool {
        let table = self.lock();
        let mut jobs = table.1.iter();
        jobs.any(|e| e.job.id == id && e.cancel.load(Ordering::SeqCst))
    }

    /// Sets a running job's result, by its operation; it is published
    /// with the job's end.
    pub fn set_result(&self, id: &str, result: toml::Table) {
        if let Some(e) = self.lock().1.iter_mut().find(|e| e.job.id == id) {
            e.job.result = Some(result);
        }
    }

    /// Says what a running job does now; it is published.
    pub fn progress(&self, events: &Events, id: &str, progress: &str) {
        self.change(events, id, |job| {
            job.progress = Some(progress.to_string());
            events.told(job);
        });
    }

    /// Gives a running job messages that were said, and so logged, before:
    /// they are its first, and its end does not log them again.
    pub(crate) fn told(&self, events: &Events, id: &str, messages: Vec<Message>) {
        if !messages.is_empty() {
            self.change(events, id, |job| {
                job.messages.get_or_insert_default().extend(messages);
                events.told(job);
            });
        }
    }

    /// Ends a job; it is published. Its messages are logged as they are,
    /// and told without the host's directories.
    pub fn end(&self, events: &Events, id: &str, outcome: Outcome) {
        let (state, error, messages) = match outcome {
            Outcome::Succeeded(m) => (JobState::Succeeded, None, m),
            Outcome::Failed(p, m) => (JobState::Failed, Some(p), m),
            Outcome::Cancelled(m) => (JobState::Cancelled, None, m),
        };
        let mut table = self.lock();
        if let Some(e) = table.1.iter_mut().find(|e| e.job.id == id) {
            e.ended = Some(Instant::now());
            e.job.state = state;
            e.job.ended = Some(crate::now());
            e.job.progress = None;
            e.job.error = error;
            let told = e.job.messages.take();
            if !messages.is_empty() {
                e.job.messages = Some(messages);
            }
            if let Some(log) = &self.log {
                log.job(&e.job);
            }
            if let Some(mut first) = told {
                first.extend(e.job.messages.take().unwrap_or_default());
                e.job.messages = Some(first);
            }
            events.told(&mut e.job);
            publish(events, &e.job);
        }
    }

    fn change(&self, events: &Events, id: &str, f: impl FnOnce(&mut Job)) {
        let mut table = self.lock();
        if let Some(e) = table.1.iter_mut().find(|e| e.job.id == id) {
            f(&mut e.job);
            publish(events, &e.job);
        }
    }

    /// The jobs running and those ended in the last ten minutes, those
    /// of one request's id alone if given.
    pub fn list(&self, request_id: Option<&str>) -> Vec<Job> {
        let mut table = self.lock();
        forget_old(&mut table.1);
        table
            .1
            .iter()
            .filter(|e| request_id.is_none() || e.job.request_id.as_deref() == request_id)
            .map(|e| e.job.clone())
            .collect()
    }

    /// A job, if it is kept.
    pub fn get(&self, id: &str) -> Option<Job> {
        let mut table = self.lock();
        forget_old(&mut table.1);
        table
            .1
            .iter()
            .find(|e| e.job.id == id)
            .map(|e| e.job.clone())
    }

    /// Asks a running job to be cancelled (`cancelJob`): 404 for a job
    /// not kept, 409 `wrong-state` for one that has ended or whose
    /// operation cannot be cancelled.
    pub fn cancel(&self, events: &Events, id: &str) -> Result<(), Problem> {
        let mut table = self.lock();
        forget_old(&mut table.1);
        let Some(e) = table.1.iter_mut().find(|e| e.job.id == id) else {
            return Err(crate::problem(
                ProblemType::NotFound,
                404,
                format!("no job {id}"),
            ));
        };
        if e.job.state != JobState::Running && e.job.state != JobState::Cancelling {
            return Err(crate::problem(
                ProblemType::WrongState,
                409,
                format!("job {id} has ended ({})", e.job.state),
            ));
        }
        if !e.cancellable {
            return Err(crate::problem(
                ProblemType::WrongState,
                409,
                format!("a {} cannot be cancelled", e.job.operation),
            ));
        }
        e.cancel.store(true, Ordering::SeqCst);
        if e.job.state == JobState::Running {
            e.job.state = JobState::Cancelling;
            publish(events, &e.job);
        }
        Ok(())
    }

    /// Cancels a running job whatever its operation, as power off does to
    /// the disruptive job it ends (D240 Q3).
    pub fn interrupt(&self, id: &str) {
        let table = self.lock();
        if let Some(e) = table.1.iter().find(|e| e.job.id == id) {
            e.cancel.store(true, Ordering::SeqCst);
        }
    }
}

fn publish(events: &Events, job: &Job) {
    let job = job.clone();
    events.publish(EventType::Job, |e| e.job = Some(job));
}

/// Drops the jobs ended more than [`KEPT`] ago.
fn forget_old(entries: &mut Vec<Entry>) {
    entries.retain(|e| e.ended.is_none_or(|t| t.elapsed() < KEPT));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_runs_ends_and_is_found_by_its_request_id() {
        let events = Events::new("C", "i");
        let jobs = Jobs::default();
        let origin = Origin {
            acting_user: Some("op".into()),
            request_id: Some("r-1".into()),
        };
        let (running, job) = jobs.start(&events, "powerOn", "/cpcs/C", &origin, false);
        assert_eq!((job.id.as_str(), &job.state), ("1", &JobState::Running));
        jobs.end(&events, &running.id, Outcome::Succeeded(Vec::new()));
        let found = jobs.list(Some("r-1"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].state, JobState::Succeeded);
        assert!(found[0].ended.is_some());
        assert!(jobs.list(Some("r-2")).is_empty());
        assert_eq!(events.last(), 2);
    }

    #[test]
    fn cancel_refuses_what_cannot_be_cancelled() {
        let events = Events::new("C", "i");
        let jobs = Jobs::default();
        let (running, _) = jobs.start(
            &events,
            "powerOnReset",
            "/cpcs/C",
            &Origin::default(),
            false,
        );
        assert!(!jobs.cancellable(&running.id));
        let p = jobs.cancel(&events, &running.id).unwrap_err();
        assert_eq!(p.status, Some(409));
        assert!(!running.cancelled());
        jobs.interrupt(&running.id);
        assert!(running.cancelled());
        assert_eq!(jobs.cancel(&events, "9").unwrap_err().status, Some(404));
        let (other, _) = jobs.start(
            &events,
            "runScript",
            "/cpcs/C/images/C",
            &Origin::default(),
            true,
        );
        assert!(jobs.cancellable(&other.id));
        assert!(!jobs.cancellable("9"));
        // A load whose script runs can be cancelled from then on.
        let (load, _) = jobs.start(&events, "load", "/cpcs/C", &Origin::default(), false);
        assert!(!jobs.cancellable(&load.id));
        jobs.allow_cancel(&load.id);
        assert!(jobs.cancellable(&load.id));
        // And one that can no more, unless it was cancelled before.
        assert!(!jobs.end_cancel(&load.id));
        assert!(!jobs.cancellable(&load.id));
        assert!(jobs.cancel(&events, &load.id).is_err() && !load.cancelled());
        jobs.allow_cancel(&load.id);
        jobs.cancel(&events, &load.id).unwrap();
        assert!(jobs.end_cancel(&load.id));
        jobs.cancel(&events, &other.id).unwrap();
        assert!(other.cancelled());
        assert_eq!(jobs.get(&other.id).unwrap().state, JobState::Cancelling);
        jobs.end(&events, &other.id, Outcome::Cancelled(Vec::new()));
        assert!(!jobs.cancellable(&other.id));
    }

    #[test]
    fn a_result_is_published_with_the_job_s_end() {
        let events = Events::new("C", "i");
        let jobs = Jobs::default();
        let (running, _) = jobs.start(&events, "dump", "/cpcs/C", &Origin::default(), false);
        let mut result = toml::Table::new();
        result.insert("dump".into(), "dump-001".into());
        jobs.set_result(&running.id, result.clone());
        jobs.set_result("9", toml::Table::new());
        jobs.end(&events, &running.id, Outcome::Succeeded(Vec::new()));
        let job = jobs.get(&running.id).unwrap();
        assert_eq!((job.state, job.result), (JobState::Succeeded, Some(result)));
    }
}
