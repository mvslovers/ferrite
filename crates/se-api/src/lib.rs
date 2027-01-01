//! The SE API's wire types and its table of operations (D220,
//! docs/se-api/openapi.yaml; D128 step 1).
//!
//! The SE's server, the HMC, `ferritectl` and the HMC's relay share this
//! crate, so that the two ends of the API cannot drift: the types are the
//! document's schemas, and [`OPERATIONS`] is its operations, which is also
//! the server's table of routes ([`route`]). The crate's test reads
//! openapi.yaml as text and holds both against it.
//!
//! Lenient when it reads, strict when asked (D220 Q8, draft.5):
//!
//! - Deserializing never fails on a member or an enumeration value this
//!   version does not know. An unknown member is ignored, or, in a type
//!   that a request carries, kept by name ([`Extra`]); an unknown value is
//!   kept as `Unknown`, which a client reads as "other". So a client reads
//!   what a newer SE sends.
//! - [`Check::check`] refuses both, and a value outside its pattern or
//!   range, each with an RFC 6901 pointer ([`FieldError`]). The SE checks
//!   every request so (422 `invalid`), or an older SE would drop a newer
//!   client's option without a word.
//!
//! It depends on serde and toml alone: the codec, serde_json and Ferrite's
//! own HTTP and WebSocket (D227 (2), `crates/http`), is the server's and
//! the client's. A request's open object, a configuration file as JSON or
//! a job's result, is a [`toml::Table`], since the SE stores
//! configuration as TOML and never sends null.

#[macro_use]
mod wire;
mod check;
mod event;
mod model;
mod ops;
pub mod places;
mod problem;
mod query;
pub mod record;
mod request;
pub mod token;

pub use check::{Check, FieldError, Pointer};
pub use event::{
    ClientFrame, CompareHit, ConsoleInputFrame, ConsoleRead, CpuRate, ErrorFrame, ErrorTag, Event,
    EventSubscribe, EventType, Gap, GapReason, HardwareMessageChange, ServerFrame, Subscribed,
    SubscribedTag, Topic,
};
pub use model::{
    CheckLine, CheckMeaning, Compare, CompareAction, CompareKind, CompareSpace, Compression,
    Console, ConsoleBackend, ConsoleLine, Cpc, CpcStateName, CpcSummary, CpuDisplay, CpuState,
    CpuStateName, DasdCheckResult, DasdFormat, Device, DeviceFile, DeviceMedium, Dump, DumpPart,
    DumpReason, Fault, FaultArea, FaultKind, FaultPlace, FaultRecord, FaultTrack, HardwareMessage,
    HighestRates, Host, HostFileSystem, HostLoad, HostMemory, HostOs, HostProcessors, Image,
    ImageMode, ImageStateName, InUse, IocdsSlot, Job, JobState, LastReset, Library, LineSource,
    MediaFile, MediaKind, MediaLibrary, MediaRef, Medium, Message, ProfileKind, ProfileSummary,
    Rate, ReferenceKind, RegisterSet, RegisterSetName, Role, Severity, Space, StoppedBy,
    StorageBlock, StorageKeys, StoreResult, System, SystemCheck, SystemCpus, SystemRequires,
    SystemSource, Tn3270Server, TomlDocument, TraceEntry, Version,
};
pub use ops::{Disruptive, Method, OPERATIONS, Operation, PathParams, Route, operation, route};
pub use problem::{LOCK_HELD, Problem, ProblemType};
pub use query::{
    ClearFaultsQuery, KeysQuery, ListJobsQuery, ListMediaQuery, LogQuery, MediaFileQuery, Query,
    QueryValue, RemoveImageQuery, SinceQuery, StorageQuery, TraceQuery, encode_query, parse_query,
};
pub use request::{
    ActivateRequest, AddImage, BuildIocdsRequest, ChangeIocdsSlotRequest, CheckSystemRequest,
    ConsoleInputRequest, CpcSettings, DasdCheck, DasdCopy, DasdInit, DeactivateRequest, LoadChoice,
    LoadRequest, LoadType, OptionalCpu, PowerOffRequest, PowerOnResetRequest, ResetRequest,
    ResetType, RunScriptRequest, SetRateRequest, is_image_name, is_system_name,
};
pub use token::ApiToken;
pub use wire::{CpuAddress, DasdType, DeviceNumber, Extra, Hex};

/// The API's major version, the path segment after [`API`].
pub const VERSION: &str = "v1";

/// The version of openapi.yaml that this crate implements (`info.version`).
pub const DOCUMENT_VERSION: &str = "1.2.0";

/// The root of every path: `/api/version` lies outside any version.
pub const API: &str = "/api";

/// The root of version 1's paths.
pub const V1: &str = "/api/v1";

/// The request header that names the user a client acts for, for the
/// SE's log.
pub const ACTING_USER: &str = "Ferrite-Acting-User";

/// The response header with the sequence number of the last event that
/// the reply reflects: the reply reflects at least every event up to it
/// (draft.5), so that a client drops a status event no newer than a read.
pub const EVENT_SEQUENCE: &str = "Ferrite-Event-Sequence";

/// The request header with the client's id for a request, which a job
/// keeps (`Job::request_id`), so that a client finds the job of a request
/// whose answer a dropped connection lost (draft.5).
pub const REQUEST_ID: &str = "Ferrite-Request-Id";

/// The longest [`REQUEST_ID`].
pub const REQUEST_ID_MAX: usize = 64;

/// Whether `id` is a valid [`REQUEST_ID`]: 1 to 64 characters of
/// `A-Z`, `a-z`, `0-9`, `.`, `_` and `-`.
pub fn is_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= REQUEST_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// JSON, the bodies' default.
pub const JSON: &str = "application/json";

/// A problem (RFC 9457).
pub const PROBLEM_JSON: &str = "application/problem+json";

/// A configuration file as stored.
pub const TOML: &str = "application/toml";

/// IOCP source, a script, a report.
pub const TEXT: &str = "text/plain";

/// A media file, storage, a dump's part.
pub const OCTET_STREAM: &str = "application/octet-stream";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids() {
        assert!(is_request_id("hmc-1.a_b"));
        assert!(is_request_id(&"x".repeat(64)));
        assert!(!is_request_id(""));
        assert!(!is_request_id(&"x".repeat(65)));
        assert!(!is_request_id("a b"));
        assert!(!is_request_id("a/b"));
        assert!(!is_request_id("ä"));
    }
}
