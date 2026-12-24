//! What can go wrong with a request, by what it means for its outcome.

use std::{fmt, io};

use ferrite_se_api::{Problem, ProblemType};

/// A request that did not end with an answer of success.
#[derive(Debug)]
pub enum Error {
    /// The request was not sent: no connection, a request the client
    /// refuses, a connection that failed before the request's first byte
    /// left, or an upload's body that the caller's reader did not give
    /// whole, which the SE drops as incomplete (RFC 9112 section 6.3).
    /// Nothing was done; it may be sent again.
    NotSent(io::Error),
    /// The request was sent, and its answer did not come: the connection
    /// failed or timed out, or the SE's answer was not HTTP. Whether the
    /// SE did it is unknown. The client never sends it again; a request
    /// other than a GET is found by its `request_id` (`Ferrite-Request-Id`)
    /// in the jobs that keep it.
    NoAnswer {
        /// The request's `Ferrite-Request-Id`; `None` for a GET.
        request_id: Option<String>,
        /// What failed.
        cause: io::Error,
    },
    /// The SE answered with an error: its status, and its problem (RFC
    /// 9457) where it sent one.
    Status {
        /// The status, 400 to 599.
        status: u16,
        /// The problem details.
        problem: Option<Box<Problem>>,
    },
    /// The SE answered with `status`, and what came with it is not what
    /// the API has: a body cut off or beyond the limits, or not the JSON
    /// expected. The status tells the outcome.
    Invalid {
        /// The answer's status.
        status: u16,
        /// What is wrong.
        what: String,
    },
}

impl Error {
    /// The problem's type, where the SE answered with one.
    pub fn problem_type(&self) -> Option<ProblemType> {
        match self {
            Self::Status {
                problem: Some(p), ..
            } => p.problem_type(),
            _ => None,
        }
    }

    /// Whether the request may have been done: its answer lost, or the
    /// SE's `outcome-unknown` (D240 Q4, a 502), which says that the
    /// connection to the CPC process ended while the SE's order was out.
    /// Either way the client does not send it again; it reads the state.
    pub fn outcome_unknown(&self) -> bool {
        matches!(self, Self::NoAnswer { .. })
            || self.problem_type() == Some(ProblemType::OutcomeUnknown)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSent(e) => write!(f, "not sent: {e}"),
            Self::NoAnswer {
                request_id: Some(id),
                cause,
            } => write!(f, "no answer (request {id}, outcome unknown): {cause}"),
            Self::NoAnswer {
                request_id: None,
                cause,
            } => write!(f, "no answer: {cause}"),
            Self::Status { status, problem } => {
                write!(f, "{status}")?;
                if let Some(p) = problem {
                    for part in [&p.title, &p.detail].into_iter().flatten() {
                        write!(f, ": {part}")?;
                    }
                }
                Ok(())
            }
            Self::Invalid { status, what } => write!(f, "{status} with {what}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotSent(e) | Self::NoAnswer { cause: e, .. } => Some(e),
            _ => None,
        }
    }
}
