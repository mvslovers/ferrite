//! The power-off's job of a CPC that the SE took over at its start, whose
//! process is not its child: it ends once the process has, by the lock on
//! `run/cpc.lock` that the process holds, and once the media of the CPC's
//! drives are free; and it fails, the CPC still the SE's, where the process
//! does not end (FE0846E), also where that is a process found in place of
//! the SE's own, which was killed.

mod common;

use std::fs::File;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use ferrite_control::{Cpc, Files, Order, OrderKind, Refused, Reply, ReplyKind, Server};
use ferrite_se_server::Processes;
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";

/// How long a test holds a lock that the job has to wait for.
const HELD: Duration = Duration::from_millis(400);

/// A CPC whose only order is the power-off.
struct Off;

impl Cpc for Off {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let id = order.id;
        match order.kind {
            OrderKind::PowerOff => Ok(Reply {
                id,
                kind: ReplyKind::PoweredOff {
                    messages: Vec::new(),
                    failed: false,
                },
            }),
            _ => Err(Refused {
                id,
                text: "not in this test".into(),
            }),
        }
    }
}

/// An SE that has taken over, by its files, a CPC process of the directory
/// `dir`, which is a thread of the test.
fn taken_over(dir: Scratch) -> Se {
    let files = Files::of(&dir.0).unwrap();
    let server = Server::bind().unwrap();
    let token = server.token().clone();
    files.write(server.port(), &token).unwrap();
    // As a process, it answers on its port for a moment after the reply to
    // its power-off: another port, since the server closes its own.
    let answers = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = answers.local_addr().unwrap().port();
    let after = files.clone();
    thread::spawn(move || {
        server.serve(&Off);
        thread::sleep(Duration::from_millis(50));
        files.remove().unwrap();
        drop(answers);
    });
    let processes = Processes::new(PathBuf::from("no-ferrite"), dir.0.clone()).unwrap();
    let limit = Some(Duration::from_secs(600));
    let se = se_by(dir, &[], limit, None, Arc::default(), Box::new(processes));
    assert!(se.said.iter().any(|m| m.starts_with("FE0804I")));
    after.write(port, &token).unwrap();
    se
}

/// Powers the CPC off while `lock` is held, which is let go after [`HELD`]:
/// the job runs until then, the CPC not without power before.
fn waits_for(se: &Se, lock: File) {
    let off = se.post(&format!("{CPC}/deactivate"), &json!({"force": true}));
    assert_eq!(off.status(), 202, "{}", off.body);
    let id = off.body["id"].as_str().unwrap();
    let end = Instant::now() + HELD;
    while Instant::now() < end {
        let job = se.get(&format!("/api/v1/jobs/{id}")).body;
        assert_eq!(job["state"], "running", "{job}");
        assert_ne!(se.state(), "no-power");
        thread::sleep(Duration::from_millis(10));
    }
    drop(lock);
    let job = se.ended(id);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(se.state(), "no-power");
}

#[test]
fn the_job_waits_for_the_end_of_the_process() {
    let dir = Scratch::new("off-process");
    let lock = Files::of(&dir.0).unwrap().open_lock().unwrap();
    lock.lock().unwrap();
    waits_for(&taken_over(dir), lock);
}

/// The process of an older Ferrite has no `run/cpc.lock`: its media tell.
#[test]
fn the_job_waits_until_the_media_are_free() {
    let dir = Scratch::new("off-media");
    std::fs::write(
        dir.0.join("emio.toml"),
        "[device.\"190\"]\nbackend = \"ckd\"\npath = \"base.3350\"\nreadonly = true\n\
         shadow = \"vol_*.3350\"\n",
    )
    .unwrap();
    let shadow = File::create(dir.0.join("vol_1.3350")).unwrap();
    shadow.lock().unwrap();
    let se = taken_over(dir);
    assert!(!se._dir.0.join("run/cpc.lock").exists());
    waits_for(&se, shadow);
}

#[test]
fn a_process_that_does_not_end_fails_the_job_and_stays_the_ses() {
    let (fake, _events) = Fake::new();
    let slow = (Duration::from_secs(3), Duration::from_millis(20));
    *fake.slow.lock().unwrap() = slow;
    let se = se_limited(
        "off-never",
        &[],
        Some(Arc::clone(&fake)),
        Some(Duration::from_secs(1)),
    );
    let off = |path: &str, body: &Value| {
        let g = se.post(&format!("{CPC}/{path}"), body);
        assert_eq!(g.status(), 202, "{}", g.body);
        se.ended(g.body["id"].as_str().unwrap())
    };
    let job = off("deactivate", &json!({"force": true}));
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["error"]["message_id"], "FE0846E", "{job}");
    let detail = job["error"]["detail"].as_str().unwrap();
    assert!(
        detail.starts_with(
            "the CPC process has not ended: its power-off took longer than [se] \
             power_off_limit, 1 s; this SE took it over and cannot kill it."
        ) && detail.ends_with("not closed yet: 140 v140.cckd"),
        "{detail}"
    );
    assert_eq!(se.fakes.kills.load(Ordering::SeqCst), 1);
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "status-check", "{cpc}");
    assert!(cpc.get("busy_job").is_none());
    // Nor does a power-on reset start a second process beside it.
    let por = off("power-on-reset", &Value::Null);
    assert_eq!(por["state"], "failed", "{por}");
    assert_eq!(por["error"]["message_id"], "FE0806E", "{por}");
    assert_eq!(se.fakes.starts.load(Ordering::SeqCst), 0);
    assert_eq!(se.state(), "status-check");
    // Powered off again, once it can: the CPC has no power.
    fake.slow.lock().unwrap().0 = Duration::ZERO;
    let job = off("deactivate", &Value::Null);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(se.state(), "no-power");
}

/// The SE's own process was killed, and another CPC process runs for the
/// directory: the power-off goes to that one, which the SE cannot kill.
#[test]
fn a_process_found_in_place_of_the_ses_own_is_not_called_killed() {
    let se = se_limited("off-other", &[], None, Some(Duration::from_secs(1)));
    se.fakes.processes.store(true, Ordering::SeqCst);
    assert_eq!(se.reset()["state"], "succeeded");
    let own = se.fakes.last();
    own.powered_off.store(true, Ordering::SeqCst);
    own.lose();
    let (other, _events) = Fake::new();
    *other.slow.lock().unwrap() = (Duration::from_secs(3), Duration::from_millis(20));
    *se.fakes.running.lock().unwrap() = Some(Arc::clone(&other));
    let g = se.post(&format!("{CPC}/deactivate"), &json!({"force": true}));
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = se.ended(g.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["error"]["message_id"], "FE0846E", "{job}");
    assert_eq!(se.state(), "status-check");
}
