//! The download of a system's release through the SE (D247 step 5e):
//! `fetchRelease`, its progress, cancel and end, and what it refuses; and
//! `addImage` with `fetch`. The publisher's server is a function of the
//! test's, as the download itself is ferrite-system's and tested there.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use common::*;
use ferrite_command::message::{Message, number};
use ferrite_se_api::ServerFrame;
use ferrite_system::fetch::{Caller, Error};
use ferrite_system::place::{self, NewRequest};
use ferrite_system::{catalogue, ports};
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";
const IMAGES: &str = "/api/v1/cpcs/TEST/images";

fn refused(g: &Got) -> (u16, Option<&str>) {
    (g.status(), g.problem())
}

fn detail(g: &Got) -> &str {
    g.body["detail"].as_str().unwrap_or_default()
}

fn no_path(body: &Value, home: &Home) {
    let name = home.around().file_name().unwrap().to_str().unwrap();
    assert!(!body.to_string().contains(name), "{body}");
}

fn fetch(se: &Se, system: &str) -> Got {
    se.post(&format!("/api/v1/systems/{system}/fetch"), &Value::Null)
}

fn cancel(se: &Se, id: &str) {
    let g = se.request("DELETE", &format!("/api/v1/jobs/{id}"), &[], b"");
    assert!(matches!(g.status(), 202 | 204), "{}", g.body);
}

/// The id of the job of a 202.
fn id(g: &Got) -> &str {
    assert_eq!(g.status(), 202, "{}", g.body);
    g.body["id"].as_str().unwrap()
}

/// The end of the job of a 202, which has no path of the SE's host.
fn done(se: &Se, home: &Home, g: &Got) -> Value {
    let job = se.ended(id(g));
    no_path(&job, home);
    job
}

/// A server that has the release: the first half comes, and the rest once
/// the test says so, or the cancel.
fn server(se: &Se) -> Sender<()> {
    let (go, wait) = channel();
    let wait: Mutex<Receiver<()>> = Mutex::new(wait);
    let release = move |dir: &Path, caller: &mut Caller| {
        let said = format!("the archive to {}", dir.display());
        (caller.out)(Message::info(number::RELEASE_FETCH, said));
        (caller.progress)(1 << 20, 2 << 20);
        let wait = wait.lock().unwrap_or_else(PoisonError::into_inner);
        while wait.recv_timeout(Duration::from_millis(5)).is_err() {
            if (caller.cancelled)() {
                return Err(Error::Cancelled);
            }
        }
        (caller.progress)(2 << 20, 2 << 20);
        std::fs::create_dir_all(dir).unwrap();
        Ok(())
    };
    *se.fakes.release.lock().unwrap() = Some(Arc::new(release));
    go
}

#[test]
fn a_release_fetched() {
    let (se, home) = se_at_home("fetch", |_| ());
    let all = se.get("/api/v1/systems").body;
    let all = all.as_array().unwrap();
    assert!(all.iter().all(|s| s["fetchable"] == true), "{all:?}");
    let mut stream = se.stream();
    stream.send(&json!({"type": "subscribe", "topics": ["jobs"]}));
    assert!(matches!(stream.frame(), ServerFrame::Subscribed(_)));

    let go = server(&se);
    let g = fetch(&se, "tk5");
    let first = id(&g).to_owned();
    assert_eq!(g.body["operation"], "fetchRelease");
    assert_eq!(g.body["target"], "/api/v1/systems/tk5");
    until(&mut stream, |e| {
        let progress = e.job.as_ref()?.progress.as_deref()?;
        (progress == "1 of 2 MiB fetched").then_some(())
    });
    // One at a time of a system; the CPC has nothing to do with it.
    let g = fetch(&se, "tk5");
    assert_eq!(refused(&g), (409, Some("object-busy")));
    assert_eq!(g.body["job"], json!(first));
    assert!(se.cpc().get("busy_job").is_none());
    go.send(()).unwrap();
    until(&mut stream, |e| {
        let progress = e.job.as_ref()?.progress.as_deref()?;
        (progress == "2 of 2 MiB fetched").then_some(())
    });
    let job = se.ended(&first);
    no_path(&job, &home);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["messages"][0]["id"], "FE0830I");
    let said = job["messages"][0]["text"].as_str().unwrap();
    assert!(said.starts_with("the archive to downloads"), "{said}");

    // It is there: neither again, nor another's word for it.
    let g = fetch(&se, "tk5");
    assert_eq!(refused(&g), (409, Some("exists")));
    assert!(detail(&g).starts_with("downloads"), "{}", g.body);
    no_path(&g.body, &home);

    // No room for it: refused before the job, with what is needed.
    let full = "the release of tk4 needs 430 MiB, and 90 MiB are free there; nothing is written";
    *se.fakes.no_room.lock().unwrap() = Some(full.into());
    let g = fetch(&se, "tk4");
    assert_eq!(refused(&g), (507, Some("no-space")));
    assert_eq!(detail(&g), format!("downloads: {full}"));
    *se.fakes.no_room.lock().unwrap() = None;

    // Cancelled, and then failed: another may follow.
    let g = fetch(&se, "tk4");
    cancel(&se, id(&g));
    assert_eq!(done(&se, &home, &g)["state"], "cancelled");
    *se.fakes.release.lock().unwrap() = None;
    let job = done(&se, &home, &fetch(&se, "tk4"));
    assert_eq!(job["state"], "failed", "{job}");
    let why = job["error"]["detail"].as_str().unwrap();
    assert!(why.ends_with("no server in a test"), "{why}");

    // The disk is full before it ends, by another's writes.
    let full = std::io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
    let words = full.to_string();
    let release = move |dir: &Path, _: &mut Caller| -> Result<(), Error> {
        Err(Error::Failed(format!("{}: {full}", dir.display())))
    };
    *se.fakes.release.lock().unwrap() = Some(Arc::new(release));
    let job = done(&se, &home, &fetch(&se, "tk4"));
    assert_eq!(job["error"]["type"], "urn:ferrite:problem:no-space");
    assert_eq!(job["error"]["status"], 507);
    let why = job["error"]["detail"].as_str().unwrap();
    assert!(why.starts_with("downloads"), "{why}");
    assert!(why.contains(&format!("{words}; ")), "{why}");
    assert!(why.ends_with(" MiB are free there"), "{why}");
}

/// The SE fetches what ferrite has built in, and no address of another's:
/// not of a system of the home's, also where it has a built-in one's name.
#[test]
fn no_other_systems_release_is_fetched() {
    let (se, home) = se_at_home("fetch-refused", |_| ());
    let tk5 = catalogue::system("tk5", None).unwrap().manifest;
    let zeros = "0".repeat(64);
    for name in ["mine", "tk5"] {
        let dir = home.0.join("systems").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!(
            "system = \"{name}\"\ntitle = \"T\"\nversion = \"1\"\npublisher = \"P\"\n\
             page = \"https://example.invalid/\"\narchive = \"x.tar\"\n\
             url = \"https://example.invalid/x.tar\"\narchive_size = 1\n\
             archive_sha256 = \"{zeros}\"\nunpacks_to = \"X\"\ntemplate = \"{}\"\n\
             image = \"MINE\"\n\
             volume = [{{ device = \"241\", type = \"3278-2\", file = \"a.3350\" }}]\n\
             [requires]\narchitecture = \"S/370\"\ncpus = {{ min = 1 }}\n\
             storage = {{ min = 1 }}\n\
             [[file]]\npath = \"a.3350\"\nsize = 1\nsha256 = \"{zeros}\"\nform = \"cckd\"\n",
            tk5.template
        );
        std::fs::write(dir.join("system.toml"), text).unwrap();
        let g = fetch(&se, name);
        assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
        let way = format!("ferrite systems fetch {name}");
        assert!(detail(&g).contains(&way), "{}", g.body);
        no_path(&g.body, &home);
        let all = se.get("/api/v1/systems").body;
        let one = all.as_array().unwrap().iter().find(|s| s["name"] == name);
        let one = one.unwrap();
        assert_eq!(one["source"], "home", "{one}");
        assert!(one.get("fetchable").is_none(), "{one}");
    }
    let g = fetch(&se, "nosuch");
    assert_eq!(refused(&g), (404, Some("not-found")));
    let g = se.post("/api/v1/systems/mvsce/fetch", &json!({"url": "x"}));
    assert_eq!(g.status(), 422, "{}", g.body);
    assert!(se.fakes.fetched.lock().unwrap().is_empty());
}

/// `addImage` with `fetch` on a CPC of TK5's template: the release is
/// fetched by the job, which can be cancelled until it has it.
#[test]
fn a_system_put_on_with_its_release_fetched() {
    let (se, home) = se_at_home("fetch-put-on", |dir| {
        let home = dir.parent().unwrap().parent().unwrap().to_path_buf();
        let request = NewRequest {
            name: "TEST".into(),
            release: None,
            dir: Some(dir.to_path_buf()),
            home,
            settings: None,
            version: "0.0.0-test".into(),
            image: None,
            ports: ports::Choice::default(),
            standalone: false,
        };
        std::fs::remove_dir_all(dir).unwrap();
        let template = catalogue::template("3033-tk5", None).unwrap();
        place::new_cpc(
            &template,
            None,
            &request,
            &mut |_, _, _| Ok(None),
            &mut |_| (),
        )
        .unwrap();
    });
    let add = |body: &Value| se.post(IMAGES, body);
    let g = add(&json!({"system": "tk5"}));
    assert_eq!(refused(&g), (409, Some("release-missing")));
    assert!(detail(&g).contains("fetchRelease"), "{}", g.body);
    assert!(se.fakes.fetched.lock().unwrap().is_empty());

    // A fetch under way is waited for, not doubled.
    let _go = server(&se);
    let ask = json!({"system": "tk5", "fetch": true});
    let alone = fetch(&se, "tk5");
    let g = add(&ask);
    assert_eq!(refused(&g), (409, Some("object-busy")));
    assert_eq!(g.body["job"], alone.body["id"]);
    cancel(&se, id(&alone));
    assert_eq!(done(&se, &home, &alone)["state"], "cancelled");

    // No room for the release: refused before the job.
    *se.fakes.no_room.lock().unwrap() = Some("no room".into());
    let g = add(&ask);
    assert_eq!(refused(&g), (507, Some("no-space")));
    assert_eq!(detail(&g), "downloads: no room");
    *se.fakes.no_room.lock().unwrap() = None;

    // Cancelled while it fetches: nothing is put on.
    let mut stream = se.stream();
    stream.send(&json!({"type": "subscribe", "topics": ["jobs"]}));
    assert!(matches!(stream.frame(), ServerFrame::Subscribed(_)));
    let fetching = |stream: &mut Stream, g: &Got| {
        let id = id(g);
        until(stream, |e| {
            let job = e.job.as_ref()?;
            let progress = job.progress.as_deref()?;
            (job.id == id && progress == "1 of 2 MiB fetched").then_some(())
        });
    };
    let g = add(&ask);
    fetching(&mut stream, &g);
    let on = se.post(&format!("{CPC}/power-on"), &Value::Null);
    assert_eq!(refused(&on), (409, Some("object-busy")));
    assert!(detail(&on).contains("fetches the release"), "{}", on.body);
    cancel(&se, id(&g));
    let job = done(&se, &home, &g);
    assert_eq!(job["state"], "cancelled", "{job}");
    assert!(se.cpc().get("busy_job").is_none());
    assert_eq!(se.cpc()["images"][0]["name"], "TEST");

    // Cancelled just as the fetch ends: the job ends with it, and the
    // release stays for the next.
    let late = |dir: &Path, caller: &mut Caller| {
        (caller.progress)(1 << 20, 2 << 20);
        while !(caller.cancelled)() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::create_dir_all(dir).unwrap();
        Ok(())
    };
    *se.fakes.release.lock().unwrap() = Some(Arc::new(late));
    let g = add(&ask);
    fetching(&mut stream, &g);
    cancel(&se, id(&g));
    let job = done(&se, &home, &g);
    assert_eq!(job["state"], "cancelled", "{job}");
    let downloads: Vec<_> = std::fs::read_dir(home.0.join("downloads"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(downloads.len(), 1, "{downloads:?}");
    std::fs::remove_dir(&downloads[0]).unwrap();
    let go = server(&se);

    // The release this server has is empty: the job goes on with it, and
    // finds that.
    let g = add(&ask);
    fetching(&mut stream, &g);
    go.send(()).unwrap();
    let job = done(&se, &home, &g);
    assert_eq!(job["state"], "failed", "{job}");
    let ids = job["messages"].as_array().unwrap().iter();
    let ids: Vec<_> = ids.map(|m| m["id"].as_str().unwrap()).collect();
    assert!(
        ids.contains(&"FE0830I") && ids.contains(&"FE0833I"),
        "{job}"
    );
    let release = se.fakes.fetched.lock().unwrap().clone();
    assert_eq!(release, ["tk5"; 4]);
    assert_eq!(se.cpc()["images"][0]["name"], "TEST");

    // The release is there now: `fetch` fetches it no second time.
    done(&se, &home, &add(&ask));
    assert_eq!(se.fakes.fetched.lock().unwrap().len(), 4);
}
