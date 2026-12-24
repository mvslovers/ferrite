//! The media libraries over a real socket (D231 step 2): `listMedia` of
//! the CPC's library, the CPC directory without its control entries and
//! dot-files, and of the shared one beside `cpcs/`, with the devices of
//! the CPC's `emio.toml` that hold their files once the CPC runs; a
//! file's download, its upload streamed by its length or in chunks, with
//! `100 Continue` only after the checks, and its delete; files in use.

// The clones are the clients', whose processes start none.
#![allow(clippy::disallowed_methods)]

mod common;

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use common::*;
use ferrite_http::body::{BodyReader, ChunkedWriter};
use ferrite_http::head::{
    Limits, RequestHead, ResponseHead, read_response_head, write_request_head,
};
use ferrite_se_server::{Config, Server};
use serde_json::{Value, json};

/// An SE whose CPC directory is `<home>/cpcs/TEST`, its shared library
/// `<home>/media`; a CPC process is running if `running`. Each `home` is
/// the test's own, its number counted, as the tests run side by side in
/// one process: two of the same `name` would remove each other's files.
fn se_at_home(name: &str, emio: &str, running: Option<Arc<Fake>>) -> (Se, PathBuf) {
    static HOMES: AtomicUsize = AtomicUsize::new(0);
    let n = HOMES.fetch_add(1, Ordering::Relaxed);
    let home =
        std::env::temp_dir().join(format!("ferrite-library-{}-{n}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let dir = home.join("cpcs/TEST");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cpc.toml"),
        "name = \"TEST\"\nmodel = \"3033\"\nstorage = 1\n",
    )
    .unwrap();
    std::fs::write(dir.join("emio.toml"), emio).unwrap();
    let fakes = Arc::new(Fakes::default());
    *fakes.running.lock().unwrap() = running;
    *fakes.dir.lock().unwrap() = Some(dir.clone());
    let config = Config {
        name: "TEST".into(),
        model: "3033".into(),
        dir: dir.clone(),
        settings: None,
        listen: "127.0.0.1:0".into(),
        host_names: Vec::new(),
        allow_origins: Vec::new(),
        serial: Some("000001".into()),
        power_off_limit: Some(Duration::from_secs(600)),
        version: "0.0.0-test".into(),
        commit: None,
        new_token: false,
        show_token: false,
        records: None,
    };
    let (server, said) = Server::bind(&config, Box::new(Shared(Arc::clone(&fakes)))).unwrap();
    let address = server.address().unwrap();
    let token = server.token().as_str().to_string();
    let running = Arc::clone(server.running());
    thread::spawn(move || server.serve());
    let se = Se {
        address,
        fakes,
        said: said.iter().map(ToString::to_string).collect(),
        token,
        running,
        _dir: Scratch(home),
    };
    (se, dir)
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The listing's libraries, paths and kinds.
fn shown(list: &Value) -> Vec<(String, String, String)> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["library"].as_str().unwrap().to_string(),
                f["path"].as_str().unwrap().to_string(),
                f["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn row(library: &str, path: &str, kind: &str) -> (String, String, String) {
    (library.into(), path.into(), kind.into())
}

const EMIO: &str = r#"
[device.150]
backend = "ckd"
path = "mvs/MVSRES.cckd"
shadow = "mvs/MVSRES_1.cckd"

[device.00E]
backend = "print-file"
path = "printers/prt00e.txt"
"#;

#[test]
fn the_files_of_the_libraries() {
    let (se, dir) = se_at_home("list", EMIO, None);
    write(&dir, "mvs/MVSRES.cckd", b"CKD_C370");
    write(&dir, "mvs/MVSRES_1.cckd", b"CKD_S370");
    write(&dir, "printers/prt00e.txt", b"");
    write(&dir, ".ferrite-bed", b"");
    write(&dir, "logs/se.log", b"");
    // The SE's token is no medium, nor what keeps it out of a repository
    // (D248 Q2).
    // On Windows it is not in the CPC directory.
    assert_ne!(dir.join("se.token").exists(), cfg!(windows));
    write(&dir, ".gitignore", b"se.token\n");
    let shared = dir.parent().unwrap().parent().unwrap().join("media");
    write(&shared, "tapes/SYSGEN.het", b"");
    write(&shared, "jobs/IEFBR14.jcl", b"");
    let both = se.get("/api/v1/cpcs/TEST/media");
    assert_eq!(both.status(), 200, "{}", both.body);
    assert_eq!(
        shown(&both.body),
        [
            row("cpc", "mvs/MVSRES.cckd", "dasd"),
            row("cpc", "mvs/MVSRES_1.cckd", "shadow"),
            row("cpc", "printers/prt00e.txt", "print"),
            row("shared", "jobs/IEFBR14.jcl", "cards"),
            row("shared", "tapes/SYSGEN.het", "tape"),
        ]
    );
    let shadow = &both.body[1];
    assert_eq!(shadow["base"], "mvs/MVSRES.cckd");
    assert_eq!(shadow["size"], 8);
    assert!(shadow["etag"].as_str().is_some_and(|t| t.starts_with('"')));
    assert!(
        shadow["modified"]
            .as_str()
            .is_some_and(|t| t.ends_with('Z'))
    );
    // No CPC process: no device holds a file.
    assert!(shadow.get("in_use_by").is_none(), "{shadow}");
    for path in ["se.token", "SE.TOKEN", ".gitignore"] {
        let g = se.get(&format!("{FILES}?path={path}"));
        assert_eq!(
            (g.status(), g.problem()),
            (403, Some("outside-media-library")),
            "{path}"
        );
        assert!(!String::from_utf8_lossy(&g.raw).contains(&se.token));
    }
    let one = se.get("/api/v1/cpcs/TEST/media?library=shared");
    assert_eq!(
        shown(&one.body),
        [
            row("shared", "jobs/IEFBR14.jcl", "cards"),
            row("shared", "tapes/SYSGEN.het", "tape"),
        ]
    );
    let host = se.get("/api/v1/cpcs/TEST/media?library=host");
    assert_eq!(host.status(), 422, "{}", host.body);
    assert_eq!(host.problem(), Some("invalid"));
    assert_eq!(host.body["errors"][0]["parameter"], "library");
    // An empty shared library is no error.
    std::fs::remove_dir_all(&shared).unwrap();
    let cpc = se.get("/api/v1/cpcs/TEST/media?library=shared");
    assert_eq!((cpc.status(), cpc.body.clone()), (200, json!([])));
}

#[test]
fn the_devices_that_hold_a_file() {
    let (fake, _events) = Fake::new();
    *fake.devices.lock().unwrap() = emio_devices();
    let (se, dir) = se_at_home("held", EMIO, Some(Arc::clone(&fake)));
    assert_eq!(se.cpc()["state"], "not-operating");
    write(&dir, "mvs/MVSRES.cckd", b"CKD_C370");
    write(&dir, "printers/prt00e.txt", b"");
    write(&dir, "printers/old.txt", b"");
    let list = se.get("/api/v1/cpcs/TEST/media?library=cpc");
    assert_eq!(list.status(), 200, "{}", list.body);
    let held: Vec<_> = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f.get("in_use_by").cloned()))
        .collect();
    let by = |n: &str| Some(json!([{ "cpc": "TEST", "device": n }]));
    assert_eq!(
        held,
        [
            ("mvs/MVSRES.cckd", by("150")),
            ("printers/old.txt", None),
            ("printers/prt00e.txt", by("00E")),
        ]
    );
    // A device the CPC process says is detached holds no file, whatever
    // the configuration names (D242).
    fake.devices.lock().unwrap()[1].attached = false;
    let list = se.get("/api/v1/cpcs/TEST/media?library=cpc");
    let printer = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "printers/prt00e.txt")
        .cloned()
        .unwrap();
    assert_eq!(printer.get("in_use_by"), None, "{printer}");
}

/// The devices of [`EMIO`] as its running CPC process says them.
fn emio_devices() -> Vec<ferrite_control::DeviceState> {
    vec![
        device(0x150, "3350", "ckd", true),
        device(0x00E, "1403", "print-file", true),
    ]
}

const FILES: &str = "/api/v1/cpcs/TEST/media/files";

/// Bytes of a pattern, `n` of them.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// A connection of its own, the head of a request sent and no body yet.
fn send_head(se: &Se, method: &str, target: &str, headers: &[(&str, &str)]) -> TcpStream {
    let mut s = TcpStream::connect(se.address).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut head = RequestHead::new(method, target);
    head.headers.add("Host", se.host());
    head.headers
        .add("Authorization", format!("Bearer {}", se.token));
    for (n, v) in headers {
        head.headers.add(*n, *v);
    }
    write_request_head(&mut s, &head).unwrap();
    s
}

/// The reply's head and body, of 64 MiB at most: a download's.
fn reply(r: &mut BufReader<TcpStream>, method: &str) -> (ResponseHead, Vec<u8>) {
    let limits = Limits {
        body: 64 << 20,
        ..Limits::DEFAULT
    };
    let head = read_response_head(r, &limits).unwrap();
    let framing = head.framing(method).unwrap();
    let body = BodyReader::new(&mut *r, framing, &limits)
        .read_whole()
        .unwrap();
    (head, body)
}

/// Whether the SE closed the connection: nothing more to read.
fn closed(r: &mut BufReader<TcpStream>) -> bool {
    let mut rest = Vec::new();
    r.read_to_end(&mut rest).is_ok_and(|_| rest.is_empty())
}

fn put(se: &Se, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Got {
    let mut all = vec![("Content-Type", "application/octet-stream")];
    all.extend_from_slice(headers);
    se.request("PUT", &format!("{FILES}?path={path}"), &all, body)
}

fn etag_of(got: &Got) -> String {
    got.header("etag").unwrap().to_string()
}

#[test]
fn a_file_up_and_down() {
    let (se, dir) = se_at_home("updown", EMIO, None);
    // Over the 1 MiB that a JSON body may have: by its length.
    let big = pattern(3 << 20);
    let up = put(&se, "mvs/sub/BIG.bin", &[("If-None-Match", "*")], &big);
    assert_eq!(up.status(), 201, "{}", up.body);
    let tag = etag_of(&up);
    assert_eq!(std::fs::read(dir.join("mvs/sub/BIG.bin")).unwrap(), big);
    // Its download: the bytes, its length and its ETag, as the listing.
    let s = send_head(&se, "GET", &format!("{FILES}?path=mvs/sub/BIG.bin"), &[]);
    let (head, bytes) = reply(&mut BufReader::new(s), "GET");
    assert_eq!(head.status, 200);
    assert_eq!(
        head.headers.get("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(head.headers.get("etag"), Some(tag.as_str()));
    assert_eq!(bytes.len(), big.len());
    assert!(bytes == big);
    let list = se.get("/api/v1/cpcs/TEST/media?library=cpc");
    let shown = list.body.as_array().unwrap();
    assert_eq!(shown.len(), 1, "no temporary file is left: {}", list.body);
    assert_eq!(shown[0]["etag"], tag.as_str());
    // A file there is not made again, and is replaced only with the ETag
    // read; a write without either precondition is refused.
    let again = put(&se, "mvs/sub/BIG.bin", &[("If-None-Match", "*")], b"x");
    assert_eq!((again.status(), again.problem()), (412, Some("changed")));
    let blind = put(&se, "mvs/sub/BIG.bin", &[], b"x");
    assert_eq!(
        (blind.status(), blind.problem()),
        (428, Some("precondition-required"))
    );
    let stale = put(&se, "mvs/sub/BIG.bin", &[("If-Match", "\"0-0-0-0\"")], b"x");
    assert_eq!((stale.status(), stale.problem()), (412, Some("changed")));
    let small = pattern(1000);
    let over = put(&se, "mvs/sub/BIG.bin", &[("If-Match", &tag)], &small);
    assert_eq!(over.status(), 200, "{}", over.body);
    assert_ne!(etag_of(&over), tag);
    assert_eq!(std::fs::read(dir.join("mvs/sub/BIG.bin")).unwrap(), small);
    // A new name that differs from one there only in case.
    let twin = put(&se, "mvs/sub/big.BIN", &[("If-None-Match", "*")], b"x");
    assert_eq!((twin.status(), twin.problem()), (409, Some("exists")));
    assert!(
        twin.body["detail"]
            .as_str()
            .unwrap()
            .contains("mvs/sub/BIG.bin")
    );
    // Names the library refuses.
    let hidden = put(&se, "mvs/.x", &[("If-None-Match", "*")], b"x");
    assert_eq!(
        (hidden.status(), hidden.problem()),
        (403, Some("outside-media-library"))
    );
    let windows = put(&se, "mvs/CON.txt", &[("If-None-Match", "*")], b"x");
    assert_eq!(
        (windows.status(), windows.problem()),
        (422, Some("invalid"))
    );
    let missing = se.get(&format!("{FILES}?path=mvs/NONE"));
    assert_eq!(
        (missing.status(), missing.problem()),
        (404, Some("not-found"))
    );
    let directory = se.get(&format!("{FILES}?path=mvs"));
    assert_eq!(directory.status(), 404);
}

#[test]
fn an_upload_in_chunks() {
    let (se, dir) = se_at_home("chunks", "", None);
    let mut s = send_head(
        &se,
        "PUT",
        &format!("{FILES}?library=shared&path=tapes/T1.het"),
        &[
            ("Content-Type", "application/octet-stream"),
            ("Transfer-Encoding", "chunked"),
            ("If-None-Match", "*"),
        ],
    );
    let data = pattern((2 << 20) + 12345);
    let mut chunks = ChunkedWriter::new(&mut s);
    for part in data.chunks(100_000) {
        chunks.write_all(part).unwrap();
    }
    chunks.finish().unwrap();
    let mut r = BufReader::new(s);
    let (head, _) = reply(&mut r, "PUT");
    assert_eq!(head.status, 201);
    let shared = dir.parent().unwrap().parent().unwrap().join("media");
    assert!(std::fs::read(shared.join("tapes/T1.het")).unwrap() == data);
}

#[test]
fn no_continue_before_the_checks() {
    let (se, dir) = se_at_home("continue", "", None);
    write(&dir, "mvs/OLD.bin", b"old");
    // Beyond the bound by its length: 413, without 100 and without
    // reading the body, and the connection closed.
    let too_large = (64u64 << 30) + 1;
    let s = send_head(
        &se,
        "PUT",
        &format!("{FILES}?path=mvs/HUGE.bin"),
        &[
            ("Content-Length", &too_large.to_string()),
            ("Expect", "100-continue"),
            ("If-None-Match", "*"),
        ],
    );
    let mut r = BufReader::new(s);
    let (head, _) = reply(&mut r, "PUT");
    assert_eq!(head.status, 413);
    assert_eq!(head.headers.get("connection"), Some("close"));
    assert!(closed(&mut r));
    // A precondition that fails: 412, without 100, closed.
    for (headers, status) in [
        (vec![("If-Match", "\"0-0-0-0\"")], 412),
        (vec![("If-None-Match", "*")], 412),
        (vec![], 428),
    ] {
        let mut all = vec![("Content-Length", "3"), ("Expect", "100-continue")];
        all.extend(headers);
        let s = send_head(&se, "PUT", &format!("{FILES}?path=mvs/OLD.bin"), &all);
        let mut r = BufReader::new(s);
        let (head, _) = reply(&mut r, "PUT");
        assert_eq!(head.status, status);
        assert_eq!(head.headers.get("connection"), Some("close"));
        assert!(closed(&mut r));
    }
    // A write that passes them: 100, then the body, then 201, and the
    // connection goes on.
    let mut s = send_head(
        &se,
        "PUT",
        &format!("{FILES}?path=mvs/NEW.bin"),
        &[
            ("Content-Length", "5"),
            ("Expect", "100-continue"),
            ("If-None-Match", "*"),
        ],
    );
    let mut r = BufReader::new(s.try_clone().unwrap());
    let (head, _) = reply(&mut r, "PUT");
    assert_eq!(head.status, 100);
    s.write_all(b"hello").unwrap();
    let (head, _) = reply(&mut r, "PUT");
    assert_eq!(head.status, 201);
    assert_eq!(head.headers.get("connection"), None);
    assert_eq!(std::fs::read(dir.join("mvs/NEW.bin")).unwrap(), b"hello");
    assert!(
        !std::fs::read_dir(dir.join("mvs"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with('.')),
        "no temporary file is left"
    );
}

#[test]
fn a_body_cut_short_leaves_no_file() {
    let (se, dir) = se_at_home("cut", "", None);
    // Nor the directories made for it.
    let mut s = send_head(
        &se,
        "PUT",
        &format!("{FILES}?path=cut/deep/CUT.bin"),
        &[("Content-Length", "100000"), ("If-None-Match", "*")],
    );
    s.write_all(&pattern(5000)).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut r = BufReader::new(s);
    // The SE answers 400 for a body cut short, or nothing, and closes.
    let mut rest = Vec::new();
    let _ = r.read_to_end(&mut rest);
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".toml") && !["run", "logs", "se.token"].contains(&n.as_str()))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

#[test]
fn a_refused_body_is_read_on() {
    let (se, dir) = se_at_home("linger", "", None);
    // A body streamed without `Expect: 100-continue`, refused at its head
    // (428): the SE ends its side after the reply and reads what comes on,
    // so that the client's writes go on and it reads the reply, rather
    // than a reset (RFC 9112 9.6).
    let body = pattern(1 << 20);
    let mut s = send_head(
        &se,
        "PUT",
        &format!("{FILES}?path=LINGER.bin"),
        &[("Content-Length", &body.len().to_string())],
    );
    let first = 64 << 10;
    s.write_all(&body[..first]).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let (head, _) = reply(&mut r, "PUT");
    assert_eq!(head.status, 428);
    assert_eq!(head.headers.get("connection"), Some("close"));
    for chunk in body[first..].chunks(64 << 10) {
        s.write_all(chunk).unwrap();
    }
    s.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(closed(&mut r));
    assert!(!dir.join("LINGER.bin").exists());
}

/// An upload longer than what is free is refused before its body, 507
/// `no-space`, with what it needs and what is free; one that fits is
/// taken.
#[test]
fn an_upload_without_room() {
    let (se, dir) = se_at_home("no-room", "", None);
    *se.fakes.free.lock().unwrap() = Some(4);
    let new = [("If-None-Match", "*")];
    let g = put(&se, "new/BIG.bin", &new, b"12345");
    assert_eq!((g.status(), g.problem()), (507, Some("no-space")));
    assert_eq!(
        g.body["detail"],
        "new/BIG.bin: the upload needs 1 MiB, and 0 MiB are free there"
    );
    assert!(!dir.join("new").exists());
    assert_eq!(put(&se, "new/SMALL.bin", &new, b"1234").status(), 201);
    // One of more than 64 MiB keeps 1 GiB free, one of 64 MiB does not:
    // the first is refused by its length, no byte of its body sent.
    let head = |path: &str, length: u64| {
        let mut s = TcpStream::connect(se.address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            s,
            "PUT {FILES}?path={path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\
             If-None-Match: *\r\nExpect: 100-continue\r\nContent-Length: {length}\r\n\r\n",
            se.token
        )
        .unwrap();
        let mut said = String::new();
        let mut r = BufReader::new(s);
        while !said.contains("free there") && r.read_line(&mut said).unwrap() > 0 {
            if said == "HTTP/1.1 100 Continue\r\n" {
                break;
            }
        }
        said
    };
    let mib = 1 << 20;
    *se.fakes.free.lock().unwrap() = Some((1024 + 64) * mib);
    let said = head("new/V.cckd", 64 * mib + 1);
    assert!(said.starts_with("HTTP/1.1 507 "), "{said}");
    let why = "the upload needs 65 MiB, and 1024 MiB more stay free for the CPCs' shadow files, \
               but 1088 MiB are free there";
    assert!(said.contains(why), "{said}");
    *se.fakes.free.lock().unwrap() = Some(64 * mib);
    assert_eq!(head("new/V.cckd", 64 * mib), "HTTP/1.1 100 Continue\r\n");
}

#[test]
fn files_in_use_and_deleted() {
    let (se, dir) = se_at_home("delete", EMIO, None);
    write(&dir, "mvs/MVSRES.cckd", b"CKD_C370");
    write(&dir, "mvs/MVSRES_1.cckd", b"CKD_S370");
    write(&dir, "tapes/T1.aws", b"tape");
    let tag = |path: &str| {
        let list = se.get("/api/v1/cpcs/TEST/media?library=cpc");
        list.body
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap()["etag"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let delete = |path: &str, headers: &[(&str, &str)]| {
        se.request("DELETE", &format!("{FILES}?path={path}"), headers, b"")
    };
    let t1 = tag("tapes/T1.aws");
    let blind = delete("tapes/T1.aws", &[]);
    assert_eq!(
        (blind.status(), blind.problem()),
        (428, Some("precondition-required"))
    );
    let stale = delete("tapes/T1.aws", &[("If-Match", "\"0-0-0-0\"")]);
    assert_eq!((stale.status(), stale.problem()), (412, Some("changed")));
    // A file another holds: exclusively, it is neither read nor deleted;
    // shared, as a base image under shadow files, it is read.
    let held = File::open(dir.join("tapes/T1.aws")).unwrap();
    held.try_lock().unwrap();
    let listed = se.get("/api/v1/cpcs/TEST/media?library=cpc");
    let t1_row = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "tapes/T1.aws")
            .unwrap()
            .clone()
    };
    assert_eq!(t1_row(&listed.body)["locked"], true, "{}", listed.body);
    assert!(t1_row(&listed.body).get("in_use_by").is_none());
    let down = se.get(&format!("{FILES}?path=tapes/T1.aws"));
    assert_eq!((down.status(), down.problem()), (409, Some("in-use")));
    let gone = delete("tapes/T1.aws", &[("If-Match", &t1)]);
    assert_eq!((gone.status(), gone.problem()), (409, Some("in-use")));
    let over = put(&se, "tapes/T1.aws", &[("If-Match", &t1)], b"new");
    assert_eq!((over.status(), over.problem()), (409, Some("in-use")));
    held.unlock().unwrap();
    let listed = se.get("/api/v1/cpcs/TEST/media?library=cpc");
    assert!(t1_row(&listed.body).get("locked").is_none());
    held.try_lock_shared().unwrap();
    let down = se.get(&format!("{FILES}?path=tapes/T1.aws"));
    assert_eq!((down.status(), down.raw.as_slice()), (200, &b"tape"[..]));
    drop(held);
    let gone = delete("tapes/T1.aws", &[("If-Match", &t1)]);
    assert_eq!(gone.status(), 204, "{}", gone.body);
    assert!(!dir.join("tapes/T1.aws").exists());
    // A base image whose shadow files the devices name.
    let res = tag("mvs/MVSRES.cckd");
    let over = put(&se, "mvs/MVSRES.cckd", &[("If-Match", &res)], b"new");
    assert_eq!((over.status(), over.problem()), (409, Some("has-shadows")));
    let based = delete("mvs/MVSRES.cckd", &[("If-Match", &res)]);
    assert_eq!(
        (based.status(), based.problem()),
        (409, Some("has-shadows"))
    );
    assert!(
        based.body["detail"]
            .as_str()
            .unwrap()
            .contains("MVSRES_1.cckd")
    );
    let shadow = tag("mvs/MVSRES_1.cckd");
    assert_eq!(
        delete("mvs/MVSRES_1.cckd", &[("If-Match", &shadow)]).status(),
        204
    );
    assert_eq!(
        delete("mvs/MVSRES.cckd", &[("If-Match", &res)]).status(),
        204
    );
}

/// The print file of another CPC in the shared library, which has no lock
/// on Windows: in use all the same, and what the SE does about it keeps
/// that CPC from none of its lines.
#[test]
fn a_print_file_another_cpc_writes() {
    let (se, dir) = se_at_home("print", "", None);
    let shared = dir.join("../../media");
    std::fs::create_dir_all(&shared).unwrap();
    let mut printer = ferrite_media::lock::append(&shared.join("prt.txt")).unwrap();
    printer.write_all(b"line 1\n").unwrap();
    let row = || {
        let list = se.get("/api/v1/cpcs/TEST/media?library=shared");
        let rows = list.body.as_array().unwrap();
        rows.iter()
            .find(|f| f["path"] == "prt.txt")
            .unwrap()
            .clone()
    };
    let listed = row();
    assert_eq!(listed["locked"], true, "{listed}");
    let tag = [("If-Match", listed["etag"].as_str().unwrap())];
    let target = format!("{FILES}?library=shared&path=prt.txt");
    let refused = [
        se.get(&target),
        se.request("DELETE", &target, &tag, b""),
        se.request(
            "PUT",
            &target,
            &[tag[0], ("Content-Type", "application/octet-stream")],
            b"new",
        ),
    ];
    for got in refused {
        assert_eq!((got.status(), got.problem()), (409, Some("in-use")));
    }
    printer.write_all(b"line 2\n").unwrap();
    drop(printer);
    let listed = row();
    assert!(listed.get("locked").is_none(), "{listed}");
    let down = se.get(&target);
    assert_eq!(
        (down.status(), down.raw.as_slice()),
        (200, &b"line 1\nline 2\n"[..])
    );
    let tag = [("If-Match", listed["etag"].as_str().unwrap())];
    assert_eq!(se.request("DELETE", &target, &tag, b"").status(), 204);
}

/// A volume's sidecar and tracks file (D199 Q1, D219) go with it: a delete
/// removes them, and so does an upload once its file is in place, while
/// a sidecar uploaded after its image stays; a DASD job refuses a new
/// volume where one of them is left.
#[test]
fn a_volume_s_companions_go_with_it() {
    let (se, dir) = se_at_home("companions", "", None);
    write(&dir, "v/A.cckd", b"CKD_C370");
    write(&dir, "v/A.cckd.ferrite.toml", b"flags");
    write(&dir, "v/A.cckd.ferrite.tracks", b"tracks");
    let tag = |path: &str| {
        let list = se.get("/api/v1/cpcs/TEST/media?library=cpc");
        list.body
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("{path} is not listed: {}", list.body))["etag"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // Listed as files of their own, which a client can read and keep.
    for path in ["v/A.cckd.ferrite.toml", "v/A.cckd.ferrite.tracks"] {
        assert!(!tag(path).is_empty());
    }
    // An upload over the image: not the volume they belonged to.
    let over = put(
        &se,
        "v/A.cckd",
        &[("If-Match", &tag("v/A.cckd"))],
        b"CKD_C370+",
    );
    assert_eq!(over.status(), 200, "{}", over.body);
    assert!(!dir.join("v/A.cckd.ferrite.toml").exists());
    assert!(!dir.join("v/A.cckd.ferrite.tracks").exists());
    // Its sidecar uploaded after it stays with it.
    let side = put(
        &se,
        "v/A.cckd.ferrite.toml",
        &[("If-None-Match", "*")],
        b"flags",
    );
    assert_eq!(side.status(), 201, "{}", side.body);
    assert!(dir.join("v/A.cckd").is_file());
    assert!(dir.join("v/A.cckd.ferrite.toml").is_file());
    // A delete takes it along.
    let gone = se.request(
        "DELETE",
        &format!("{FILES}?path=v/A.cckd"),
        &[("If-Match", &tag("v/A.cckd"))],
        b"",
    );
    assert_eq!(gone.status(), 204, "{}", gone.body);
    assert!(!dir.join("v/A.cckd").exists());
    assert!(!dir.join("v/A.cckd.ferrite.toml").exists());
    // A new file where one is left: it goes.
    write(&dir, "v/B.cckd.ferrite.tracks", b"left");
    let new = put(&se, "v/B.cckd", &[("If-None-Match", "*")], b"CKD_C370");
    assert_eq!(new.status(), 201, "{}", new.body);
    assert!(!dir.join("v/B.cckd.ferrite.tracks").exists());
    // A new volume where one is left: refused before the job, as the tool
    // would refuse it, the file named.
    write(&dir, "v/C.cckd.ferrite.toml", b"left");
    write(&dir, "v/D.cckd.ferrite.tracks", b"left");
    let init = se.post(
        &format!("{DASD}/init"),
        &json!({ "file": { "path": "v/C.cckd" }, "type": "3350", "cylinders": 1 }),
    );
    let copy = se.post(
        &format!("{DASD}/copy"),
        &json!({ "from": { "path": "v/B.cckd" }, "to": { "path": "v/D.cckd" } }),
    );
    for (got, left) in [
        (&init, "v/C.cckd.ferrite.toml"),
        (&copy, "v/D.cckd.ferrite.tracks"),
    ] {
        assert_eq!(
            (got.status(), got.problem()),
            (409, Some("exists")),
            "{}",
            got.body
        );
        let detail = got.body["detail"].as_str().unwrap();
        assert!(detail.contains(left), "{detail}");
    }
    assert!(dir.join("v/C.cckd.ferrite.toml").is_file());
    assert!(!dir.join("v/C.cckd").exists());
}

#[test]
fn a_device_of_the_running_cpc_holds_its_file() {
    let (fake, _events) = Fake::new();
    *fake.devices.lock().unwrap() = emio_devices();
    let (se, dir) = se_at_home("running", EMIO, Some(fake));
    write(&dir, "printers/prt00e.txt", b"");
    let down = se.get(&format!("{FILES}?path=printers/prt00e.txt"));
    assert_eq!((down.status(), down.problem()), (409, Some("in-use")));
    assert_eq!(
        down.body["in_use_by"],
        json!([{ "cpc": "TEST", "device": "00E" }])
    );
}

const DASD: &str = "/api/v1/cpcs/TEST/dasd";

/// The job of an accepted request, once it has ended.
fn ended(se: &Se, got: &Got) -> Value {
    assert_eq!(got.status(), 202, "{}", got.body);
    se.ended(got.body["id"].as_str().unwrap())
}

/// The text of a job's first message.
fn first_said(job: &Value) -> &str {
    job["messages"][0]["text"].as_str().unwrap()
}

#[test]
fn volumes_made_checked_and_copied() {
    let (se, dir) = se_at_home("dasd", "", None);
    let home = dir.parent().unwrap().parent().unwrap().to_path_buf();
    let init = |body: Value| se.post(&format!("{DASD}/init"), &body);
    let check = |body: Value| se.post(&format!("{DASD}/check"), &body);
    let copy = |body: Value| se.post(&format!("{DASD}/copy"), &body);
    let made = ended(
        &se,
        &init(json!({
            "file": { "path": "vols/NEW.cckd" },
            "type": "3350",
            "cylinders": 10,
            "volser": "work01",
        })),
    );
    assert_eq!(made["state"], "succeeded", "{made}");
    assert_eq!(made["operation"], "newDasd");
    assert_eq!(
        made["target"],
        "/api/v1/cpcs/TEST/media/files?library=cpc&path=vols%2FNEW.cckd"
    );
    assert_eq!(made["messages"][0]["id"], "FE0821I");
    let text = first_said(&made);
    assert!(text.starts_with("vols/NEW.cckd: "), "{text}");
    assert!(text.contains("volume WORK01, 10 cylinders"), "{text}");
    assert!(dir.join("vols/NEW.cckd").is_file());
    // Never over a file, nor beside one whose name differs only in case.
    for path in ["vols/NEW.cckd", "vols/new.cckd"] {
        let again = init(json!({ "file": { "path": path }, "type": "3350" }));
        assert_eq!(
            (again.status(), again.problem()),
            (409, Some("exists")),
            "{path}"
        );
    }
    // An FBA volume in the shared library, in a directory it makes.
    let fba = ended(
        &se,
        &init(json!({
            "file": { "library": "shared", "path": "fba/F.cfba" },
            "type": "3370",
            "blocks": 1000,
        })),
    );
    assert_eq!(fba["state"], "succeeded", "{fba}");
    assert!(first_said(&fba).starts_with("shared:fba/F.cfba: "), "{fba}");
    assert!(home.join("media/fba/F.cfba").is_file());
    // A path too long for Windows' programs bound by MAX_PATH: made, with
    // the warning first.
    let long = format!("long/{}.ckd", "v".repeat(250));
    let far = ended(
        &se,
        &init(json!({ "file": { "path": long }, "type": "3350", "cylinders": 1 })),
    );
    assert_eq!(far["state"], "succeeded", "{far}");
    assert_eq!(far["messages"][0]["id"], "FE0820W", "{far}");
    assert!(dir.join(&long).is_file());
    // What is refused before a job starts.
    for (body, status, kind) in [
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "3370", "cylinders": 10 }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "3350", "blocks": 10 }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "3350", "format": "cfba" }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "3370", "vtoc": 2 }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "3350", "cylinders": 70000 }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/A.ckd" }, "type": "4711" }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "v/CON.ckd" }, "type": "3350" }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "library": "host", "path": "/tmp/A.ckd" }, "type": "3350" }),
            422,
            "invalid",
        ),
        (
            json!({ "file": { "path": "emio.toml" }, "type": "3350" }),
            403,
            "outside-media-library",
        ),
    ] {
        let g = init(body.clone());
        assert_eq!(
            (g.status(), g.problem()),
            (status, Some(kind)),
            "{body}: {}",
            g.body
        );
    }
    assert_eq!(init(Value::Null).status(), 422);
    assert!(!dir.join("v").exists());

    // A check, a repair with nothing to repair, a chain without shadow
    // files.
    let checked = ended(&se, &check(json!({ "file": { "path": "vols/NEW.cckd" } })));
    assert_eq!(
        checked["result"],
        json!({ "exit_code": 0, "meaning": "clean", "repaired": false }),
        "{checked}"
    );
    let repaired = ended(
        &se,
        &check(json!({ "file": { "path": "vols/NEW.cckd" }, "repair": true })),
    );
    assert_eq!(repaired["result"]["exit_code"], 0, "{repaired}");
    assert_eq!(repaired["result"]["repaired"], false, "{repaired}");
    let chain = ended(
        &se,
        &check(json!({
            "file": { "path": "vols/NEW.cckd" },
            "shadow": { "path": "vols/NEW_1.cckd" },
        })),
    );
    assert_eq!(chain["result"]["exit_code"], 0, "{chain}");
    assert!(first_said(&chain).contains("(vols/NEW_1.cckd)"), "{chain}");
    let missing = check(json!({ "file": { "path": "vols/NONE.cckd" } }));
    assert_eq!(
        (missing.status(), missing.problem()),
        (404, Some("not-found"))
    );
    let no_chain = check(json!({
        "file": { "path": "vols/NEW.cckd" },
        "shadow": { "path": "vols/NEW_1.cckd" },
        "repair": true,
    }));
    assert_eq!(no_chain.status(), 422, "{}", no_chain.body);

    // A copy into the shared library, plain; one into a format of the
    // other kind fails in its job, and leaves no file.
    let copied = ended(
        &se,
        &copy(json!({
            "from": { "path": "vols/NEW.cckd" },
            "to": { "library": "shared", "path": "copies/NEW.ckd" },
            "format": "ckd",
        })),
    );
    assert_eq!(copied["state"], "succeeded", "{copied}");
    assert_eq!(
        copied["target"],
        "/api/v1/cpcs/TEST/media/files?library=shared&path=copies%2FNEW.ckd"
    );
    assert!(home.join("media/copies/NEW.ckd").is_file());
    let rechecked = ended(
        &se,
        &check(json!({ "file": { "library": "shared", "path": "copies/NEW.ckd" } })),
    );
    assert_eq!(rechecked["result"]["exit_code"], 0, "{rechecked}");
    let onto = copy(json!({
        "from": { "path": "vols/NEW.cckd" },
        "to": { "path": "vols/NEW.cckd" },
    }));
    assert_eq!((onto.status(), onto.problem()), (409, Some("exists")));
    let wrong = ended(
        &se,
        &copy(json!({
            "from": { "path": "vols/NEW.cckd" },
            "to": { "path": "vols/NEW.cfba" },
            "format": "cfba",
        })),
    );
    assert_eq!(wrong["state"], "failed", "{wrong}");
    assert_eq!(wrong["error"]["message_id"], "FE0824E", "{wrong}");
    let detail = wrong["error"]["detail"].as_str().unwrap();
    assert!(!detail.contains(dir.to_str().unwrap()), "{detail}");
    assert!(!dir.join("vols/NEW.cfba").exists());
}

#[test]
fn the_files_a_dasd_job_holds() {
    let (se, dir) = se_at_home("job", "", None);
    let x = json!({ "path": "X.cckd" });
    let made = ended(
        &se,
        &se.post(
            &format!("{DASD}/init"),
            &json!({ "file": x, "type": "3330" }),
        ),
    );
    assert_eq!(made["state"], "succeeded", "{made}");
    // Another process holds the volume: the check waits for its lock, a
    // second, and holds the file meanwhile.
    let other = File::open(dir.join("X.cckd")).unwrap();
    other.try_lock().unwrap();
    let first = se.post(&format!("{DASD}/check"), &json!({ "file": x }));
    assert_eq!(first.status(), 202, "{}", first.body);
    let id = first.body["id"].as_str().unwrap();
    let busy = |g: Got, what: &str| {
        assert_eq!(
            (g.status(), g.problem()),
            (409, Some("object-busy")),
            "{what}: {}",
            g.body
        );
        assert_eq!(g.body["job"], id, "{what}");
    };
    busy(
        se.post(&format!("{DASD}/check"), &json!({ "file": x })),
        "check",
    );
    busy(
        se.post(
            &format!("{DASD}/copy"),
            &json!({ "from": x, "to": { "path": "Y.cckd" } }),
        ),
        "copy",
    );
    busy(
        se.request(
            "DELETE",
            &format!("{FILES}?path=X.cckd"),
            &[("If-Match", "*")],
            b"",
        ),
        "delete",
    );
    busy(put(&se, "X.cckd", &[("If-Match", "*")], b"new"), "upload");
    let job = se.ended(id);
    assert_eq!(
        job["result"],
        json!({ "exit_code": 12, "meaning": "locked", "repaired": false }),
        "{job}"
    );
    // Free of the job, still held by the other: a repair and a copy are
    // refused at once.
    let repair = se.post(
        &format!("{DASD}/check"),
        &json!({ "file": x, "repair": true }),
    );
    assert_eq!((repair.status(), repair.problem()), (409, Some("in-use")));
    let copy = se.post(
        &format!("{DASD}/copy"),
        &json!({ "from": x, "to": { "path": "Y.cckd" } }),
    );
    assert_eq!((copy.status(), copy.problem()), (409, Some("in-use")));
    drop(other);
    let repaired = ended(
        &se,
        &se.post(
            &format!("{DASD}/check"),
            &json!({ "file": x, "repair": true }),
        ),
    );
    assert_eq!(repaired["result"]["exit_code"], 0, "{repaired}");
}

/// A volume the CPC writes, one it only reads, and a base image under
/// shadow files, which it only reads too (D133, D141).
const EMIO_VOLUMES: &str = r#"
[device.150]
backend = "ckd"
path = "mvs/MVSRES.cckd"

[device.151]
backend = "ckd"
path = "mvs/READ.cckd"
readonly = true

[device.152]
backend = "ckd"
path = "mvs/BASE.cckd"
shadow = "mvs/BASE_1.cckd"
"#;

#[test]
fn a_volume_the_running_cpc_has_attached() {
    let (fake, _events) = Fake::new();
    *fake.devices.lock().unwrap() = [0x150, 0x151, 0x152]
        .map(|n| device(n, "3350", "ckd", true))
        .to_vec();
    let (se, _dir) = se_at_home("attached", EMIO_VOLUMES, Some(fake));
    for path in ["mvs/MVSRES.cckd", "mvs/READ.cckd", "mvs/BASE.cckd"] {
        let made = ended(
            &se,
            &se.post(
                &format!("{DASD}/init"),
                &json!({ "file": { "path": path }, "type": "3350", "cylinders": 5 }),
            ),
        );
        assert_eq!(made["state"], "succeeded", "{made}");
    }
    // Written by its device: checked as the command finds it, its lock
    // held; neither repaired, copied nor downloaded.
    let res = json!({ "path": "mvs/MVSRES.cckd" });
    let checked = ended(
        &se,
        &se.post(&format!("{DASD}/check"), &json!({ "file": res })),
    );
    assert_eq!(
        checked["result"],
        json!({ "exit_code": 12, "meaning": "locked", "repaired": false }),
        "{checked}"
    );
    assert!(
        first_said(&checked).contains("150 of the CPC TEST"),
        "{checked}"
    );
    let repair = se.post(
        &format!("{DASD}/check"),
        &json!({ "file": res, "repair": true }),
    );
    assert_eq!((repair.status(), repair.problem()), (409, Some("in-use")));
    assert_eq!(
        repair.body["in_use_by"],
        json!([{ "cpc": "TEST", "device": "150" }])
    );
    let copy = se.post(
        &format!("{DASD}/copy"),
        &json!({ "from": res, "to": { "path": "mvs/COPY.cckd" } }),
    );
    assert_eq!((copy.status(), copy.problem()), (409, Some("in-use")));
    let down = se.get(&format!("{FILES}?path=mvs/MVSRES.cckd"));
    assert_eq!((down.status(), down.problem()), (409, Some("in-use")));
    // Only read by its device, under a shared lock as the device's: checked,
    // copied and downloaded, but not repaired, replaced or deleted.
    for (path, device) in [("mvs/READ.cckd", "151"), ("mvs/BASE.cckd", "152")] {
        let file = json!({ "path": path });
        let checked = ended(
            &se,
            &se.post(&format!("{DASD}/check"), &json!({ "file": file })),
        );
        assert_eq!(checked["result"]["exit_code"], 0, "{checked}");
        let copied = ended(
            &se,
            &se.post(
                &format!("{DASD}/copy"),
                &json!({ "from": file, "to": { "path": format!("{path}.copy") } }),
            ),
        );
        assert_eq!(copied["state"], "succeeded", "{copied}");
        let down = se.get(&format!("{FILES}?path={path}"));
        assert_eq!(down.status(), 200, "{path}: {}", down.body);
        let tag = etag_of(&down);
        let repair = se.post(
            &format!("{DASD}/check"),
            &json!({ "file": file, "repair": true }),
        );
        assert_eq!(
            (repair.status(), repair.problem()),
            (409, Some("in-use")),
            "{path}"
        );
        assert_eq!(
            repair.body["in_use_by"],
            json!([{ "cpc": "TEST", "device": device }])
        );
        let over = put(&se, path, &[("If-Match", &tag)], b"new");
        assert_eq!(
            (over.status(), over.problem()),
            (409, Some("in-use")),
            "{path}"
        );
        let gone = se.request(
            "DELETE",
            &format!("{FILES}?path={path}"),
            &[("If-Match", &tag)],
            b"",
        );
        assert_eq!(
            (gone.status(), gone.problem()),
            (409, Some("in-use")),
            "{path}"
        );
    }
}
