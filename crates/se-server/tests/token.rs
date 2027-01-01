//! The SE API's token over a real socket (D248): a request without it or
//! with another is 401 with its challenge, `GET /api/version` and the
//! CORS preflight go without it, an upgrade without it is refused and
//! closed, a wrong token locks nothing out; the start's messages name the
//! file, with the token only where asked and never in the log; the token
//! is kept across starts and new on request; a damaged or open file stops
//! the start (FE0841E).

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use ferrite_se_server::{Config, Server};

const CPCS: &str = "/api/v1/cpcs";

/// A token of the right form that is not the SE's.
const OTHER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn a_request_presents_the_se_s_token() {
    let se = se_with("token-request", &["http://127.0.0.1:8080"], None);
    assert_eq!(se.token.len(), 64);
    assert_ne!(se.token, OTHER);
    // The version goes without it.
    let g = se.request("GET", "/api/version", &[("Authorization", "")], b"");
    assert_eq!(g.status(), 200);
    // None: the challenge, without an error.
    let g = se.request("GET", CPCS, &[("Authorization", "")], b"");
    assert_eq!((g.status(), g.problem()), (401, Some("unauthenticated")));
    assert_eq!(g.header("Content-Type"), Some("application/problem+json"));
    assert_eq!(
        g.header("WWW-Authenticate"),
        Some("Bearer realm=\"ferrite-se\"")
    );
    assert!(
        g.body["detail"].as_str().unwrap().contains("FE0840I"),
        "{}",
        g.body
    );
    // Another scheme presents none.
    let g = se.request("GET", CPCS, &[("Authorization", "Basic dXNlcjpwdw==")], b"");
    assert_eq!(g.status(), 401);
    assert_eq!(
        g.header("WWW-Authenticate"),
        Some("Bearer realm=\"ferrite-se\"")
    );
    // Another token: `invalid_token`, and never echoed.
    let other = format!("Bearer {OTHER}");
    for presented in [other.as_str(), "Bearer short", "Bearer"] {
        let g = se.request("GET", CPCS, &[("Authorization", presented)], b"");
        assert_eq!(g.status(), 401, "{presented}");
        let raw = String::from_utf8_lossy(&g.raw);
        assert!(!raw.contains(OTHER) && !raw.contains("short"), "{raw}");
    }
    let g = se.request("GET", CPCS, &[("Authorization", &other)], b"");
    assert_eq!(
        g.header("WWW-Authenticate"),
        Some("Bearer realm=\"ferrite-se\", error=\"invalid_token\"")
    );
    // An operation without it is not done.
    let g = se.request(
        "POST",
        &format!("{CPCS}/TEST/power-on"),
        &[("Authorization", "")],
        b"{}",
    );
    assert_eq!(g.status(), 401);
    assert_eq!(se.state(), "no-power");
    // The CORS preflight goes without it and allows the header; the 401
    // carries the CORS fields, so that a page can read it.
    let g = se.request(
        "OPTIONS",
        &format!("{CPCS}/TEST/power-on"),
        &[
            ("Authorization", ""),
            ("Origin", "http://127.0.0.1:8080"),
            ("Access-Control-Request-Method", "POST"),
            (
                "Access-Control-Request-Headers",
                "authorization, content-type",
            ),
        ],
        b"",
    );
    assert_eq!(g.status(), 204);
    assert!(
        g.header("Access-Control-Allow-Headers")
            .unwrap()
            .starts_with("Authorization, "),
        "{:?}",
        g.header("Access-Control-Allow-Headers")
    );
    let g = se.request(
        "GET",
        CPCS,
        &[("Authorization", ""), ("Origin", "http://127.0.0.1:8080")],
        b"",
    );
    assert_eq!(g.status(), 401);
    assert_eq!(
        g.header("Access-Control-Allow-Origin"),
        Some("http://127.0.0.1:8080")
    );
    // No lockout, no delay (D248 Q3): the right token after the wrong
    // ones, any case of the scheme.
    for scheme in ["Bearer", "bearer", "BEARER"] {
        let presented = format!("{scheme} {}", se.token);
        let g = se.request("GET", CPCS, &[("Authorization", &presented)], b"");
        assert_eq!(g.status(), 200, "{scheme}");
    }
    // Each refusal is logged with the client's address (FE0816I), never
    // with what came; the log has neither token.
    let refused = format!("POST {CPCS}/TEST/power-on from 127.0.0.1:");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let file = loop {
        let file = std::fs::read_to_string(se._dir.0.join("logs/se.log")).unwrap_or_default();
        if file
            .lines()
            .any(|l| l.contains("FE0816I") && l.contains(&refused) && l.contains(": 401\""))
        {
            break file;
        }
        assert!(std::time::Instant::now() < end, "no FE0816I 401: {file}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(file.contains("FE0840I"), "{file}");
    assert!(!file.contains(&se.token) && !file.contains(OTHER), "{file}");
}

#[test]
fn an_upgrade_without_the_token_is_refused_and_closed() {
    let se = se("token-upgrade");
    for token in [None, Some(OTHER)] {
        let Err(refused) = se.upgrade_as("/api/v1/events", token) else {
            panic!("{token:?}: upgraded")
        };
        assert_eq!(refused, (401, Some("unauthenticated".into())), "{token:?}");
    }
    // The connection closes after the reply: read to its end.
    let mut s = TcpStream::connect(se.address).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "GET /api/v1/events HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        se.host()
    )
    .unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 401 "), "{reply}");
    assert!(reply.contains("Connection: close\r\n"), "{reply}");
    // With it: the stream.
    let mut s = se.stream();
    s.close();
}

/// A request of a WebSocket's operation that asks for none, or for
/// another version, is 426 with what it takes and no body, a status the
/// document declares.
#[test]
fn a_websocket_operation_without_the_upgrade_is_426() {
    let se = se("token-426");
    let old = [
        ("Upgrade", "websocket"),
        ("Connection", "Upgrade"),
        ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ("Sec-WebSocket-Version", "8"),
    ];
    for target in ["/api/v1/events", "/api/v1/cpcs/TEST/tn3270"] {
        for headers in [&[][..], &old[..]] {
            let got = se.request("GET", target, headers, b"");
            assert_eq!(got.head.status, 426, "{target}");
            assert_eq!(got.head.headers.get("upgrade"), Some("websocket"));
            // Both options: the upgrade's, and that the connection ends.
            assert!(got.head.headers.has_token("connection", "upgrade"));
            assert!(got.head.headers.has_token("connection", "close"));
            let version = got.head.headers.get("sec-websocket-version");
            assert_eq!(version, Some("13"));
            assert!(got.raw.is_empty());
        }
    }
}

/// The SE's start on `dir` as `ferrite se` makes it.
fn config(dir: &Scratch, new_token: bool, show_token: bool) -> Config {
    Config {
        name: "TEST".into(),
        model: "3033".into(),
        dir: dir.0.clone(),
        settings: None,
        listen: "127.0.0.1:0".into(),
        host_names: Vec::new(),
        allow_origins: Vec::new(),
        serial: Some("000001".into()),
        power_off_limit: None,
        version: "0".into(),
        commit: None,
        new_token,
        show_token,
        records: None,
    }
}

#[test]
fn the_token_is_kept_across_starts_and_new_on_request() {
    let se = se("token-kept");
    let first = se.token.clone();
    let file = ferrite_se_api::token::file(&se._dir.0).unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{first}\n")
    );
    // The start's messages name the file, without the token.
    assert_eq!(
        se.said[1],
        format!("FE0840I the SE API's token is in {}", file.display())
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let dir = ended(se);
    let again = se_on(dir, &[], None, None);
    assert_eq!(again.token, first);
    let dir = ended(again);
    // `--new-token`, the token shown: a new one, in the file and the
    // message, never in the log.
    let (server, said) =
        Server::bind(&config(&dir, true, true), Box::new(Shared(Arc::default()))).unwrap();
    let new = server.token().as_str().to_string();
    assert_ne!(new, first);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{new}\n"));
    assert_eq!(
        said[1].to_string(),
        format!("FE0840I the SE API's token {new} is in {}", file.display())
    );
    // The log is written on a thread of its own: once it has all three
    // starts, it has what this one told.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let log = loop {
        let log = std::fs::read_to_string(dir.0.join("logs/se.log")).unwrap_or_default();
        if log.matches("FE0840I").count() == 3 {
            break log;
        }
        assert!(std::time::Instant::now() < end, "not three FE0840I: {log}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(!log.contains(&new) && !log.contains(&first), "{log}");
}

#[test]
#[cfg(unix)]
fn a_damaged_or_open_token_file_stops_the_start() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("token-bad");
    let file = dir.0.join("se.token");
    let start = |new| Server::bind(&config(&dir, new, false), Box::new(Shared(Arc::default())));
    std::fs::write(&file, "not a token\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let Err(m) = start(false) else {
        panic!("started on a damaged file")
    };
    let m = m.to_string();
    assert!(m.starts_with("FE0841E "), "{m}");
    assert!(m.contains("--new-token"), "{m}");
    // Nothing listens: no port is written.
    assert!(!dir.0.join("run/se.port").exists());
    std::fs::write(&file, format!("{OTHER}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let Err(m) = start(false) else {
        panic!("started on an open file")
    };
    let m = m.to_string();
    assert!(m.starts_with("FE0841E ") && m.contains("chmod 600"), "{m}");
    // `--new-token` replaces it, private again.
    let (server, _) = start(true).unwrap();
    assert_ne!(server.token().as_str(), OTHER);
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
