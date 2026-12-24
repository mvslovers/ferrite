//! Problem details (RFC 9457) with Ferrite's types.

use serde::{Deserialize, Serialize};

use crate::check::FieldError;
use crate::model::{InUse, SystemCheck};

wire_enum! {
    /// A problem's type, after [`ProblemType::URN`].
    pub enum ProblemType {
        /// No such object.
        NotFound = "not-found",
        /// A request the SE does not take; `errors` names each member or
        /// parameter (draft.5).
        Invalid = "invalid",
        /// The object's state does not allow it.
        WrongState = "wrong-state",
        /// The CPU is not stopped.
        NotStopped = "not-stopped",
        /// A system is up (D183): repeated with `force`.
        SystemOperating = "system-operating",
        /// A disruptive operation runs, or the configuration's own job
        /// (Q4, D240 Q3); `job` names it.
        ObjectBusy = "object-busy",
        /// 502: the connection to the CPC process ended while the order
        /// was out, so whether the CPC carried it out is not known
        /// (FE0711E, D240 Q4); a client does not send it again by itself.
        OutcomeUnknown = "outcome-unknown",
        /// A write-protected IOCDS slot.
        WriteProtected = "write-protected",
        /// A file whose lock is held (D59, D60): a volume this SE's CPC has
        /// attached, which `in_use_by` names, or a file another process
        /// holds, without `in_use_by` (D231 Q2).
        InUse = "in-use",
        /// The file exists, or a name that differs from the new one only
        /// by case (D228 N5).
        Exists = "exists",
        /// A base image with shadow files (D133).
        HasShadows = "has-shadows",
        /// Eight compares are set.
        Full = "full",
        /// 412: another client changed it.
        Changed = "changed",
        /// 428: a write without `If-Match` or `If-None-Match`.
        PreconditionRequired = "precondition-required",
        /// 403: a path outside its media library, by `MediaRef`'s rules
        /// (D231).
        OutsideMediaLibrary = "outside-media-library",
        /// 409: `consoleOutput`'s `since` is an event of another instance
        /// of the SE, `instance`: read again without `since`.
        OtherInstance = "other-instance",
        /// 403: not for this client; for now, an `Origin` that
        /// `[se] allow_origins` does not list (D227 (3) (a)).
        Forbidden = "forbidden",
        /// 421: a `Host` that is not the SE's (D227 (3) (b), draft.6).
        Misdirected = "misdirected",
        /// 401: a request without the SE's token, or with another (D248).
        Unauthenticated = "unauthenticated",
        /// 422: a system whose check against the CPC's hardware has
        /// errors, the check in `check` (D247 Q3).
        HardwareMismatch = "hardware-mismatch",
        /// A system whose bases are not placed and whose release is not on
        /// the SE's host (`addImage`).
        ReleaseMissing = "release-missing",
        /// 507: the file system on the SE's host has too little room for
        /// what the SE writes; the detail says what is needed, where that
        /// is known, and what is free.
        NoSpace = "no-space",
        /// Not in Ferrite yet (`x-ferrite-availability: later`).
        Later = "later",
    }
}

impl ProblemType {
    /// The prefix of every type of Ferrite's.
    pub const URN: &'static str = "urn:ferrite:problem:";

    /// The type as a problem's `type` writes it.
    pub fn urn(&self) -> String {
        format!("{}{}", Self::URN, self.name())
    }

    /// The type a problem's `type` names; `None` for one that is not
    /// Ferrite's.
    pub fn from_urn(urn: &str) -> Option<Self> {
        urn.strip_prefix(Self::URN).map(Self::from_name)
    }
}

/// Why a file of a media library is `in-use` when another process of the
/// host holds its media lock (D59, D60), a CPC's: the detail is `<path>:
/// LOCK_HELD`, for a download, a delete, an upload over it and a repair
/// alike, as the SE and the fake SE give it.
pub const LOCK_HELD: &str = "a CPC of this host has it attached (its lock is held)";

/// What went wrong (RFC 9457, `application/problem+json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// `urn:ferrite:problem:` and the [`ProblemType`].
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// A short summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The HTTP status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// This occurrence's explanation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Ferrite's message, `FE0212E`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The job that holds the object, for object-busy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// For in-use. A boxed slice, as the lists below, to keep the problem
    /// small (see `check`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use_by: Option<Box<[InUse]>>,
    /// For invalid: each refused member or parameter (draft.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<Box<[FieldError]>>,
    /// For hardware-mismatch: the check (D247 Q3). Boxed, as a problem
    /// travels in every error frame and the check is rarely there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Box<SystemCheck>>,
    /// For has-shadows: the shadow files concerned; for `removeImage`,
    /// those that hold the changes made to the image's volumes, by their
    /// paths in the image's directory of shadow files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<Box<[String]>>,
    /// For has-shadows of `removeImage`: the other files in the image's
    /// directory that go with it, which neither Ferrite nor the system put
    /// there, by their paths there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Box<[String]>>,
}

impl Problem {
    /// A problem of a type, with its status.
    pub fn new(kind: ProblemType, status: u16) -> Self {
        Self {
            kind: Some(kind.urn()),
            status: Some(status),
            ..Self::default()
        }
    }

    /// 422 `invalid` with what a [check](crate::Check) refused.
    pub fn invalid(errors: Vec<FieldError>) -> Self {
        Self {
            errors: Some(errors.into()),
            ..Self::new(ProblemType::Invalid, 422)
        }
    }

    /// The problem's type; `None` if it has none or not one of Ferrite's.
    pub fn problem_type(&self) -> Option<ProblemType> {
        self.kind.as_deref().and_then(ProblemType::from_urn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urns() {
        assert_eq!(
            ProblemType::ObjectBusy.urn(),
            "urn:ferrite:problem:object-busy"
        );
        assert_eq!(
            ProblemType::from_urn("urn:ferrite:problem:full"),
            Some(ProblemType::Full)
        );
        assert_eq!(
            ProblemType::from_urn("urn:ferrite:problem:melted"),
            Some(ProblemType::Unknown("melted".into()))
        );
        assert_eq!(ProblemType::from_urn("about:blank"), None);
        let p = Problem::invalid(vec![FieldError::parameter("length", "above 65536")]);
        assert_eq!(p.problem_type(), Some(ProblemType::Invalid));
        assert_eq!(p.status, Some(422));
    }
}
