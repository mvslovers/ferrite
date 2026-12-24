//! The media libraries' calls against a fake SE on duplexes in memory
//! (D231, D241): a download streamed, an upload after `100 Continue`,
//! without it, refused before its body and partway, its reader failing
//! and its answer lost; a delete, and the DASD jobs.

mod fake;

use std::io::{self, Read};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use fake::{Fake, Peer};
use ferrite_se_api::{
    DasdCheck, DasdCopy, DasdInit, JobState, ListMediaQuery, MediaFileQuery, MediaLibrary,
    ProblemType,
};
use ferrite_se_client::{Client, Error, Options, Precondition};

const MS: Duration = Duration::from_millis(1);
const VERSION: &str = r#"{"versions":["v1"],"ferrite":"0.9.0","instance":"a1"}"#;
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
const PROBLEM: &str = "application/problem+json";

/// A client that waits long for `100 Continue`, so that only the test
/// of its wait depends on time.
fn client(fake: &Arc<Fake>) -> Client {
    Client::new(
        fake.clone(),
        Options {
            acting_user: Some("oper".into()),
            read_timeout: Duration::from_secs(5),
            continue_wait: Duration::from_secs(5),
            ..Options::default()
        },
    )
}

fn shared(path: &str) -> MediaFileQuery {
    MediaFileQuery {
        library: Some(MediaLibrary::Shared),
        path: path.into(),
    }
}

/// Bytes that tell their places apart.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

fn next<T>(rx: &mpsc::Receiver<T>) -> T {
    rx.recv_timeout(Duration::from_secs(5)).expect("in time")
}

/// An upload's body: how much of it was read, and a failure after
/// `fail_after` bytes.
struct Source {
    bytes: Vec<u8>,
    read: usize,
    fail_after: Option<usize>,
}

impl Source {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            read: 0,
            fail_after: None,
        }
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.fail_after.is_some_and(|n| self.read >= n) {
            return Err(io::Error::other("the disk went away"));
        }
        let end = self.fail_after.unwrap_or(usize::MAX).min(self.bytes.len());
        let n = buf.len().min(end - self.read);
        buf[..n].copy_from_slice(&self.bytes[self.read..self.read + n]);
        self.read += n;
        Ok(n)
    }
}

#[test]
fn a_librarys_files_are_listed() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while let Some((head, _)) = peer.request() {
            tx.send(head.target.clone()).unwrap();
            peer.json(
                r#"[{"library":"shared","path":"dasd/a.cckd","kind":"dasd","size":4096,"etag":"\"e1\"","locked":false}]"#,
            );
        }
    });
    let c = client(&fake);
    let query = ListMediaQuery {
        library: Some(MediaLibrary::Shared),
    };
    let files = c.list_media("MVSCE", &query).unwrap();
    assert_eq!(next(&rx), "/api/v1/cpcs/MVSCE/media?library=shared");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "dasd/a.cckd");
    assert_eq!(files[0].size, 4096);
    assert_eq!(files[0].etag, "\"e1\"");
    c.list_media("MVSCE", &ListMediaQuery::default()).unwrap();
    assert_eq!(next(&rx), "/api/v1/cpcs/MVSCE/media");
}

#[test]
fn a_download_streams_past_the_body_limit_and_keeps_its_connection() {
    // Three times what a JSON body may have (Limits::body).
    let file = pattern(3 << 20);
    let served = file.clone();
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while let Some((head, _)) = peer.request() {
            if head.target == "/api/version" {
                peer.json(VERSION);
                continue;
            }
            tx.send((head.method.clone(), head.target.clone())).unwrap();
            peer.answer(
                200,
                &[("ETag", "\"e1\"")],
                "application/octet-stream",
                &served,
            );
        }
    });
    let c = client(&fake);
    let mut d = c.download_medium("MVSCE", &shared("dasd/a.cckd")).unwrap();
    assert_eq!(
        next(&rx),
        (
            "GET".to_owned(),
            "/api/v1/cpcs/MVSCE/media/files?library=shared&path=dasd%2Fa.cckd".to_owned()
        )
    );
    assert_eq!(d.status, 200);
    assert_eq!(d.etag(), Some("\"e1\""));
    assert_eq!(d.length(), Some(3 << 20));
    assert_eq!(d.request_id, None);
    let mut got = Vec::new();
    io::copy(&mut d, &mut got).unwrap();
    assert!(got == file, "the bytes differ");
    drop(d);
    // Read to its end, the download gave its connection back.
    assert_eq!(c.version().unwrap().instance, "a1");
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_download_refused_is_the_ses_problem() {
    let fake = Fake::new(|mut peer: Peer| {
        while peer.request().is_some() {
            peer.answer(
                409,
                &[],
                PROBLEM,
                br#"{"type":"urn:ferrite:problem:object-busy","status":409}"#,
            );
        }
    });
    let c = client(&fake);
    for _ in 0..2 {
        let e = c
            .download_medium("MVSCE", &shared("dasd/a.cckd"))
            .unwrap_err();
        assert!(matches!(e, Error::Status { status: 409, .. }), "{e}");
        assert_eq!(e.problem_type(), Some(ProblemType::ObjectBusy));
    }
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_download_cut_off_or_left_early_ends_its_connection() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while peer.request().is_some() {
            match peer.number {
                1 => {
                    peer.raw(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
                    peer.raw(&[7; 40]);
                    return;
                }
                2 => {
                    // The rest of the body never comes: what the client
                    // reads leaves its buffer empty, as if at the end.
                    peer.raw(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
                    peer.raw(&[8; 10]);
                    tx.send(peer.closed()).unwrap();
                    return;
                }
                _ => peer.answer(200, &[], "application/octet-stream", b"whole"),
            }
        }
    });
    let c = client(&fake);
    let mut d = c.download_medium("MVSCE", &shared("a")).unwrap();
    let mut got = Vec::new();
    let e = d.read_to_end(&mut got).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof, "{e}");
    assert_eq!(got.len(), 40);
    drop(d);
    let mut d = c.download_medium("MVSCE", &shared("a")).unwrap();
    d.read_exact(&mut [0; 10]).unwrap();
    drop(d);
    // Left early, the download ended its connection.
    assert!(next(&rx));
    let mut d = c.download_medium("MVSCE", &shared("a")).unwrap();
    let mut text = String::new();
    d.read_to_string(&mut text).unwrap();
    assert_eq!(text, "whole");
    assert_eq!(fake.connects(), 3);
}

#[test]
fn an_upload_waits_for_100_continue_then_streams_its_body() {
    // Past the limits, and more than the duplex holds.
    let file = pattern(2 << 20);
    let expected = file.clone();
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.head().unwrap();
        // Nothing of the body comes before the SE's 100 Continue.
        let quiet = peer.quiet_for(200 * MS);
        peer.raw(CONTINUE);
        let (body, whole) = peer.body(&head);
        peer.raw(b"HTTP/1.1 201 Created\r\nETag: \"e2\"\r\nContent-Length: 0\r\n\r\n");
        tx.send((head, quiet, whole && body == expected)).unwrap();
    });
    let c = client(&fake);
    let mut source = Source::new(file);
    let length = source.bytes.len() as u64;
    let r = c
        .upload_medium(
            "MVSCE",
            &shared("dasd/b.cckd"),
            &Precondition::Absent,
            &mut source,
            length,
        )
        .unwrap();
    assert_eq!(r.status, 201);
    assert_eq!(r.etag(), Some("\"e2\""));
    let (head, quiet, same) = next(&rx);
    assert!(quiet, "the body came before 100 Continue");
    assert!(same, "the body differs");
    assert_eq!(head.method, "PUT");
    assert_eq!(
        head.target,
        "/api/v1/cpcs/MVSCE/media/files?library=shared&path=dasd%2Fb.cckd"
    );
    let field = |name| head.headers.get(name);
    assert_eq!(field("expect"), Some("100-continue"));
    assert_eq!(field("if-none-match"), Some("*"));
    assert_eq!(field("if-match"), None);
    assert_eq!(field("content-type"), Some("application/octet-stream"));
    assert_eq!(field("content-length"), Some("2097152"));
    assert_eq!(field("ferrite-acting-user"), Some("oper"));
    assert!(field("ferrite-request-id").is_some());
    assert_eq!(field("ferrite-request-id"), r.request_id.as_deref());
}

#[test]
fn a_refusal_before_the_body_is_the_answer_and_the_body_stays_unread() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.head().unwrap();
        peer.answer(
            412,
            &[("Connection", "close")],
            PROBLEM,
            br#"{"type":"urn:ferrite:problem:changed","status":412}"#,
        );
        let if_match = head.headers.get("if-match").map(str::to_owned);
        // The client closes without a byte of the body.
        tx.send((if_match, peer.closed())).unwrap();
    });
    let c = client(&fake);
    let mut source = Source::new(pattern(1 << 20));
    let e = c
        .upload_medium(
            "MVSCE",
            &shared("dasd/b.cckd"),
            &Precondition::Matches("\"old\"".into()),
            &mut source,
            1 << 20,
        )
        .unwrap_err();
    assert!(matches!(e, Error::Status { status: 412, .. }), "{e}");
    assert_eq!(e.problem_type(), Some(ProblemType::Changed));
    assert!(!e.outcome_unknown());
    assert_eq!(next(&rx), (Some("\"old\"".to_owned()), true));
    assert_eq!(source.read, 0);
}

#[test]
fn without_100_continue_the_body_goes_after_the_wait() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.head().unwrap();
        let (body, whole) = peer.body(&head);
        tx.send((body.len(), whole)).unwrap();
        // A 100 Continue too late, then the answer after a silence
        // longer than the wait: the client skips the one and waits for
        // the other as long as its read time-out.
        peer.raw(CONTINUE);
        thread::sleep(300 * MS);
        peer.raw(b"HTTP/1.1 200 OK\r\nETag: \"e3\"\r\nContent-Length: 0\r\n\r\n");
    });
    let c = Client::new(
        fake.clone(),
        Options {
            read_timeout: Duration::from_secs(5),
            continue_wait: 100 * MS,
            ..Options::default()
        },
    );
    let file = pattern(300 << 10);
    let start = Instant::now();
    let r = c
        .upload_medium(
            "MVSCE",
            &shared("dasd/b.cckd"),
            &Precondition::Matches("\"e2\"".into()),
            &mut &file[..],
            file.len() as u64,
        )
        .unwrap();
    // The wait, the SE's 300 ms, and well short of the read time-out.
    let took = start.elapsed();
    assert!(
        took >= 400 * MS && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.etag(), Some("\"e3\""));
    assert_eq!(next(&rx), (300 << 10, true));
}

#[test]
fn a_slow_body_does_not_count_against_the_answers_wait() {
    let fake = Fake::new(|mut peer: Peer| {
        let head = peer.head().unwrap();
        assert_eq!(head.headers.get("content-length"), Some("1048576"));
        peer.raw(CONTINUE);
        // The body takes twice the read time-out to come, the answer
        // half of it after the body.
        let mut chunk = vec![0; 64 << 10];
        for _ in 0..16 {
            peer.reader.read_exact(&mut chunk).unwrap();
            thread::sleep(50 * MS);
        }
        thread::sleep(200 * MS);
        peer.raw(b"HTTP/1.1 200 OK\r\nETag: \"e4\"\r\nContent-Length: 0\r\n\r\n");
    });
    let c = Client::new(
        fake.clone(),
        Options {
            read_timeout: 400 * MS,
            continue_wait: 100 * MS,
            ..Options::default()
        },
    );
    let file = pattern(1 << 20);
    let r = c
        .upload_medium(
            "MVSCE",
            &shared("x"),
            &Precondition::Absent,
            &mut &file[..],
            file.len() as u64,
        )
        .unwrap();
    assert_eq!(r.etag(), Some("\"e4\""));
}

#[test]
fn a_refusal_partway_is_read_after_the_write_fails() {
    let fake = Fake::new(|mut peer: Peer| {
        let _ = peer.head().unwrap();
        peer.raw(CONTINUE);
        peer.reader.read_exact(&mut vec![0; 256 << 10]).unwrap();
        peer.answer(
            500,
            &[("Connection", "close")],
            PROBLEM,
            br#"{"type":"urn:ferrite:problem:full","status":500,"title":"the library is full"}"#,
        );
        // The connection ends with the body unread: the client's next
        // write fails.
    });
    let c = client(&fake);
    let mut source = Source::new(pattern(8 << 20));
    let e = c
        .upload_medium(
            "MVSCE",
            &shared("dasd/b.cckd"),
            &Precondition::Absent,
            &mut source,
            8 << 20,
        )
        .unwrap_err();
    assert!(matches!(e, Error::Status { status: 500, .. }), "{e}");
    assert_eq!(e.problem_type(), Some(ProblemType::Full));
    assert!(source.read < 8 << 20, "{}", source.read);
}

#[test]
fn a_body_that_fails_or_ends_short_is_not_sent() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.head().unwrap();
        peer.raw(CONTINUE);
        let (body, whole) = peer.body(&head);
        tx.send((body.len(), whole)).unwrap();
    });
    let c = client(&fake);
    let short = c
        .upload_medium(
            "MVSCE",
            &shared("x"),
            &Precondition::Absent,
            &mut &[1u8; 10][..],
            1000,
        )
        .unwrap_err();
    match &short {
        Error::NotSent(cause) => {
            assert_eq!(cause.kind(), io::ErrorKind::UnexpectedEof, "{cause}");
        }
        other => panic!("{other:?}"),
    }
    assert!(!short.outcome_unknown());
    assert_eq!(next(&rx), (10, false));
    let mut source = Source::new(pattern(1 << 20));
    source.fail_after = Some(100 << 10);
    let failed = c
        .upload_medium(
            "MVSCE",
            &shared("x"),
            &Precondition::Absent,
            &mut source,
            1 << 20,
        )
        .unwrap_err();
    assert!(
        matches!(&failed, Error::NotSent(cause) if cause.to_string() == "the disk went away"),
        "{failed:?}"
    );
    assert_eq!(next(&rx), (100 << 10, false));
}

#[test]
fn an_answer_lost_after_the_body_leaves_the_outcome_unknown() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.head().unwrap();
        peer.raw(CONTINUE);
        if peer.body(&head).1 {
            let id = head.headers.get("ferrite-request-id").unwrap().to_owned();
            tx.send(id).unwrap();
        }
    });
    let c = client(&fake);
    let e = c
        .upload_medium(
            "MVSCE",
            &shared("x"),
            &Precondition::Absent,
            &mut &[1u8; 1000][..],
            1000,
        )
        .unwrap_err();
    let id = next(&rx);
    assert!(
        matches!(&e, Error::NoAnswer { request_id: Some(r), .. } if *r == id),
        "{e:?}"
    );
    assert!(e.outcome_unknown());
}

#[test]
fn an_empty_upload_does_not_wait() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let (head, body) = peer.request().unwrap();
        tx.send((head.headers.get("expect").map(str::to_owned), body.len()))
            .unwrap();
        peer.raw(b"HTTP/1.1 201 Created\r\nETag: \"e0\"\r\nContent-Length: 0\r\n\r\n");
    });
    let c = client(&fake);
    let r = c
        .upload_medium(
            "MVSCE",
            &shared("x"),
            &Precondition::Absent,
            &mut io::empty(),
            0,
        )
        .unwrap();
    assert_eq!(r.status, 201);
    assert_eq!(next(&rx), (None, 0));
}

#[test]
fn a_delete_names_the_version_it_deletes() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while let Some((head, body)) = peer.request() {
            let if_match = head.headers.get("if-match").map(str::to_owned);
            tx.send((
                head.method.clone(),
                head.target.clone(),
                if_match,
                body.len(),
            ))
            .unwrap();
            peer.raw(b"HTTP/1.1 204 No Content\r\n\r\n");
        }
    });
    let c = client(&fake);
    let r = c
        .delete_medium("MVSCE", &shared("dasd/b.cckd"), "\"e3\"")
        .unwrap();
    assert_eq!(r.status, 204);
    assert_eq!(
        next(&rx),
        (
            "DELETE".to_owned(),
            "/api/v1/cpcs/MVSCE/media/files?library=shared&path=dasd%2Fb.cckd".to_owned(),
            Some("\"e3\"".to_owned()),
            0
        )
    );
}

#[test]
fn the_dasd_operations_are_answered_with_their_jobs() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while let Some((head, body)) = peer.request() {
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            tx.send((head.target.clone(), body)).unwrap();
            peer.answer(
                202,
                &[("Location", "/api/v1/jobs/42")],
                "application/json",
                br#"{"id":"42","operation":"newDasd","state":"running"}"#,
            );
        }
    });
    let c = client(&fake);
    let init: DasdInit =
        serde_json::from_str(r#"{"file":{"path":"dasd/new.cckd"},"type":"3390-3"}"#).unwrap();
    let job = c.new_dasd("MVSCE", &init).unwrap();
    assert_eq!(job.id, "42");
    assert_eq!(job.state, JobState::Running);
    let (target, body) = next(&rx);
    assert_eq!(target, "/api/v1/cpcs/MVSCE/dasd/init");
    assert_eq!(body["file"]["path"], "dasd/new.cckd");
    assert_eq!(body["type"], "3390-3");
    let check: DasdCheck =
        serde_json::from_str(r#"{"file":{"path":"dasd/new.cckd"},"repair":true}"#).unwrap();
    c.check_dasd("MVSCE", &check).unwrap();
    let (target, body) = next(&rx);
    assert_eq!(target, "/api/v1/cpcs/MVSCE/dasd/check");
    assert_eq!(body["repair"], true);
    let copy: DasdCopy = serde_json::from_str(
        r#"{"from":{"path":"dasd/new.cckd"},"to":{"library":"shared","path":"dasd/copy.cckd"}}"#,
    )
    .unwrap();
    c.copy_dasd("MVSCE", &copy).unwrap();
    let (target, body) = next(&rx);
    assert_eq!(target, "/api/v1/cpcs/MVSCE/dasd/copy");
    assert_eq!(body["to"]["library"], "shared");
}
