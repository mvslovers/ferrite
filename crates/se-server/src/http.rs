//! The SE API over HTTP/1.1 and its WebSocket (openapi.yaml, Transport
//! and Conventions; D227): a connection's requests one after the other,
//! each checked as the document says before it reaches its operation.
//!
//! A request is checked in this order, each check before the body is
//! read: its `Host` (421 `misdirected`), its `Origin` (403 `forbidden`),
//! a CORS preflight answered, the SE's token (401 `unauthenticated`, D248:
//! all but `GET /api/version`), its path and method (404, 405 with
//! `Allow`), its path's and query's parameters and `Ferrite-Request-Id`
//! (422 `invalid`), the CPC and image it names (404), and an operation
//! that is not built yet (501 `later`). Then `100 Continue` where the
//! client waits for it, the body (413 beyond 1 MiB), and the body's
//! members (422). An answer given before the body is read closes the
//! connection. Every reply carries `Ferrite-Event-Sequence`, read before
//! the reply is made.
//!
//! An upload's body is not read whole: after the checks that need no body
//! and those of its file ([`Se::upload`]), and only then `100 Continue`,
//! it is streamed into its file, each read within [`BODY_WITHIN`] and at
//! most [`UPLOAD_LIMIT`] bytes in all (413 beyond). A refusal before the
//! body, and a failure partway, close the connection, after the reply and
//! a short wait for what the client still sends ([`linger`]), so that it
//! reads the reply rather than a reset. A download's file
//! is sent from its handle, which holds the file's shared lock until the
//! last byte.

use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_http::body::BodyReader;
use ferrite_http::head::{
    Framing, Limits, RequestHead, ResponseHead, read_request_head, write_continue,
    write_response_head,
};
use ferrite_http::host::{Authority, origin_admitted};
use ferrite_http::ws::{self, FrameWriter, MessageReader, Role, WsError, close};
use ferrite_se_api::{
    self as api, ApiToken, Check, ClientFrame, CpuAddress, FieldError, ListJobsQuery, Operation,
    PathParams, Pointer, Problem, ProblemType, Query, QueryValue, Route,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::cpc::files::{self, File, Preconditions};
use crate::cpc::paths::Paths;
use crate::cpc::{CpuOrder, Steps};
use crate::events::{Events, Out};
use crate::jobs::Origin;
use crate::library::serve::{self as media, Partway, UPLOAD_LIMIT};
use crate::socket::Socket;
use crate::{Se, problem};

mod tunnel;

/// A request's head must arrive within this (openapi.yaml).
pub const HEAD_WITHIN: Duration = Duration::from_secs(30);
/// An idle connection is closed after this.
pub const IDLE: Duration = Duration::from_secs(120);
/// A body is read within this.
pub const BODY_WITHIN: Duration = Duration::from_secs(30);
/// The SE pings a WebSocket's client it has not heard from for this long.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// An event stream that has not answered for this long is closed.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(75);
/// A write that the client does not take within this ends its connection.
const WRITE_WITHIN: Duration = Duration::from_secs(30);
/// How long a connection's end waits for what the client still sends
/// ([`linger`]).
const LINGER: Duration = Duration::from_secs(2);

/// The methods a CORS preflight is answered with.
const ALLOW_METHODS: &str = "GET, POST, PUT, PATCH, DELETE";
/// The fields a CORS preflight allows.
const ALLOW_HEADERS: &str = "Authorization, Content-Type, Accept, If-Match, If-None-Match, \
                             Ferrite-Acting-User, Ferrite-Request-Id";
/// The fields a page may read of a reply.
const EXPOSE_HEADERS: &str = "ETag, Location, Ferrite-Event-Sequence";

/// How long a read may wait.
#[derive(Clone, Copy, Debug)]
enum Bound {
    /// Until this time, for all reads together.
    Until(Instant),
    /// This long, for each read.
    Each(Duration),
}

/// The connection's reading half, each read within its bound.
struct Timed {
    stream: Socket,
    bound: Bound,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let timeout = match self.bound {
            Bound::Until(t) => {
                let left = t.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "the time is over"));
                }
                left
            }
            Bound::Each(d) => d,
        };
        self.stream.set_read_timeout(Some(timeout))?;
        self.stream.read(buf)
    }
}

/// A reply's body.
#[derive(Debug)]
enum Body {
    /// These bytes.
    Bytes(Vec<u8>),
    /// A file's first bytes, this many: a download, its handle holding
    /// the file's lock until the last byte is sent.
    File(std::fs::File, u64),
}

impl Body {
    fn is_empty(&self) -> bool {
        match self {
            Self::Bytes(b) => b.is_empty(),
            Self::File(..) => false,
        }
    }
}

/// A reply.
#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    content_type: &'static str,
    body: Body,
    /// A problem, its body made as it is written ([`write_reply`]),
    /// without a directory of the host's.
    problem: Option<Box<Problem>>,
}

impl Reply {
    fn json<T: Serialize>(status: u16, value: &T) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: "application/json",
            body: Body::Bytes(serde_json::to_vec(value).expect("the SE's replies serialize")),
            problem: None,
        }
    }

    fn problem(p: Problem) -> Self {
        Self {
            status: p.status.unwrap_or(500),
            headers: Vec::new(),
            content_type: "application/problem+json",
            body: Body::Bytes(Vec::new()),
            problem: Some(Box::new(p)),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: "",
            body: Body::Bytes(Vec::new()),
            problem: None,
        }
    }

    /// 200 with a file's bytes, as `application/octet-stream`.
    fn file(file: std::fs::File, length: u64) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            content_type: api::OCTET_STREAM,
            body: Body::File(file, length),
            problem: None,
        }
    }

    /// 200 with a text of the media type `content_type`.
    fn text(content_type: &'static str, text: String) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            content_type,
            body: Body::Bytes(text.into_bytes()),
            problem: None,
        }
    }

    /// 202 with the job, and where to find it.
    fn accepted(job: &api::Job) -> Self {
        let mut r = Self::json(202, job);
        r.headers
            .push(("Location", format!("{}/jobs/{}", api::V1, job.id)));
        r
    }

    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

impl From<Problem> for Reply {
    fn from(p: Problem) -> Self {
        Self::problem(p)
    }
}

/// A problem without a type of the API's: the codec's answers (400, 413,
/// 414, 431, 501, 505, 417).
fn codec(status: u16, detail: String) -> Problem {
    Problem {
        status: Some(status),
        detail: Some(detail),
        ..Problem::default()
    }
}

/// 422 for one thing refused.
fn invalid(error: FieldError) -> Problem {
    Problem::invalid(vec![error])
}

/// What follows a request on its connection.
enum Next {
    /// The next request.
    Keep,
    /// The connection is closed.
    Close,
}

/// The HTTP side of an SE.
pub(crate) struct Http {
    authority: Authority,
    allow_origins: Vec<String>,
    token: ApiToken,
}

impl Http {
    /// For an SE that listens on `listen_host` and answers to
    /// `host_names` too (`[se] host_names`), admitting the pages of
    /// `allow_origins` and the clients that present `token`.
    pub(crate) fn new(
        listen_host: &str,
        host_names: &[String],
        allow_origins: &[String],
        token: ApiToken,
    ) -> Self {
        Self {
            authority: host_names
                .iter()
                .fold(Authority::loopback().and(listen_host), |a, n| a.and(n)),
            allow_origins: allow_origins.to_vec(),
            token,
        }
    }

    /// The SE's token checked (D248 Q3): `GET /api/version` goes without
    /// it; any other request presents it as a bearer token.
    fn admitted(&self, head: &RequestHead, path: &str) -> Result<(), Reply> {
        if head.method == "GET" && path == format!("{}/version", api::API) {
            return Ok(());
        }
        let presented = head
            .headers
            .get("authorization")
            .and_then(api::token::presented);
        match presented {
            Some(t) if self.token.matches(t) => Ok(()),
            presented => {
                let (problem, challenge) = api::token::refusal(presented.is_some());
                Err(Reply::from(problem).with("WWW-Authenticate", challenge))
            }
        }
    }

    /// Serves a connection's requests until it closes.
    pub(crate) fn connection(&self, se: &Arc<Se>, stream: Socket) {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(WRITE_WITHIN));
        let mut w = stream.clone();
        let mut r = BufReader::new(Timed {
            stream,
            bound: Bound::Until(Instant::now() + IDLE),
        });
        loop {
            // The next request's first byte, within the idle time; then
            // its head within its own.
            r.get_mut().bound = Bound::Until(Instant::now() + IDLE);
            match r.fill_buf() {
                Ok([]) | Err(_) => break,
                Ok(_) => {}
            }
            r.get_mut().bound = Bound::Until(Instant::now() + HEAD_WITHIN);
            let head = match read_request_head(&mut r, &Limits::DEFAULT) {
                Ok(head) => head,
                Err(e) => {
                    if let Some(status) = e.status() {
                        let sequence = se.events.last();
                        let _ = write_reply(
                            &mut w,
                            sequence,
                            &[],
                            codec(status, e.to_string()).into(),
                            true,
                            &Answered::new(&se.paths),
                        );
                    }
                    break;
                }
            };
            r.get_mut().bound = Bound::Until(Instant::now() + BODY_WITHIN);
            match self.request(se, &head, r, &mut w) {
                (Next::Keep, Some(again)) => r = again,
                _ => break,
            }
        }
        linger(&w);
        let _ = w.shutdown(Shutdown::Both);
    }

    /// The CORS fields of a reply to an admitted `Origin`.
    fn cors(origin: Option<&str>) -> Vec<(&'static str, String)> {
        origin.map_or_else(Vec::new, |o| {
            vec![
                ("Access-Control-Allow-Origin", o.to_string()),
                ("Vary", "Origin".into()),
                ("Access-Control-Expose-Headers", EXPOSE_HEADERS.into()),
            ]
        })
    }

    /// Serves one request, and logs it where it is an operation or fails
    /// (FE0816I, D244 Q1); the reader back where the connection goes on.
    fn request(
        &self,
        se: &Arc<Se>,
        head: &RequestHead,
        r: BufReader<Timed>,
        w: &mut Socket,
    ) -> (Next, Option<BufReader<Timed>>) {
        let origin = Origin {
            acting_user: head.headers.get(api::ACTING_USER).map(str::to_string),
            request_id: head
                .headers
                .get(api::REQUEST_ID)
                .filter(|id| api::is_request_id(id))
                .map(str::to_string),
        };
        let from = w.peer_addr().ok();
        let answered = Answered::new(&se.paths);
        let next = self.answer(se, head, r, w, (from, &origin), &answered);
        se.operation(&head.method, &head.target, from, &origin, answered.take());
        next
    }

    /// Serves one request: its reply recorded in `answered`.
    fn answer(
        &self,
        se: &Arc<Se>,
        head: &RequestHead,
        mut r: BufReader<Timed>,
        w: &mut Socket,
        client: (Option<SocketAddr>, &Origin),
        answered: &Answered,
    ) -> (Next, Option<BufReader<Timed>>) {
        // Read before the reply is made: the reply reflects at least the
        // events up to it.
        let sequence = se.events.last();
        let framing = head.framing();
        let keep = head.keep_alive();
        // An answer before the body is read closes the connection, unless
        // there is no body.
        let early = |w: &mut Socket, cors: &[(&'static str, String)], reply: Reply| {
            let close = !keep || !matches!(framing, Ok(Framing::Empty));
            let ok = write_reply(w, sequence, cors, reply, close, answered).is_ok();
            if close || !ok {
                Next::Close
            } else {
                Next::Keep
            }
        };
        let checked = (|| {
            let framing = framing
                .as_ref()
                .map_err(|e| Reply::from(codec(e.status().unwrap_or(400), e.to_string())))?;
            let host = head.headers.get("host").unwrap_or_default();
            if !self.authority.admits(host) {
                return Err(problem(
                    ProblemType::Misdirected,
                    421,
                    format!("this SE does not serve the host `{host}`"),
                )
                .into());
            }
            if !origin_admitted(&head.headers, &self.allow_origins) {
                return Err(problem(
                    ProblemType::Forbidden,
                    403,
                    "the Origin is not one of [se] allow_origins",
                )
                .into());
            }
            Ok(*framing)
        })();
        let framing = match checked {
            Ok(f) => f,
            Err(reply) => return (early(w, &[], reply), None),
        };
        let origin = head.headers.get("origin");
        let cors = Self::cors(origin);
        if head.method == "OPTIONS"
            && origin.is_some()
            && head.headers.get("access-control-request-method").is_some()
        {
            let mut reply = Reply::empty(204)
                .with("Access-Control-Allow-Methods", ALLOW_METHODS)
                .with("Access-Control-Allow-Headers", ALLOW_HEADERS)
                .with("Access-Control-Max-Age", "600");
            if head
                .headers
                .get("access-control-request-private-network")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            {
                reply = reply.with("Access-Control-Allow-Private-Network", "true");
            }
            return (early(w, &cors, reply), Some(r));
        }
        let (path, query) = head
            .target
            .split_once('?')
            .unwrap_or((head.target.as_str(), ""));
        if let Err(reply) = self.admitted(head, path) {
            // An upgrade refused closes its connection, as one answered
            // before its body.
            if head.headers.get("upgrade").is_some() {
                let _ = write_reply(w, sequence, &cors, reply, true, answered);
                return (Next::Close, None);
            }
            return (early(w, &cors, reply), Some(r));
        }
        if !path.starts_with('/') {
            let reply = codec(400, "a request target that is not a path".into()).into();
            return (early(w, &cors, reply), None);
        }
        let prepared = match self.prepare(se, head, path, query) {
            Ok(p) => p,
            Err(reply) => return (early(w, &cors, reply), Some(r)),
        };
        if prepared.op.upgrade {
            // The tunnel's session is taken before the handshake is
            // answered, so that a CPC without one is 409 (D241 Q4).
            if prepared.op.id == "tn3270Tunnel" {
                let take = || se.tn3270().and_then(|a| tunnel::connect(&a));
                if let Some(session) = handshake(head, sequence, &cors, w, answered, take) {
                    tunnel::relay(r, w, session.into());
                }
            } else if handshake(head, sequence, &cors, w, answered, || Ok(())).is_some() {
                stream(se, r, w, client);
            }
            return (Next::Close, None);
        }
        if media::streams(prepared.op.id) {
            return upload(se, head, &prepared, (sequence, &cors), r, w, answered);
        }
        let body = if framing == Framing::Empty {
            Vec::new()
        } else {
            match head.expects_continue() {
                Ok(true) => {
                    if write_continue(w).is_err() {
                        return (Next::Close, None);
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    let reply = codec(417, e.to_string()).into();
                    return (early(w, &cors, reply), None);
                }
            }
            match BodyReader::new(&mut r, framing, &Limits::DEFAULT).read_whole() {
                Ok(body) => body,
                Err(e) => {
                    if let Some(status) = e.status() {
                        let _ = write_reply(
                            w,
                            sequence,
                            &cors,
                            codec(status, e.to_string()).into(),
                            true,
                            answered,
                        );
                    }
                    return (Next::Close, None);
                }
            }
        };
        let reply = perform(se, &prepared, &body);
        let close = !keep;
        if write_reply(w, sequence, &cors, reply, close, answered).is_err() || close {
            return (Next::Close, None);
        }
        (Next::Keep, Some(r))
    }

    /// The checks that need no body.
    fn prepare(
        &self,
        se: &Se,
        head: &RequestHead,
        path: &str,
        query: &str,
    ) -> Result<Prepared, Reply> {
        let (op, mut params) = match api::route(&head.method, path) {
            Route::Found(op, params) => (op, params),
            Route::NotFound => {
                return Err(
                    problem(ProblemType::NotFound, 404, format!("no resource {path}")).into(),
                );
            }
            Route::MethodNotAllowed(methods) => {
                let allow = methods
                    .iter()
                    .map(|m| m.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(
                    Reply::from(codec(405, format!("{path} takes {allow}"))).with("Allow", allow)
                );
            }
        };
        let mut errors = params.check(op).err().unwrap_or_default();
        let mut jobs_query = ListJobsQuery::default();
        if op.id == "listJobs" {
            match ListJobsQuery::parse(query) {
                Ok(q) => jobs_query = q,
                Err(e) => errors.extend(e),
            }
        } else {
            match api::parse_query(query) {
                Ok(pairs) => errors.extend(
                    pairs
                        .iter()
                        .filter(|(n, _)| !op.query.contains(&n.as_str()))
                        .map(|(n, _)| {
                            FieldError::parameter(n, "not a parameter of this operation")
                        }),
                ),
                Err(e) => errors.push(e),
            }
        }
        let request_id = head.headers.get(api::REQUEST_ID).map(str::to_string);
        if head.headers.count(api::REQUEST_ID) > 1
            || request_id
                .as_deref()
                .is_some_and(|id| !api::is_request_id(id))
        {
            errors.push(FieldError::parameter(api::REQUEST_ID, "not a request id"));
        }
        if !errors.is_empty() {
            return Err(Problem::invalid(errors).into());
        }
        // The CPC in any case, as an image; from here on by its own name.
        if let Some(value) = params.get("cpc")
            && !value.eq_ignore_ascii_case(&se.name)
        {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!("this SE has no CPC `{value}`"),
            )
            .into());
        }
        params.set("cpc", &se.name);
        // An image by the name `listImages` gives it, in any case; one that
        // is not there now is shown and takes no other operation (D247
        // step 5a).
        let shown = matches!(op.id, "getImage" | "listCpus" | "removeImage");
        let image = params
            .get("image")
            .map(|name| se.image_at(name, shown))
            .transpose()?;
        if op.later || !BUILT.contains(&op.id) {
            return Err(problem(
                ProblemType::Later,
                501,
                format!("{} is not built yet", op.id),
            )
            .into());
        }
        Ok(Prepared {
            op,
            job: params.get("job").map(str::to_string),
            jobs_query,
            query: query.to_string(),
            accept: head.headers.get("accept").map(str::to_string),
            content_type: head.headers.get("content-type").map(str::to_string),
            if_match: head.headers.get("if-match").map(str::to_string),
            if_none_match: head.headers.get("if-none-match").map(str::to_string),
            origin: Origin {
                acting_user: head.headers.get(api::ACTING_USER).map(str::to_string),
                request_id,
            },
            params,
            image,
        })
    }
}

/// The WebSocket handshake of `/events` and `/tn3270`: what `take` takes
/// for the connection once the handshake is good, and `101`; a refused
/// handshake, or `take`'s problem, is answered and ends the connection.
fn handshake<T>(
    head: &RequestHead,
    sequence: u64,
    cors: &[(&'static str, String)],
    w: &mut Socket,
    answered: &Answered,
    take: impl FnOnce() -> Result<T, Problem>,
) -> Option<T> {
    let mut response = match ws::accept(head) {
        Ok(response) => response,
        Err(refused) => {
            let mut response = refused.response_head();
            answered.reply.set(Some((response.status, None)));
            response
                .headers
                .add(api::EVENT_SEQUENCE, sequence.to_string());
            response.headers.add("Content-Length", "0");
            response.headers.add("Connection", "close");
            let _ = write_response_head(w, &response);
            let _ = w.shutdown(Shutdown::Both);
            return None;
        }
    };
    let taken = match take() {
        Ok(taken) => taken,
        Err(p) => {
            let _ = write_reply(w, sequence, cors, p.into(), true, answered);
            let _ = w.shutdown(Shutdown::Both);
            return None;
        }
    };
    response
        .headers
        .add(api::EVENT_SEQUENCE, sequence.to_string());
    for (name, value) in cors {
        response.headers.add(*name, value.clone());
    }
    answered.reply.set(Some((response.status, None)));
    write_response_head(w, &response)
        .and_then(|()| w.flush())
        .ok()
        .map(|()| taken)
}

/// The operations steps 3a to 3d of D229, D242's and D244's build: every
/// operation of the document; one not in it would answer 501 `later`.
const BUILT: &[&str] = &[
    "getVersion",
    "getHost",
    "listSystems",
    "fetchRelease",
    "checkSystem",
    "listCpcs",
    "getCpc",
    "changeCpcSettings",
    "powerOn",
    "powerOff",
    "powerOnReset",
    "deactivate",
    "activate",
    "load",
    "listDumps",
    "dump",
    "getDumpPart",
    "listImages",
    "addImage",
    "getImage",
    "removeImage",
    "start",
    "stop",
    "restart",
    "interrupt",
    "reset",
    "storeStatus",
    "checkstop",
    "listCpus",
    "getCpu",
    "displayRegisters",
    "alterRegisters",
    "displayStorage",
    "alterStorage",
    "displayKeys",
    "alterKeys",
    "setRate",
    "listCompares",
    "setCompare",
    "clearCompares",
    "clearCompare",
    "displayTrace",
    "listConsoles",
    "consoleInput",
    "consoleCancel",
    "consoleOutput",
    "tn3270Tunnel",
    "runScript",
    "listJobs",
    "getJob",
    "cancelJob",
    "listMedia",
    "downloadMedium",
    "uploadMedium",
    "deleteMedium",
    "newDasd",
    "checkDasd",
    "copyDasd",
    "events",
    "getConfiguration",
    "putConfiguration",
    "listProfiles",
    "getProfile",
    "putProfile",
    "deleteProfile",
    "getIocpSource",
    "putIocpSource",
    "listIocds",
    "getIocdsSlot",
    "changeIocdsSlot",
    "eraseIocds",
    "buildIocds",
    "getIocpReport",
    "getIocds",
    "getDeviceMap",
    "putDeviceMap",
    "getDeviceMapEntry",
    "putDeviceMapEntry",
    "deleteDeviceMapEntry",
    "listDevices",
    "getDevice",
    "mount",
    "unmount",
    "offload",
    "listFaults",
    "setFault",
    "clearFaults",
    "listHardwareMessages",
    "deleteHardwareMessage",
    "getLog",
];

/// A request that passed the checks that need no body.
struct Prepared {
    op: &'static Operation,
    job: Option<String>,
    jobs_query: ListJobsQuery,
    /// The query string, without its `?`.
    query: String,
    /// `Accept`.
    accept: Option<String>,
    /// `Content-Type`.
    content_type: Option<String>,
    /// `If-Match`.
    if_match: Option<String>,
    /// `If-None-Match`.
    if_none_match: Option<String>,
    origin: Origin,
    /// The path's parameters, checked.
    params: PathParams,
    /// The image the path names, by its own name.
    image: Option<String>,
}

impl Prepared {
    /// The image the path names, as it is now: 404 where it went since.
    fn image_of(&self, se: &Se) -> Result<api::Image, Problem> {
        let name = self.image.as_deref().unwrap_or_default();
        se.image(name).ok_or_else(|| {
            problem(
                ProblemType::NotFound,
                404,
                format!("this SE has no image `{name}`"),
            )
        })
    }

    /// The query's parameters as `Q`: 422 for those refused.
    fn query<Q: Query>(&self) -> Result<Q, Problem> {
        Q::parse(&self.query).map_err(Problem::invalid)
    }

    /// The media file a request names, with its preconditions.
    fn library(&self) -> Result<media::Request, Problem> {
        media::Request::of(
            self.query::<api::MediaFileQuery>()?,
            self.if_match.clone(),
            self.if_none_match.clone(),
        )
    }

    /// A write's preconditions (D220 E1).
    fn preconditions(&self) -> Preconditions {
        Preconditions {
            if_match: self.if_match.clone(),
            if_none_match: self.if_none_match.clone(),
        }
    }

    /// The configuration file the path names (D242).
    fn file(&self) -> Result<File, Problem> {
        File::of(self.op.id, &self.params)
    }

    /// The path's CPU address (`address`), checked in [`Server::prepare`].
    fn cpu(&self) -> CpuAddress {
        self.params
            .get("address")
            .and_then(|a| CpuAddress::from_query(a).ok())
            .expect("checked as the path")
    }

    /// The path's IOCDS slot (`slot`), checked by the operation.
    fn slot(&self) -> &str {
        self.params.get("slot").unwrap_or_default()
    }

    /// The path's device number (`device`), checked in
    /// [`Server::prepare`].
    fn device(&self) -> api::DeviceNumber {
        api::DeviceNumber(
            self.params
                .get("device")
                .expect("checked as the path")
                .to_string(),
        )
    }
}

/// Whether `Accept` prefers `application/octet-stream` to JSON.
fn wants_octets(accept: Option<&str>) -> bool {
    prefers(accept, api::OCTET_STREAM)
}

/// Whether `Accept` prefers `other` to JSON (RFC 9110 12.5.1): each
/// weighs as the most specific range that matches it, and JSON is the
/// answer where they weigh the same, or nothing is accepted.
fn prefers(accept: Option<&str>, other: &str) -> bool {
    let Some(accept) = accept else {
        return false;
    };
    let weight = |offered: &str| -> f32 {
        let (kind, _) = offered.split_once('/').unwrap_or((offered, ""));
        let mut best = (0u8, 0.0f32);
        for range in accept.split(',') {
            let mut parts = range.split(';');
            let name = parts.next().unwrap_or_default().trim();
            let specific = if name.eq_ignore_ascii_case(offered) {
                3
            } else if name
                .strip_suffix("/*")
                .is_some_and(|t| t.eq_ignore_ascii_case(kind))
            {
                2
            } else if name == "*/*" {
                1
            } else {
                continue;
            };
            let q = parts
                .filter_map(|p| p.trim().split_once('='))
                .find(|(n, _)| n.trim().eq_ignore_ascii_case("q"))
                .map_or(1.0, |(_, v)| v.trim().parse().unwrap_or(0.0));
            if specific > best.0 {
                best = (specific, q);
            }
        }
        best.1
    };
    weight(other) > weight(api::JSON)
}

/// A configuration file's reply (D242 Q1): the IOCP source as text, the
/// others as JSON (`TomlDocument`) or as the TOML stored, as `Accept`
/// prefers, with their ETag.
fn file_reply(
    file: &File,
    text: String,
    tag: String,
    accept: Option<&str>,
) -> Result<Reply, Problem> {
    let reply = if !file.is_toml() {
        Reply::text(api::TEXT, text)
    } else if prefers(accept, api::TOML) {
        Reply::text(api::TOML, text).with("Vary", "Accept")
    } else {
        Reply::json(200, &files::table(file, &text)?).with("Vary", "Accept")
    };
    Ok(reply.with("ETag", tag))
}

/// A request's body as `T`, checked: empty as `T`'s default.
fn body<T: DeserializeOwned + Default + Check>(body: &[u8]) -> Result<T, Problem> {
    if body.is_empty() {
        return Ok(T::default());
    }
    let value: T = serde_json::from_slice(body)
        .map_err(|e| invalid(FieldError::member(&Pointer::root(), e.to_string())))?;
    value.check().map_err(Problem::invalid)?;
    Ok(value)
}

/// A request's body as `T`, checked: an operation that needs one
/// refuses an empty body.
fn required<T: DeserializeOwned + Check>(raw: &[u8]) -> Result<T, Problem> {
    if raw.is_empty() {
        return Err(invalid(FieldError::member(
            &Pointer::root(),
            "this operation needs a body",
        )));
    }
    let value: T = serde_json::from_slice(raw)
        .map_err(|e| invalid(FieldError::member(&Pointer::root(), e.to_string())))?;
    value.check().map_err(Problem::invalid)?;
    Ok(value)
}

/// The CPU order of an operation that orders the image's CPUs.
fn cpu_order(id: &str) -> Option<CpuOrder> {
    Some(match id {
        "start" => CpuOrder::Start,
        "stop" => CpuOrder::Stop,
        "restart" => CpuOrder::Restart,
        "interrupt" => CpuOrder::Interrupt,
        "checkstop" => CpuOrder::CheckStop,
        "storeStatus" => CpuOrder::StoreStatus,
        _ => return None,
    })
}

/// The steps of `runScript`: a `text/plain` body is them, in UTF-8, a
/// JSON one names their file (`{"file": ...}`).
fn steps(content_type: Option<&str>, raw: &[u8]) -> Result<Steps, Problem> {
    let media = content_type
        .and_then(|t| t.split(';').next())
        .map(|t| t.trim().to_ascii_lowercase());
    match media.as_deref() {
        Some("text/plain") => {
            let text = std::str::from_utf8(raw).map_err(|e| {
                invalid(FieldError::member(
                    &Pointer::root(),
                    format!("the steps are not UTF-8: {e}"),
                ))
            })?;
            if text.is_empty() {
                return Err(invalid(FieldError::member(
                    &Pointer::root(),
                    "this operation needs a body: the steps",
                )));
            }
            Ok(Steps::Text(text.to_string()))
        }
        None | Some("application/json") => {
            let request: api::RunScriptRequest = required(raw)?;
            Ok(Steps::File(request.file))
        }
        Some(other) => Err(invalid(FieldError::member(
            &Pointer::root(),
            format!(
                "a body of {other}: runScript takes the steps as text/plain or their file as \
                 application/json"
            ),
        ))),
    }
}

/// No body: an operation that takes none refuses one.
fn no_body(body: &[u8]) -> Result<(), Problem> {
    if body.is_empty() {
        Ok(())
    } else {
        Err(invalid(FieldError::member(
            &Pointer::root(),
            "this operation takes no body",
        )))
    }
}

/// Performs an operation.
fn perform(se: &Arc<Se>, p: &Prepared, raw: &[u8]) -> Reply {
    let result = (|| -> Result<Reply, Problem> {
        Ok(match p.op.id {
            "getVersion" => {
                no_body(raw)?;
                Reply::json(
                    200,
                    &api::Version {
                        versions: vec![api::VERSION.into()],
                        ferrite: se.version.clone(),
                        commit: se.commit.clone(),
                        cpc_protocols: Some(crate::cpc::SPOKEN.to_vec()),
                        instance: se.events.instance().to_string(),
                    },
                )
            }
            "getHost" => {
                no_body(raw)?;
                Reply::json(200, &se.host())
            }
            "listSystems" => {
                no_body(raw)?;
                Reply::json(200, &se.systems()?)
            }
            "fetchRelease" => {
                no_body(raw)?;
                let system = p.params.get("system").unwrap_or_default();
                Reply::accepted(&se.fetch_release(system, &p.origin)?)
            }
            "checkSystem" => {
                let request: api::CheckSystemRequest = required(raw)?;
                Reply::json(200, &se.check_system(&request)?)
            }
            "listCpcs" => {
                no_body(raw)?;
                Reply::json(200, &[se.summary()])
            }
            "getCpc" => {
                no_body(raw)?;
                Reply::json(200, &se.cpc())
            }
            "changeCpcSettings" => {
                let request: api::CpcSettings = required(raw)?;
                Reply::json(200, &se.change_settings(&request)?)
            }
            "listImages" => {
                no_body(raw)?;
                Reply::json(200, &se.images())
            }
            "getImage" => {
                no_body(raw)?;
                Reply::json(200, &p.image_of(se)?)
            }
            "listCpus" => {
                no_body(raw)?;
                Reply::json(200, &p.image_of(se)?.cpus)
            }
            "downloadMedium" => {
                no_body(raw)?;
                let (file, length, tag) = se.download(&p.library()?)?;
                Reply::file(file, length).with("ETag", tag)
            }
            "deleteMedium" => {
                no_body(raw)?;
                se.delete(&p.library()?)?;
                Reply::empty(204)
            }
            "newDasd" => {
                let request: api::DasdInit = required(raw)?;
                Reply::accepted(&se.new_dasd(&request, &p.origin)?)
            }
            "checkDasd" => {
                let request: api::DasdCheck = required(raw)?;
                Reply::accepted(&se.check_dasd(&request, &p.origin)?)
            }
            "copyDasd" => {
                let request: api::DasdCopy = required(raw)?;
                Reply::accepted(&se.copy_dasd(&request, &p.origin)?)
            }
            "listMedia" => {
                no_body(raw)?;
                let query = p.query::<api::ListMediaQuery>()?;
                Reply::json(200, &se.media(query.library)?)
            }
            "listJobs" => {
                no_body(raw)?;
                Reply::json(200, &se.jobs.list(p.jobs_query.request_id.as_deref()))
            }
            "listHardwareMessages" => {
                no_body(raw)?;
                Reply::json(200, &se.hardware_messages())
            }
            "deleteHardwareMessage" => {
                no_body(raw)?;
                // Checked as a number before (`PathParams::check`).
                let number = p.params.get("number").and_then(|n| n.parse().ok());
                se.delete_hardware_message(number.unwrap_or_default())?;
                Reply::empty(204)
            }
            "getLog" => {
                no_body(raw)?;
                Reply::json(200, &se.read_log(&p.query::<api::LogQuery>()?)?)
            }
            "getJob" => {
                no_body(raw)?;
                let id = p.job.as_deref().unwrap_or_default();
                let job = se
                    .jobs
                    .get(id)
                    .ok_or_else(|| problem(ProblemType::NotFound, 404, format!("no job {id}")))?;
                Reply::json(200, &job)
            }
            "cancelJob" => {
                no_body(raw)?;
                se.jobs
                    .cancel(&se.events, p.job.as_deref().unwrap_or_default())?;
                Reply::empty(202)
            }
            "powerOn" => {
                no_body(raw)?;
                Reply::accepted(&se.power_on(&p.origin)?)
            }
            "powerOff" => {
                let request: api::PowerOffRequest = body(raw)?;
                Reply::accepted(&se.power_off(&request, &p.origin)?)
            }
            "addImage" => {
                let request: api::AddImage = required(raw)?;
                Reply::accepted(&se.add_image(&request, &p.origin)?)
            }
            "removeImage" => {
                no_body(raw)?;
                let q = p.query::<api::RemoveImageQuery>()?;
                let discard = q.discard_changes == Some(true);
                Reply::accepted(&se.remove_image(
                    p.image.as_deref().unwrap_or_default(),
                    discard,
                    &p.origin,
                )?)
            }
            "powerOnReset" => {
                let request: api::PowerOnResetRequest = body(raw)?;
                Reply::accepted(&se.power_on_reset(&request, &p.origin)?)
            }
            "deactivate" => {
                let request: api::DeactivateRequest = body(raw)?;
                Reply::accepted(&se.deactivate(&request, &p.origin)?)
            }
            "activate" => {
                let request: api::ActivateRequest = body(raw)?;
                Reply::accepted(&se.activate(&request, &p.origin)?)
            }
            "load" => {
                let request: api::LoadRequest = body(raw)?;
                Reply::accepted(&se.load(&request, &p.origin)?)
            }
            "runScript" => {
                let steps = steps(p.content_type.as_deref(), raw)?;
                Reply::accepted(&se.run_script(steps, &p.origin)?)
            }
            "listDumps" => {
                no_body(raw)?;
                Reply::json(200, &se.dumps()?)
            }
            "dump" => {
                no_body(raw)?;
                Reply::accepted(&se.dump(&p.origin)?)
            }
            "getDumpPart" => {
                no_body(raw)?;
                let (content_type, body) = se.dump_part(
                    p.params.get("dump").unwrap_or_default(),
                    p.params.get("part").unwrap_or_default(),
                )?;
                Reply {
                    status: 200,
                    headers: Vec::new(),
                    content_type,
                    body: Body::Bytes(body),
                    problem: None,
                }
            }
            id if cpu_order(id).is_some() => {
                let request: api::OptionalCpu = body(raw)?;
                let order = cpu_order(id).expect("an order of the image's CPUs");
                let disruptive = p.op.disruptive(request.cpu.is_some());
                Reply::json(200, &se.cpu_order(order, request.cpu, disruptive)?)
            }
            "getCpu" => {
                no_body(raw)?;
                Reply::json(200, &se.cpu_display(p.cpu())?)
            }
            "displayRegisters" => {
                no_body(raw)?;
                let set = p
                    .params
                    .get("set")
                    .and_then(|s| api::RegisterSetName::from_query(s).ok())
                    .expect("checked as the path");
                Reply::json(200, &se.registers(p.cpu(), &set)?)
            }
            "alterRegisters" => {
                let set = p
                    .params
                    .get("set")
                    .and_then(|s| api::RegisterSetName::from_query(s).ok())
                    .expect("checked as the path");
                let body: api::RegisterSet = required(raw)?;
                Reply::json(200, &se.alter_registers(p.cpu(), &set, &body)?)
            }
            "displayStorage" => {
                no_body(raw)?;
                let block = se.storage(&p.query::<api::StorageQuery>()?)?;
                let reply = if wants_octets(p.accept.as_deref()) {
                    Reply {
                        status: 200,
                        headers: Vec::new(),
                        content_type: api::OCTET_STREAM,
                        body: Body::Bytes(block.data.to_bytes().unwrap_or_default()),
                        problem: None,
                    }
                } else {
                    Reply::json(200, &block)
                };
                reply.with("Vary", "Accept")
            }
            "alterStorage" => {
                let block: api::StorageBlock = required(raw)?;
                se.alter_storage(&block)?;
                Reply::empty(204)
            }
            "displayKeys" => {
                no_body(raw)?;
                Reply::json(200, &se.keys(&p.query::<api::KeysQuery>()?)?)
            }
            "alterKeys" => {
                let body: api::StorageKeys = required(raw)?;
                Reply::json(200, &se.alter_keys(&body)?)
            }
            "reset" => {
                let request: api::ResetRequest = required(raw)?;
                let clear = match request.kind {
                    api::ResetType::Normal => false,
                    api::ResetType::Clear => true,
                    api::ResetType::Unknown(_) => unreachable!("checked as the request"),
                };
                let disruptive = p.op.disruptive(false);
                Reply::json(
                    200,
                    &se.cpu_order(CpuOrder::Reset { clear }, None, disruptive)?,
                )
            }
            "setRate" => {
                let request: api::SetRateRequest = required(raw)?;
                let rate = match request.rate {
                    api::Rate::Process => ferrite_control::Rate::Process,
                    api::Rate::Step => ferrite_control::Rate::Step,
                    api::Rate::Unknown(_) => unreachable!("checked as the request"),
                };
                let disruptive = p.op.disruptive(request.cpu.is_some());
                Reply::json(
                    200,
                    &se.cpu_order(CpuOrder::Rate(rate), request.cpu, disruptive)?,
                )
            }
            "listCompares" => {
                no_body(raw)?;
                Reply::json(200, &se.compares()?)
            }
            "setCompare" => {
                let compare: api::Compare = required(raw)?;
                let set = se.set_compare(&compare)?;
                let at = format!(
                    "{}/cpcs/{}/images/{}/compares/{}",
                    api::V1,
                    p.params.get("cpc").unwrap_or_default(),
                    p.image.as_deref().unwrap_or_default(),
                    set.number.unwrap_or_default()
                );
                Reply::json(201, &set).with("Location", at)
            }
            "clearCompares" => {
                no_body(raw)?;
                se.clear_compare(None)?;
                Reply::empty(204)
            }
            "clearCompare" => {
                no_body(raw)?;
                let number = p
                    .params
                    .get("number")
                    .and_then(|n| u8::from_query(n).ok())
                    .expect("checked as the path");
                se.clear_compare(Some(number))?;
                Reply::empty(204)
            }
            "displayTrace" => {
                no_body(raw)?;
                Reply::json(200, &se.trace(p.query::<api::TraceQuery>()?.last)?)
            }
            "consoleInput" => {
                let request: api::ConsoleInputRequest = required(raw)?;
                se.console_input(&p.device(), &request.text)?;
                Reply::empty(202)
            }
            "consoleCancel" => {
                no_body(raw)?;
                se.console_cancel(&p.device())?;
                Reply::empty(204)
            }
            "listConsoles" => {
                no_body(raw)?;
                Reply::json(200, &se.consoles())
            }
            "consoleOutput" => {
                no_body(raw)?;
                let query = p.query::<api::SinceQuery>()?;
                Reply::json(200, &se.console_lines(&p.device(), &query)?)
            }
            "getConfiguration" | "getDeviceMap" | "getProfile" | "getIocpSource" => {
                no_body(raw)?;
                let file = p.file()?;
                let (text, tag) = se.file(&file)?;
                file_reply(&file, text, tag, p.accept.as_deref())?
            }
            "putConfiguration" | "putDeviceMap" | "putProfile" | "putIocpSource" => {
                let file = p.file()?;
                let (status, stored, tag) =
                    se.put_file(&file, p.content_type.as_deref(), raw, &p.preconditions())?;
                Reply::json(status, &stored).with("ETag", tag)
            }
            "deleteProfile" => {
                no_body(raw)?;
                se.delete_profile(&p.file()?, &p.preconditions())?;
                Reply::empty(204)
            }
            "listProfiles" => {
                no_body(raw)?;
                Reply::json(200, &se.profiles(&p.params))
            }
            "getDeviceMapEntry" => {
                no_body(raw)?;
                let (entry, tag) = se.device_map_entry(&p.device())?;
                Reply::json(200, &entry).with("ETag", tag)
            }
            "putDeviceMapEntry" => {
                let (status, stored, tag) =
                    se.put_device_map_entry(&p.device(), raw, &p.preconditions())?;
                Reply::json(status, &stored).with("ETag", tag)
            }
            "deleteDeviceMapEntry" => {
                no_body(raw)?;
                se.delete_device_map_entry(&p.device(), &p.preconditions())?;
                Reply::empty(204)
            }
            "listIocds" => {
                no_body(raw)?;
                Reply::json(200, &se.slots()?)
            }
            "getIocdsSlot" => {
                no_body(raw)?;
                let (slot, tag) = se.slot(p.slot())?;
                Reply::json(200, &slot).with("ETag", tag)
            }
            "changeIocdsSlot" => {
                let request: api::ChangeIocdsSlotRequest = required(raw)?;
                let (slot, tag) = se.change_slot(p.slot(), &request, &p.preconditions())?;
                Reply::json(200, &slot).with("ETag", tag)
            }
            "eraseIocds" => {
                no_body(raw)?;
                se.erase_iocds(p.slot(), &p.preconditions())?;
                Reply::empty(204)
            }
            "buildIocds" => {
                let request: api::BuildIocdsRequest = body(raw)?;
                Reply::accepted(&se.build_iocds(p.slot(), &request, &p.origin)?)
            }
            "getIocpReport" => {
                no_body(raw)?;
                Reply::text(api::TEXT, se.slot_text(p.slot(), "report")?)
            }
            "getIocds" => {
                no_body(raw)?;
                Reply::text(api::TOML, se.slot_text(p.slot(), "iocds")?)
            }
            "listDevices" => {
                no_body(raw)?;
                Reply::json(200, &se.list_devices())
            }
            "getDevice" => {
                no_body(raw)?;
                Reply::json(200, &se.get_device(&p.device())?)
            }
            "mount" => {
                let medium: api::Medium = required(raw)?;
                Reply::json(200, &se.mount(&p.device(), &medium)?)
            }
            "unmount" => {
                no_body(raw)?;
                se.unmount(&p.device())?;
                Reply::empty(204)
            }
            "offload" => {
                no_body(raw)?;
                se.offload(&p.device())?;
                Reply::empty(204)
            }
            "listFaults" => {
                no_body(raw)?;
                Reply::json(200, &se.list_faults(&p.device())?)
            }
            "setFault" => {
                let fault: api::Fault = required(raw)?;
                Reply::json(200, &se.set_fault(&p.device(), &fault)?)
            }
            "clearFaults" => {
                no_body(raw)?;
                let place = p.query::<api::ClearFaultsQuery>()?.place;
                se.clear_faults(&p.device(), place.as_deref())?;
                Reply::empty(204)
            }
            other => {
                return Err(problem(
                    ProblemType::Later,
                    501,
                    format!("{other} is not built yet"),
                ));
            }
        })
    })();
    result.unwrap_or_else(Reply::from)
}

/// What a request was answered, for its entry in the log (FE0816I, D244
/// Q1): the status, and the job's id where it started one; none where
/// the connection ended before a reply.
struct Answered<'a> {
    reply: Cell<Option<(u16, Option<String>)>>,
    /// The host's directories, which no problem names.
    paths: &'a Paths,
}

impl<'a> Answered<'a> {
    fn new(paths: &'a Paths) -> Self {
        Self {
            reply: Cell::new(None),
            paths,
        }
    }

    /// The reply about to be written.
    fn reply(&self, reply: &Reply) {
        let job = (reply.status == 202)
            .then(|| {
                reply
                    .headers
                    .iter()
                    .find(|(name, _)| *name == "Location")
                    .and_then(|(_, at)| at.rsplit_once("/jobs/"))
                    .map(|(_, id)| id.to_string())
            })
            .flatten();
        self.reply.set(Some((reply.status, job)));
    }

    fn take(&self) -> Option<(u16, Option<String>)> {
        self.reply.take()
    }
}

/// Writes a reply: `Ferrite-Event-Sequence`, the CORS fields, its own,
/// and its length; `Connection: close` when the connection closes after
/// it. It is recorded in `answered`.
fn write_reply(
    w: &mut impl Write,
    sequence: u64,
    cors: &[(&'static str, String)],
    mut reply: Reply,
    close: bool,
    answered: &Answered,
) -> io::Result<()> {
    answered.reply(&reply);
    if let Some(mut p) = reply.problem.take() {
        answered.paths.problem(&mut p);
        reply.body = Body::Bytes(serde_json::to_vec(&p).expect("a problem serializes"));
    }
    let mut head = ResponseHead::new(reply.status);
    head.headers.add(api::EVENT_SEQUENCE, sequence.to_string());
    for (name, value) in cors.iter().chain(&reply.headers) {
        head.headers.add(*name, value.clone());
    }
    if !reply.body.is_empty() {
        head.headers.add("Content-Type", reply.content_type);
    }
    let length = match &reply.body {
        Body::Bytes(b) => b.len() as u64,
        Body::File(_, n) => *n,
    };
    // A 1xx or 204 has no Content-Length (RFC 9110 section 8.6).
    if !matches!(reply.status, 100..=199 | 204) {
        head.headers.add("Content-Length", length.to_string());
    }
    if close {
        head.headers.add("Connection", "close");
    }
    let mut out = Vec::with_capacity(256);
    write_response_head(&mut out, &head)?;
    match reply.body {
        Body::Bytes(body) => {
            out.extend_from_slice(&body);
            w.write_all(&out)?;
        }
        // The length the head says, and no more of a file that grew: a
        // file cut short ends the connection, as its reply is.
        Body::File(file, n) => {
            w.write_all(&out)?;
            let sent = io::copy(&mut file.take(n), w)?;
            if sent < n {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("the file ended after {sent} of {n} bytes"),
                ));
            }
        }
    }
    w.flush()
}

/// A request's body read through, with `100 Continue` sent before its
/// first read where the client waits for it: after the checks that need
/// no body, so that a refusal goes out without it.
struct Continued<'a, R> {
    body: R,
    w: &'a mut Socket,
    wanted: bool,
}

impl<R: Read> Read for Continued<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.wanted {
            self.wanted = false;
            write_continue(self.w)?;
            self.w.flush()?;
        }
        self.body.read(buf)
    }
}

/// `uploadMedium`: the checks of its file ([`Se::upload`]), then its body
/// streamed into the file. A refusal before the body closes the
/// connection without reading it; so does a failure partway, and the
/// temporary file is removed.
fn upload(
    se: &Arc<Se>,
    head: &RequestHead,
    p: &Prepared,
    (sequence, cors): (u64, &[(&'static str, String)]),
    mut r: BufReader<Timed>,
    w: &mut Socket,
    answered: &Answered,
) -> (Next, Option<BufReader<Timed>>) {
    let refuse = |w: &mut Socket, reply: Reply| {
        let _ = write_reply(w, sequence, cors, reply, true, answered);
        (Next::Close, None)
    };
    let framing = head.framing().expect("checked in Http::request");
    let wanted = match head.expects_continue() {
        Ok(wanted) => wanted,
        Err(e) => return refuse(w, codec(417, e.to_string()).into()),
    };
    let length = match framing {
        Framing::Empty => Some(0),
        Framing::Length(n) => Some(n),
        _ => None,
    };
    let mut upload = match p.library().and_then(|req| se.upload(&req, length)) {
        Ok(upload) => upload,
        Err(problem) => return refuse(w, problem.into()),
    };
    let free = |dir: &std::path::Path| se.starter.free(dir);
    // Each read within its time, the whole body as long as it takes.
    r.get_mut().bound = Bound::Each(BODY_WITHIN);
    let received = upload.receive(
        &mut Continued {
            body: BodyReader::new(&mut r, framing, &Limits::DEFAULT),
            w: &mut *w,
            wanted: wanted && framing != Framing::Empty,
        },
        UPLOAD_LIMIT,
        &free,
    );
    let reply = match received {
        Ok(()) => match upload.finish() {
            Ok((status, tag)) => Reply::empty(status).with("ETag", tag),
            Err(problem) => problem.into(),
        },
        Err(Partway::Write(e)) => return refuse(w, upload.unwritten(&e).into()),
        Err(Partway::Reserve) => return refuse(w, upload.beyond_the_room(&free).into()),
        Err(Partway::TooLarge) => {
            drop(upload);
            let p = media::too_large(format!("an upload takes {UPLOAD_LIMIT} bytes at most"));
            return refuse(w, p.into());
        }
        Err(Partway::Read(e)) => {
            drop(upload);
            return match ferrite_http::head::Error::in_io(&e)
                .and_then(ferrite_http::head::Error::status)
            {
                Some(status) => refuse(w, codec(status, e.to_string()).into()),
                None => (Next::Close, None),
            };
        }
    };
    let close = !head.keep_alive();
    if write_reply(w, sequence, cors, reply, close, answered).is_err() || close {
        return (Next::Close, None);
    }
    (Next::Keep, Some(r))
}

/// Ends the connection's writing, so that the client reads the reply to
/// its end, then reads and drops what the client still sends, for at most
/// [`LINGER`] or until it ends: a body that a refusal left unread, as a
/// client that streams an upload without `Expect: 100-continue` sends it
/// on. A close with bytes unread sends a reset (TCP), which can make the
/// client lose the reply, a 409, 412 or 413, before it reads it (RFC 9112
/// 9.6).
fn linger(w: &TcpStream) {
    let _ = w.shutdown(Shutdown::Write);
    let until = Instant::now() + LINGER;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || w.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match (&*w).read(&mut buf) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// A close's reason, cut to the 123 bytes a close frame has room for.
fn reason(text: &str) -> String {
    let mut end = text.len().min(123);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// When the SE last heard from a WebSocket's client: set by the thread
/// that reads the client's messages, read by the one that writes to it,
/// which pings a client quiet for [`PING_EVERY`] whatever it writes
/// meanwhile, since only the client's own messages keep its connection
/// from being closed after [`ANSWER_WITHIN`].
struct Heard(Mutex<Instant>);

impl Heard {
    fn new() -> Self {
        Heard(Mutex::new(Instant::now()))
    }

    /// The client was heard from just now.
    fn now(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// How long until the client is due a ping, `every` after it was
    /// last heard from and after the SE's last ping, at `pinged`; zero
    /// when it is due.
    fn due(&self, pinged: Instant, every: Duration) -> Duration {
        let heard = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        every.saturating_sub(heard.elapsed().min(pinged.elapsed()))
    }
}

/// An event stream: its frames read here, its writer on a thread of its
/// own, until either end closes it.
fn stream(
    se: &Arc<Se>,
    mut r: BufReader<Timed>,
    w: &mut Socket,
    client: (Option<SocketAddr>, &Origin),
) {
    let events = &se.events;
    let id = events.open();
    r.get_mut().bound = Bound::Each(ANSWER_WITHIN);
    let heard = Arc::new(Heard::new());
    let writer = {
        let (se, heard, mut out) = (Arc::clone(se), Arc::clone(&heard), w.clone());
        thread::Builder::new()
            .name("se-events".into())
            .spawn(move || write_stream(&se.events, id, &mut out, &heard, PING_EVERY))
            .ok()
    };
    let mut reader = MessageReader::new(Role::Server, &Limits::DEFAULT);
    loop {
        let message = reader.read(&mut r);
        if message.is_ok() {
            heard.now();
        }
        match message {
            Ok(ws::Message::Text(text)) => take(se, id, &text, client),
            Ok(ws::Message::Binary(_)) => {
                events.send(
                    id,
                    Out::Close(close::UNSUPPORTED, "a binary message on /events".into()),
                );
                break;
            }
            Ok(ws::Message::Ping(payload)) => events.send(id, Out::Pong(payload)),
            Ok(ws::Message::Pong(_)) => {}
            Ok(ws::Message::Close(_)) => {
                events.send(id, Out::Close(close::NORMAL, String::new()));
                break;
            }
            Err(WsError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                events.send(
                    id,
                    Out::Close(
                        close::NORMAL,
                        format!("no answer within {} s", ANSWER_WITHIN.as_secs()),
                    ),
                );
                break;
            }
            Err(e) => {
                if let Some(code) = e.close_code() {
                    events.send(id, Out::Close(code, reason(&e.to_string())));
                }
                break;
            }
        }
    }
    events.close(id);
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    events.remove(id);
    let _ = w.shutdown(Shutdown::Both);
}

/// Writes a stream's frames, and a ping when the client has been quiet
/// for `every` since the last one ([`Heard`]); it ends after a close, or
/// when a write fails, and then ends the connection, so that the reader
/// ends too.
fn write_stream(events: &Events, id: u64, w: &mut Socket, heard: &Heard, every: Duration) {
    let writer = FrameWriter::new(Role::Server);
    let mut pinged = Instant::now();
    'stream: loop {
        let due = heard.due(pinged, every);
        if due.is_zero() {
            if writer.ping(w, b"").is_err() {
                break;
            }
            pinged = Instant::now();
            continue;
        }
        let Some(frames) = events.next(id, due) else {
            break;
        };
        for frame in frames {
            let written = match &frame {
                Out::Text(text) => writer.text(w, text),
                Out::Pong(payload) => writer.pong(w, payload),
                Out::Close(code, why) => {
                    let _ = writer.close(w, *code, why);
                    break 'stream;
                }
            };
            if written.is_err() {
                break 'stream;
            }
        }
    }
    let _ = w.flush();
    let _ = w.shutdown(Shutdown::Both);
}

/// Takes a client's frame: a `subscribe` changes the topics, a
/// `console-input` is typed at the integrated console, and logged as an
/// operation of `client` (FE0816I, D244 Q1); any frame the SE cannot act
/// on gets an `error` frame (draft.6).
fn take(se: &Se, id: u64, text: &str, (from, origin): (Option<SocketAddr>, &Origin)) {
    let events = &se.events;
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v @ serde_json::Value::Object(_)) => v,
        Ok(_) => {
            let p = invalid(FieldError::member(&Pointer::root(), "not a JSON object"));
            events.refuse(id, None, p);
            return;
        }
        Err(e) => {
            let p = invalid(FieldError::member(
                &Pointer::root(),
                format!("not JSON: {e}"),
            ));
            events.refuse(id, None, p);
            return;
        }
    };
    let kind = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let frame: ClientFrame = match serde_json::from_value(value) {
        Ok(frame) => frame,
        Err(e) => {
            let p = invalid(FieldError::member(&Pointer::root(), e.to_string()));
            events.refuse(id, kind, p);
            return;
        }
    };
    if let Err(errors) = frame.check() {
        if let ClientFrame::ConsoleInput(frame) = &frame {
            se.console_typed(&frame.device.0, from, origin, Some(422));
        }
        events.refuse(id, kind, Problem::invalid(errors));
        return;
    }
    match frame {
        ClientFrame::Subscribe(subscribe) => events.subscribe(id, &subscribe),
        ClientFrame::ConsoleInput(frame) => {
            let typed = se.console_input(&frame.device, &frame.text);
            let refused = typed.as_ref().err().map(|p| p.status.unwrap_or(500));
            se.console_typed(&frame.device.0, from, origin, refused);
            if let Err(p) = typed {
                events.refuse(id, kind, p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_reason_fits_its_frame() {
        assert_eq!(reason("short"), "short");
        let long = "ä".repeat(100);
        let cut = reason(&long);
        assert!(cut.len() <= 123 && long.starts_with(&cut));
    }

    #[test]
    fn the_bytes_only_where_they_weigh_more_than_json() {
        assert!(!wants_octets(None));
        assert!(!wants_octets(Some("*/*")));
        assert!(!wants_octets(Some(
            "application/json, application/octet-stream"
        )));
        assert!(!wants_octets(Some("application/octet-stream;q=0, */*")));
        assert!(!wants_octets(Some("text/plain")));
        assert!(wants_octets(Some("application/octet-stream")));
        assert!(wants_octets(Some(
            "application/*;q=0.2, application/octet-stream;q=0.9"
        )));
        assert!(wants_octets(Some(
            "APPLICATION/OCTET-STREAM ; q=1, application/json ; q=0.1"
        )));
    }

    #[test]
    fn every_built_operation_is_one_of_the_document() {
        for id in BUILT {
            assert!(api::operation(id).is_some_and(|op| !op.later), "{id}");
        }
    }

    #[test]
    fn a_client_is_due_a_ping_after_it_and_the_last_ping_are_quiet() {
        let every = Duration::from_secs(30);
        let Some(long_ago) = Instant::now().checked_sub(Duration::from_secs(60)) else {
            return;
        };
        let heard = Heard::new();
        assert!(heard.due(long_ago, every) > Duration::from_secs(29));
        *heard.0.lock().unwrap() = long_ago;
        assert!(heard.due(long_ago, every).is_zero());
        assert!(heard.due(Instant::now(), every) > Duration::from_secs(29));
        heard.now();
        assert!(heard.due(long_ago, every) > Duration::from_secs(29));
    }

    #[test]
    fn a_quiet_client_is_pinged_while_its_stream_writes() {
        // The stream has a frame to write every 10 ms; the client sends
        // nothing, so it must be pinged all the same, or the SE would
        // close it after ANSWER_WITHIN.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut server = Socket::from(listener.accept().unwrap().0);
        let events = Arc::new(Events::new("C1", "test"));
        let id = events.open();
        let heard = Arc::new(Heard::new());
        let every = Duration::from_millis(200);
        let writer = {
            let (events, heard) = (Arc::clone(&events), Arc::clone(&heard));
            thread::spawn(move || write_stream(&events, id, &mut server, &heard, every))
        };
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let feeder = {
            let (events, done) = (Arc::clone(&events), Arc::clone(&done));
            thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    events.send(id, Out::Text("{}".into()));
                    thread::sleep(Duration::from_millis(10));
                }
            })
        };
        client
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        // A ping once the stream is writing: before the fix, pings came
        // only after `every` with nothing to write, so never here.
        let mut reader = MessageReader::new(Role::Client, &Limits::DEFAULT);
        let mut texts = 0;
        let start = Instant::now();
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "no ping in 20 s, with {texts} text messages"
            );
            match reader.read(&mut client) {
                Ok(ws::Message::Text(_)) => texts += 1,
                Ok(ws::Message::Ping(_)) if texts >= 5 => break,
                Ok(ws::Message::Ping(_)) => {}
                other => panic!("{other:?} after {texts} text messages, and no ping"),
            }
        }
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        feeder.join().unwrap();
        events.close(id);
        writer.join().unwrap();
    }
}
