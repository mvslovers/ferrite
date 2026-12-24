//! That the SE runs, for the user's programs (D251 M2, Q4): the lock on
//! its CPC directory, which one SE holds, and its record.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use common::*;
use ferrite_se_api::{record, token};
use ferrite_se_server::{Config, Server};

fn config(dir: &Scratch, listen: &str, records: Option<PathBuf>) -> Config {
    Config {
        name: "TEST".into(),
        model: "3033".into(),
        dir: dir.0.clone(),
        settings: None,
        listen: listen.into(),
        host_names: Vec::new(),
        allow_origins: Vec::new(),
        serial: None,
        power_off_limit: None,
        version: "1.2.3".into(),
        commit: None,
        new_token: false,
        show_token: false,
        records,
    }
}

fn bind(config: &Config) -> Result<(Server, Vec<String>), String> {
    Server::bind(config, Box::new(Shared(Arc::default())))
        .map(|(server, said)| (server, said.iter().map(ToString::to_string).collect()))
        .map_err(|m| m.to_string())
}

#[test]
fn one_se_for_a_cpc_directory() {
    let dir = Scratch::new("running-one");
    let mut config = config(&dir, "127.0.0.1:0", None);
    let (server, _) = bind(&config).unwrap();
    record::running(&dir.0).unwrap();
    let files = [token::file(&dir.0).unwrap(), dir.0.join("run/se.port")];
    let now = || {
        files
            .each_ref()
            .map(|f| std::fs::read_to_string(f).unwrap())
    };
    let first = now();
    // The second one leaves the first one's token and port as they are.
    config.new_token = true;
    let Err(m) = bind(&config) else {
        panic!("two SEs")
    };
    assert!(m.starts_with("FE0843E ") && m.contains("se.lock"), "{m}");
    assert_eq!(now(), first);
    server.running().release();
    assert!(record::running(&dir.0).is_err());
    bind(&config).unwrap();
    assert_ne!(now()[0], first[0]);
}

#[test]
fn the_record_says_where_the_se_is_reached() {
    // An SE on every address is reached on the loopback one, and one that
    // listens on a name by the address it took.
    for (name, listen, reached) in [
        ("running-loopback", "127.0.0.1:0", "127.0.0.1"),
        ("running-every", "0.0.0.0:0", "127.0.0.1"),
        ("running-name", "localhost:0", ""),
    ] {
        let dir = Scratch::new(name);
        let records = dir.0.join("records");
        let (server, said) = bind(&config(&dir, listen, Some(records.clone()))).unwrap();
        assert!(!said.iter().any(|m| m.contains("FE0844I")), "{said:?}");
        let all = record::all(&records).unwrap();
        let [r] = &all[..] else { panic!("{all:?}") };
        let port = server.address().unwrap().port();
        let ip = match reached {
            "" => server.address().unwrap().ip().to_string(),
            ip => ip.to_string(),
        };
        let address = if ip.contains(':') {
            format!("[{ip}]:{port}")
        } else {
            format!("{ip}:{port}")
        };
        assert_eq!(
            (r.name.as_str(), &r.address, r.pid, r.ferrite.as_str()),
            ("TEST", &address, std::process::id(), "1.2.3"),
            "{listen}"
        );
        // In full, on Windows without the `\\?\` that std puts before it.
        let full = std::fs::canonicalize(&dir.0).unwrap();
        let full = full.to_str().unwrap();
        let full = full.strip_prefix(r"\\?\").unwrap_or(full);
        assert_eq!(r.directory.to_str(), Some(full));
        assert_eq!(r.here(), Ok(()));
        // The record has no token.
        let token = server.token().as_str().to_string();
        let file = std::fs::read_dir(&records).unwrap().next().unwrap();
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!text.contains(&token) && !text.contains("token"), "{text}");
        let running = Arc::clone(server.running());
        let at = r.address.parse().unwrap();
        thread::spawn(move || server.serve());
        let se = Se {
            address: at,
            fakes: Arc::default(),
            said,
            token,
            running,
            _dir: dir,
        };
        let g = se.request("GET", "/api/v1/cpcs", &[("Host", &address)], b"");
        assert_eq!(g.status(), 200, "{address}: {}", g.body);
        se.running.end();
        assert_eq!(record::all(&records).unwrap(), []);
        // The lock is the process's to its end.
        record::running(&se._dir.0).unwrap();
    }
}

/// What an SE left that was killed leads nowhere once another SE of the
/// directory runs, also where that one has another directory of records.
#[test]
fn what_was_left_behind_goes_with_the_next_start() {
    let dir = Scratch::new("running-left");
    let old = "127.0.0.1:9".parse().unwrap();
    std::fs::create_dir_all(dir.0.join("run")).unwrap();
    let mut config = config(&dir, "127.0.0.1:0", Some(dir.0.join("records")));
    record::open_lock(&dir.0).unwrap();
    record::write_address(&dir.0, old).unwrap();
    let (server, _) = bind(&config).unwrap();
    assert!(record::running_at(&dir.0, old).is_err());
    record::running_at(&dir.0, server.address().unwrap()).unwrap();
    server.running().release();
    assert!(!record::address_file(&dir.0).exists());
    record::write_address(&dir.0, old).unwrap();
    // Without a directory of records it still says where it is.
    config.records = None;
    let (server, said) = bind(&config).unwrap();
    assert!(said.iter().any(|m| m.starts_with("FE0844I ")), "{said:?}");
    assert!(record::running_at(&dir.0, old).is_err());
    record::running_at(&dir.0, server.address().unwrap()).unwrap();
}

/// Without the lock where the old address stays, as with it a client would
/// go by that.
#[test]
fn an_address_that_stays_releases_the_lock() {
    let dir = Scratch::new("running-stays");
    std::fs::create_dir_all(record::address_file(&dir.0)).unwrap();
    let records = dir.0.join("records");
    let (_server, said) = bind(&config(&dir, "127.0.0.1:0", Some(records.clone()))).unwrap();
    assert!(
        said.iter()
            .any(|m| m.starts_with("FE0844I ") && m.contains("se.address")),
        "{said:?}"
    );
    assert!(record::running(&dir.0).is_err());
    assert_eq!(record::all(&records).unwrap(), []);
}

#[test]
fn an_se_that_cannot_be_recorded_starts() {
    let dir = Scratch::new("running-unrecorded");
    // The place of the records is a file.
    let records = dir.0.join("records");
    std::fs::write(&records, "").unwrap();
    let (server, said) = bind(&config(&dir, "127.0.0.1:0", Some(records.clone()))).unwrap();
    let told = |said: &[String]| said.iter().filter(|m| m.starts_with("FE0844I ")).count();
    assert_eq!(told(&said), 1, "{said:?}");
    record::running(&dir.0).unwrap();
    server.running().release();
    // No lock to take: no record either.
    std::fs::remove_file(&records).unwrap();
    std::fs::remove_file(record::lock_file(&dir.0)).unwrap();
    std::fs::create_dir(record::lock_file(&dir.0)).unwrap();
    let (_server, said) = bind(&config(&dir, "127.0.0.1:0", Some(records.clone()))).unwrap();
    assert_eq!(told(&said), 1, "{said:?}");
    assert_eq!(record::all(&records).unwrap(), []);
}
