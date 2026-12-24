//! What a command ends with, by what it means for its outcome (D229): the
//! exit code, and the same as `outcome` in `--json`.

use ferrite_se_api::ProblemType;
use ferrite_se_client::Error;
use serde_json::{Map, Value};

/// Where the SE says that an order's outcome is unknown (D240 Q4): what
/// tells.
pub const SHOWS: &str =
    "whether it was done shows in the state once the SE has the CPC again (ferritectl status)";

/// Where the SE API's token comes from, which a 401 names (D248 Q5).
pub const TOKEN_PLACES: &str = "the token is the SE's, from --token-file, else, for an SE of \
    --se or FERRITE_SE, FERRITE_SE_TOKEN, else the token_file of the SE's entry in ferritectl's \
    cpcs.toml, else the CPC directory of an SE that runs here (FE0840I at the SE's start names \
    the file); a start of the SE with --new-token makes another, which ferritectl login keeps";

/// A command's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done.
    Ok,
    /// The SE refused the request: an error status.
    Refused,
    /// The job ran and failed, or was cancelled.
    Failed,
    /// The command line is wrong; nothing was sent.
    Usage,
    /// The request was not sent; nothing was done.
    NotSent,
    /// The request was sent and its answer, or its job's end, did not
    /// come: whether the SE did it is unknown.
    Unknown,
    /// An answer that is not the API's.
    Invalid,
}

impl Outcome {
    /// The exit code.
    pub fn code(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Refused | Self::Failed => 1,
            Self::Usage => 2,
            Self::NotSent => 3,
            Self::Unknown => 4,
            Self::Invalid => 5,
        }
    }

    /// The name in `--json`'s `outcome`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Refused => "refused",
            Self::Failed => "failed",
            Self::Usage => "usage",
            Self::NotSent => "not-sent",
            Self::Unknown => "unknown",
            Self::Invalid => "invalid",
        }
    }
}

/// What a command ends with.
#[derive(Clone, Debug)]
pub struct End {
    /// Its outcome.
    pub outcome: Outcome,
    /// What went wrong, for standard error; `None` when done.
    pub message: Option<String>,
    /// What it read: the SE's JSON, `result` in `--json`.
    pub result: Option<Value>,
    /// The result for a person.
    pub table: String,
    /// The result for a script.
    pub plain: String,
    /// What `--json` adds: `status`, `problem`, `request_id`, `job_id`.
    pub details: Map<String, Value>,
    /// A stream has written its lines as they came (`events`, `console
    /// --follow`): nothing more on standard output, only the message on
    /// standard error.
    pub streamed: bool,
    /// A configuration file's version as read or written (D246 Q4): on
    /// standard error as `etag <value>`, `etag` in `--json`, for the
    /// `--if-match` of the next write.
    pub etag: Option<String>,
    /// What the user is to know though the command is done: a line each on
    /// standard error. `--json` has it in `result`, where it comes from.
    pub notes: Vec<String>,
}

impl End {
    /// Done, with the SE's JSON and its two renderings.
    pub fn ok(result: Value, table: String, plain: String) -> Self {
        Self {
            outcome: Outcome::Ok,
            message: None,
            result: Some(result),
            table,
            plain,
            details: Map::new(),
            streamed: false,
            etag: None,
            notes: Vec::new(),
        }
    }

    /// Not done, or not known to be.
    pub fn fail(outcome: Outcome, message: impl Into<String>) -> Self {
        Self {
            outcome,
            message: Some(message.into()),
            result: None,
            table: String::new(),
            plain: String::new(),
            details: Map::new(),
            streamed: false,
            etag: None,
            notes: Vec::new(),
        }
    }

    /// Adds a detail for `--json`.
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.into(), value.into());
        self
    }

    /// The file's `ETag`, as read or written.
    pub fn with_etag(mut self, etag: String) -> Self {
        self.etag = Some(etag);
        self
    }

    /// The object `--json` writes.
    pub fn json(&self) -> Value {
        let mut o = Map::new();
        o.insert("outcome".into(), self.outcome.name().into());
        o.insert("exit".into(), self.outcome.code().into());
        if let Some(m) = &self.message {
            o.insert("error".into(), m.clone().into());
        }
        for (k, v) in &self.details {
            o.insert(k.clone(), v.clone());
        }
        if let Some(tag) = &self.etag {
            o.insert("etag".into(), tag.clone().into());
        }
        if let Some(r) = &self.result {
            o.insert("result".into(), r.clone());
        }
        Value::Object(o)
    }
}

/// How the message of a command not sent begins.
pub const NOT_SENT: &str = "not sent, nothing done: ";

/// A command's end where it stops early: boxed, as an `Err` is moved
/// through every `?`.
pub type Fail = Box<End>;

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Box::new(End::from(e))
    }
}

impl From<Error> for End {
    fn from(e: Error) -> Self {
        match e {
            Error::NotSent(cause) => Self::fail(Outcome::NotSent, format!("{NOT_SENT}{cause}")),
            Error::NoAnswer {
                request_id: Some(id),
                cause,
            } => Self::fail(
                Outcome::Unknown,
                format!(
                    "no answer, outcome unknown (request id {id}): {cause}; \
                     its job, if the SE started one: ferritectl jobs --request-id {id}"
                ),
            )
            .with("request_id", id),
            Error::NoAnswer {
                request_id: None,
                cause,
            } => Self::fail(Outcome::Unknown, format!("no answer: {cause}")),
            Error::Status { status, problem } => {
                let what = match &problem {
                    Some(p) => {
                        let kind = p
                            .problem_type()
                            .map(|t| t.name().to_owned())
                            .or_else(|| p.kind.clone());
                        let text = p.detail.as_ref().or(p.title.as_ref());
                        match (kind, text) {
                            (Some(k), Some(t)) => format!(" {k}: {t}"),
                            (Some(k), None) => format!(" {k}"),
                            (None, Some(t)) => format!(": {t}"),
                            (None, None) => String::new(),
                        }
                    }
                    None => String::new(),
                };
                // The SE's own "unknown" (D240 Q4): the connection to the
                // CPC process ended while its order was out.
                let unknown = problem.as_ref().and_then(|p| p.problem_type())
                    == Some(ProblemType::OutcomeUnknown);
                // The SE's token not presented, or another (D248 Q5): where
                // it comes from.
                let unauthenticated = problem.as_ref().and_then(|p| p.problem_type())
                    == Some(ProblemType::Unauthenticated);
                let mut end = if unknown {
                    Self::fail(
                        Outcome::Unknown,
                        format!("outcome unknown: {status}{what}; {SHOWS}"),
                    )
                } else if unauthenticated {
                    Self::fail(
                        Outcome::Refused,
                        format!("refused: {status}{what}; {TOKEN_PLACES}"),
                    )
                } else {
                    Self::fail(Outcome::Refused, format!("refused: {status}{what}"))
                }
                .with("status", status);
                if let Some(p) = problem {
                    end = end.with("problem", serde_json::to_value(*p).unwrap_or(Value::Null));
                }
                end
            }
            Error::Invalid { status, what } => Self::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({status}): {what}"),
            )
            .with("status", status),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_names() {
        let all = [
            (Outcome::Ok, 0, "ok"),
            (Outcome::Refused, 1, "refused"),
            (Outcome::Failed, 1, "failed"),
            (Outcome::Usage, 2, "usage"),
            (Outcome::NotSent, 3, "not-sent"),
            (Outcome::Unknown, 4, "unknown"),
            (Outcome::Invalid, 5, "invalid"),
        ];
        for (o, code, name) in all {
            assert_eq!((o.code(), o.name()), (code, name));
        }
    }
}
