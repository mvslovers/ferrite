//! A request to the SE, and its answer.

use std::io;

use ferrite_http::head::Headers;
use ferrite_se_api::{EVENT_SEQUENCE, JSON, Method, Operation, Query};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Error;

/// The fields that the client writes itself, which a request may not
/// set: the framing, the connection's, and the API's own.
const OWN_FIELDS: [&str; 9] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
    "expect",
    "te",
    "ferrite-acting-user",
    "ferrite-request-id",
];

/// A request: an operation's method and target, fields, and a body.
#[derive(Clone, Debug)]
pub struct Request {
    pub(crate) method: Method,
    pub(crate) target: String,
    pub(crate) headers: Headers,
    pub(crate) body: Option<(String, Vec<u8>)>,
    pub(crate) request_id: Option<String>,
}

impl Request {
    /// `method` on `target`, a path below the SE's root with its query
    /// (`/api/v1/cpcs/MVSCE`), percent-encoded.
    pub fn new(method: Method, target: impl Into<String>) -> Self {
        Self {
            method,
            target: target.into(),
            headers: Headers::new(),
            body: None,
            request_id: None,
        }
    }

    /// A GET of `target`.
    pub fn get(target: impl Into<String>) -> Self {
        Self::new(Method::Get, target)
    }

    /// An operation of the table, its path's parameters in their order
    /// (`operation("getCpu")`, `["MVSCE", "MVSCE", "1"]`).
    pub fn operation(op: &Operation, values: &[&str]) -> Self {
        Self::new(op.method, op.target(values))
    }

    /// The operation's query parameters, where any are given.
    pub fn query(mut self, query: &impl Query) -> Self {
        let encoded = query.encode();
        if !encoded.is_empty() {
            self.target
                .push(if self.target.contains('?') { '&' } else { '?' });
            self.target.push_str(&encoded);
        }
        self
    }

    /// A field: `Accept`, `If-Match`, `If-None-Match`. The client writes
    /// `Host`, the framing, `Ferrite-Acting-User` and `Ferrite-Request-Id`
    /// itself, and refuses a request that sets them.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.add(name, value);
        self
    }

    /// A body of `content_type`.
    pub fn body(mut self, content_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.body = Some((content_type.into(), bytes));
        self
    }

    /// A JSON body.
    pub fn json<T: Serialize + ?Sized>(self, value: &T) -> Result<Self, Error> {
        let bytes = serde_json::to_vec(value)
            .map_err(|e| Error::NotSent(io::Error::new(io::ErrorKind::InvalidInput, e)))?;
        Ok(self.body(JSON, bytes))
    }

    /// The request's `Ferrite-Request-Id`, chosen by the caller, who can
    /// then note it before the request is sent; otherwise the client
    /// makes one for every request but a GET.
    pub fn request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }

    /// Why the client does not send it, if it does not.
    pub(crate) fn refused(&self) -> Option<String> {
        if let Some((name, _)) = self
            .headers
            .iter()
            .find(|(n, _)| OWN_FIELDS.iter().any(|own| own.eq_ignore_ascii_case(n)))
        {
            return Some(format!("the client writes {name} itself"));
        }
        if let Some(id) = &self.request_id
            && !ferrite_se_api::is_request_id(id)
        {
            return Some(format!("not a request id: {id:?}"));
        }
        if !self.target.starts_with('/') {
            return Some(format!("not a path: {:?}", self.target));
        }
        None
    }
}

/// An answer of success (1xx aside, below 400).
#[derive(Clone, Debug)]
pub struct Response {
    /// The status: 200, 201, 202, 204, 304.
    pub status: u16,
    /// The fields.
    pub headers: Headers,
    /// The body, whole.
    pub body: Vec<u8>,
    /// The request's `Ferrite-Request-Id`; `None` for a GET.
    pub request_id: Option<String>,
}

impl Response {
    /// The body as JSON of `T`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Error> {
        serde_json::from_slice(&self.body).map_err(|e| Error::Invalid {
            status: self.status,
            what: format!("a body not of the JSON expected: {e}"),
        })
    }

    /// `Ferrite-Event-Sequence`: the last event the answer reflects, so
    /// that a status event no newer is dropped (draft.5).
    pub fn event_sequence(&self) -> Option<u64> {
        self.headers.get(EVENT_SEQUENCE)?.parse().ok()
    }

    /// `ETag`, a configuration file's or a media file's version, for the
    /// `If-Match` of a write.
    pub fn etag(&self) -> Option<&str> {
        self.headers.get("etag")
    }

    /// `Location`: a 202's job, a 201's new object.
    pub fn location(&self) -> Option<&str> {
        self.headers.get("location")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_se_api::{LogQuery, operation};

    #[test]
    fn a_request_of_the_table_with_its_query() {
        let r = Request::operation(operation("getCpu").unwrap(), &["MVS CE", "MVSCE", "1"]);
        assert_eq!(r.method, Method::Get);
        assert_eq!(r.target, "/api/v1/cpcs/MVS%20CE/images/MVSCE/cpus/1");
        let r = Request::get("/api/v1/log").query(&LogQuery::default());
        assert_eq!(r.target, "/api/v1/log");
        assert!(r.refused().is_none());
    }

    #[test]
    fn what_a_request_may_not_set() {
        for name in ["Host", "content-length", "Connection", "Ferrite-Request-Id"] {
            let r = Request::get("/api/version").header(name, "x");
            assert!(r.refused().unwrap().contains(name), "{name}");
        }
        assert!(
            Request::get("/api/version")
                .header("If-Match", "\"a\"")
                .refused()
                .is_none()
        );
        assert!(
            Request::get("/api/version")
                .request_id("a b")
                .refused()
                .is_some()
        );
        assert!(Request::get("api/version").refused().is_some());
    }

    #[test]
    fn an_answer_s_fields() {
        let mut headers = Headers::new();
        headers
            .add("Ferrite-Event-Sequence", "1234")
            .add("ETag", "\"e\"")
            .add("Location", "/api/v1/jobs/7");
        let r = Response {
            status: 202,
            headers,
            body: b"{\"versions\":[\"v1\"]}".to_vec(),
            request_id: None,
        };
        assert_eq!(r.event_sequence(), Some(1234));
        assert_eq!(r.etag(), Some("\"e\""));
        assert_eq!(r.location(), Some("/api/v1/jobs/7"));
        let e = r.json::<Vec<u8>>().unwrap_err();
        assert!(matches!(e, Error::Invalid { status: 202, .. }), "{e}");
    }
}
