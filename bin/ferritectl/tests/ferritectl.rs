//! `ferritectl` against the fake SE: its output in the three forms, and
//! an exit code for each outcome.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use ferrite_se_api::record::{self, Record};
use ferrite_se_api::{
    ApiToken, ConsoleBackend, Device, DeviceNumber, DumpReason, Host, HostFileSystem, HostLoad,
    HostMemory, HostOs, HostProcessors, InUse, MediaKind, MediaLibrary, Message, Problem,
    ProblemType, Severity,
};
use ferrite_se_fake::{FakeDump, FakeMedium, FakeSe, Fault, World};
use serde_json::Value;

/// The SE API's token of every fake SE here (D248), which a run
/// presents through `FERRITE_SE_TOKEN` unless a test says otherwise.
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A fake SE of `world` whose token is [`TOKEN`].
fn start(mut world: World) -> std::io::Result<FakeSe> {
    world.token = ApiToken::parse(TOKEN).unwrap();
    FakeSe::start(world)
}

/// What a run of `ferritectl` gave.
struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {}", self.out))
    }
}

fn run_with(args: &[&str], env_se: Option<&str>) -> Run {
    // No cpcs.toml and no SE that runs: the SE is the option's or the
    // environment's (D251 Q1).
    let none = std::env::temp_dir().join("ferritectl-test-no-home");
    run_in(args, env_se, &none)
}

/// `$FERRITE_HOME` of `c` at `home`, the user's configuration in its
/// `config/` and the records of the SEs that run in its `state/`, so that
/// no test reads the user's own (D251 M3).
fn places(c: &mut Command, home: &Path) {
    c.env("FERRITE_HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("APPDATA", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("LOCALAPPDATA", home.join("state"));
}

/// As [`run_with`], with `$FERRITE_HOME` at `home`.
fn run_in(args: &[&str], env_se: Option<&str>, home: &Path) -> Run {
    spawn(args, env_se, home, None)
}

/// `ferritectl --se <the fake SE> args...` in the directory `dir`.
fn run_at(se: &FakeSe, args: &[&str], dir: &Path) -> Run {
    let mut all = vec!["--se", se.address()];
    all.extend(args);
    let none = std::env::temp_dir().join("ferritectl-test-no-home");
    spawn(&all, None, &none, Some(dir))
}

/// A run of `ferritectl`, in `dir` where one is given, presenting
/// [`TOKEN`].
fn spawn(args: &[&str], env_se: Option<&str>, home: &Path, dir: Option<&Path>) -> Run {
    spawn_with(args, env_se, Some(TOKEN), home, dir)
}

/// As [`spawn`], with `FERRITE_SE_TOKEN` at `env_token`, or without it.
fn spawn_with(
    args: &[&str],
    env_se: Option<&str>,
    env_token: Option<&str>,
    home: &Path,
    dir: Option<&Path>,
) -> Run {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ferritectl"));
    if let Some(dir) = dir {
        c.current_dir(dir);
    }
    c.args(args)
        .env_remove("FERRITE_SE")
        .env_remove("FERRITE_SE_TOKEN")
        .env_remove("USERNAME")
        .env("USER", "tester");
    places(&mut c, home);
    if let Some(se) = env_se {
        c.env("FERRITE_SE", se);
    }
    if let Some(token) = env_token {
        c.env("FERRITE_SE_TOKEN", token);
    }
    let Output {
        status,
        stdout,
        stderr,
    } = c.output().expect("ferritectl runs");
    Run {
        code: status.code().expect("an exit code"),
        out: String::from_utf8(stdout).unwrap(),
        err: String::from_utf8(stderr).unwrap(),
    }
}

/// `ferritectl --se <the fake SE> args...`.
fn run(se: &FakeSe, args: &[&str]) -> Run {
    let mut all = vec!["--se", se.address()];
    all.extend(args);
    run_with(&all, None)
}

fn two_cpcs() -> FakeSe {
    start(World::default().with_cpc("MVS1", 2).with_cpc("VM1", 1)).unwrap()
}

#[test]
fn list_and_status_in_three_forms() {
    let se = two_cpcs();
    let at = se.address();
    let r = run(&se, &["list"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        format!(
            "CPC   STATE          EXCEPTIONS  MESSAGES  SE\n\
             MVS1  not-operating  -           0         {at}\n\
             VM1   not-operating  -           0         {at}\n"
        )
    );
    let r = run(&se, &["list", "--plain"]);
    assert_eq!(
        r.out,
        format!("MVS1\tnot-operating\t-\t0\t{at}\nVM1\tnot-operating\t-\t0\t{at}\n")
    );
    let r = run(&se, &["--json", "list"]);
    let j = r.json();
    assert_eq!(
        (j["outcome"].as_str(), j["exit"].as_u64()),
        (Some("ok"), Some(0))
    );
    assert_eq!(j["result"][1]["name"], "VM1");
    let r = run(&se, &["status", "MVS1", "--plain"]);
    assert_eq!(
        r.out,
        "cpc\tMVS1\tnot-operating\t3033\tdefault\t-\t000001\n\
         image\tMVS1\tMVS1\tnot-operating\ts370\t-\t-\n\
         cpu\tMVS1\tMVS1\t0\tstopped\t-\t-\t-\n\
         cpu\tMVS1\tMVS1\t1\tstopped\t-\t-\t-\n"
    );
    let r = run(&se, &["status", "MVS1"]);
    assert!(r.out.contains("activation profile  default"), "{}", r.out);
    assert!(r.out.contains("serial              000001"), "{}", r.out);
    assert!(
        r.out.contains("image MVS1: not-operating, s370\n"),
        "{}",
        r.out
    );
    assert!(
        r.out
            .contains("CPU  STATE    UTIL%  PSW\n0    stopped  -      -\n"),
        "{}",
        r.out
    );
    // The SE's measures (D249 Q4): each CPU's utilization of the SE's
    // last second and the image's I/O rate, to one decimal.
    {
        let mut world = se.world();
        let image = &mut world.cpcs[0].images.as_mut().unwrap()[0];
        image.io_rate = Some(123.45);
        image.io_starts = Some(9_876);
        image.cpus[0].utilization = Some(99.95);
        image.cpus[1].utilization = Some(0.0);
    }
    let r = run(&se, &["status", "MVS1", "--plain"]);
    assert!(
        r.out.contains(
            "image\tMVS1\tMVS1\tnot-operating\ts370\t-\t123.5\n\
             cpu\tMVS1\tMVS1\t0\tstopped\t-\t-\t100.0\n\
             cpu\tMVS1\tMVS1\t1\tstopped\t-\t-\t0.0\n"
        ),
        "{}",
        r.out
    );
    let r = run(&se, &["status", "MVS1"]);
    assert!(
        r.out.contains(
            "image MVS1: not-operating, s370, 123.5 io/s\n\
             CPU  STATE    UTIL%  PSW\n\
             0    stopped  100.0  -\n\
             1    stopped  0.0    -\n"
        ),
        "{}",
        r.out
    );
    // What a CPU did in its last instruction step (D263), for a person and
    // in JSON; the records of a script stay as they are.
    let step = [
        "201F08  5820C010      L     2,16(0,12)",
        "GPR 2 00000000 -> 00012340  12 00205000",
    ];
    se.world().cpcs[0].images.as_mut().unwrap()[0].cpus[1].step =
        Some(step.map(str::to_owned).to_vec());
    let r = run(&se, &["status", "MVS1"]);
    assert!(
        r.out.contains(
            "1    stopped  0.0    -\n\
             CPU 1, last step:\n  \
             201F08  5820C010      L     2,16(0,12)\n  \
             GPR 2 00000000 -> 00012340  12 00205000\n"
        ),
        "{}",
        r.out
    );
    let r = run(&se, &["status", "MVS1", "--plain"]);
    assert!(
        r.out.ends_with("cpu\tMVS1\tMVS1\t1\tstopped\t-\t-\t0.0\n"),
        "{}",
        r.out
    );
    let r = run(&se, &["status", "MVS1", "--json"]);
    let image = &r.json()["result"]["images"][0];
    assert_eq!(image["cpus"][1]["step"], serde_json::json!(step));
    assert_eq!(
        (&image["io_starts"], &image["io_rate"]),
        (&serde_json::json!(9_876), &serde_json::json!(123.45))
    );
}

/// `do maxrates` (D277): the image's highest rates, and a refusal where the
/// SE has none.
#[test]
fn the_highest_rates() {
    let se = two_cpcs();
    let r = run(&se, &["do", "MVS1", "maxrates"]);
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    assert!(r.err.contains("has no highest rates"), "{}", r.err);
    let highest = serde_json::json!({
        "mips": 45.312, "mips_at": "2027-01-01T14:02:11Z",
        "io_rate": 812.0, "io_rate_at": "2027-01-01T14:03:40Z",
    });
    se.world().cpcs[0].images.as_mut().unwrap()[0].highest_rates =
        Some(serde_json::from_value(highest.clone()).unwrap());
    let r = run(&se, &["do", "MVS1", "maxrates"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let lines: Vec<&str> = r.out.lines().collect();
    assert_eq!(
        lines[0],
        "highest rates since the power-on reset, each over one second:"
    );
    assert!(lines[1].starts_with("45.312 million/s   "), "{}", r.out);
    assert!(lines[2].starts_with("812.0 io/s   "), "{}", r.out);
    let r = run(&se, &["do", "MVS1", "maxrates", "--plain"]);
    assert_eq!(
        r.out,
        "instructions\t45.312\t2027-01-01T14:02:11Z\nio\t812.0\t2027-01-01T14:03:40Z\n"
    );
    let r = run(&se, &["do", "MVS1", "maxrates", "--json"]);
    assert_eq!(r.json()["result"]["highest_rates"], highest);
}

#[test]
fn activate_waits_for_its_job_and_load_does_not_with_no_wait() {
    let se = two_cpcs();
    let r = run(
        &se,
        &[
            "activate", "MVS1", "--load", "mvs", "--user", "oper", "--plain",
        ],
    );
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let fields: Vec<&str> = r.out.trim_end().split('\t').collect();
    assert_eq!(
        fields[..4],
        ["1", "succeeded", "activate", "/api/v1/cpcs/MVS1"]
    );
    assert_eq!(fields[4].len(), 32, "the request id: {fields:?}");
    assert_eq!(fields[5], "oper");
    let r = run(&se, &["status", "MVS1", "--plain"]);
    assert!(r.out.starts_with("cpc\tMVS1\toperating\t"), "{}", r.out);
    assert!(
        r.out
            .contains("image\tMVS1\tMVS1\toperating\ts370\tmvs\t-\n")
    );
    // The body the SE read.
    let seen = se.seen();
    let activate = seen
        .iter()
        .find(|s| s.operation == Some("activate"))
        .unwrap();
    assert_eq!(activate.body, br#"{"load":"mvs"}"#);
    se.world().job_time = Duration::from_secs(5);
    let r = run(&se, &["load", "VM1", "--no-wait", "--clear", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let j = r.json();
    assert_eq!(j["result"]["state"], "running");
    assert_eq!(j["result"]["target"], "/api/v1/cpcs/VM1");
    assert_eq!(j["result"]["acting_user"], "tester");
    let seen = se.seen();
    let load = seen.iter().find(|s| s.operation == Some("load")).unwrap();
    assert_eq!(load.head.target, "/api/v1/cpcs/VM1/images/VM1/load");
    assert_eq!(load.body, br#"{"type":"clear"}"#);
}

#[test]
fn a_refusal_and_a_failed_job_exit_1() {
    let se = two_cpcs();
    se.fault(
        "activate",
        Fault::Refuse(Problem {
            detail: Some("a disruptive job runs on MVS1".into()),
            ..Problem::new(ProblemType::ObjectBusy, 409)
        }),
    );
    let r = run(&se, &["activate", "MVS1", "--json"]);
    assert_eq!(r.code, 1);
    assert_eq!(
        r.err,
        "ferritectl: refused: 409 object-busy: a disruptive job runs on MVS1\n"
    );
    let j = r.json();
    assert_eq!(j["outcome"], "refused");
    assert_eq!(j["status"], 409);
    assert_eq!(j["problem"]["detail"], "a disruptive job runs on MVS1");
    se.fault(
        "load",
        Fault::FailJob(Problem {
            detail: Some("no load profile zz".into()),
            ..Problem::new(ProblemType::NotFound, 404)
        }),
    );
    let r = run(&se, &["load", "MVS1", "--profile", "zz"]);
    assert_eq!(r.code, 1);
    assert!(
        r.out.starts_with("job 1 failed: load /api/v1/cpcs/MVS1"),
        "{}",
        r.out
    );
    assert_eq!(
        r.err,
        "ferritectl: job 1 failed: not-found: no load profile zz\n"
    );
    let r = run(&se, &["job", "1", "--json"]);
    assert_eq!(r.code, 0);
    let j = r.json();
    assert_eq!(j["result"]["state"], "failed");
    let r = run(&se, &["status", "NONE"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.err, "ferritectl: refused: 404 not-found: no CPC NONE\n");
}

#[test]
fn an_answer_lost_is_an_outcome_unknown_with_the_request_id() {
    let se = two_cpcs();
    se.fault("activate", Fault::Drop);
    let r = run(&se, &["activate", "MVS1", "--json"]);
    assert_eq!(r.code, 4, "{}", r.err);
    let id = r.json()["request_id"].as_str().unwrap().to_owned();
    assert!(
        r.err
            .contains(&format!("ferritectl jobs --request-id {id}")),
        "{}",
        r.err
    );
    let r = run(&se, &["jobs", "--request-id", &id, "--plain"]);
    assert_eq!((r.code, r.out.as_str()), (0, ""));
    se.fault("activate", Fault::DropAfter);
    let r = run(&se, &["activate", "MVS1", "--json"]);
    assert_eq!(r.code, 4);
    let id = r.json()["request_id"].as_str().unwrap().to_owned();
    let r = run(&se, &["jobs", "--request-id", &id, "--plain"]);
    assert!(r.out.starts_with("1\t"), "{}", r.out);
    assert_eq!(r.out.lines().count(), 1);
}

#[test]
fn a_job_whose_end_is_lost_or_late_is_an_outcome_unknown_with_its_id() {
    let se = two_cpcs();
    se.world().job_time = Duration::from_secs(30);
    let r = run(&se, &["activate", "MVS1", "--timeout", "0.3", "--json"]);
    assert_eq!(r.code, 4);
    let j = r.json();
    assert_eq!(j["outcome"], "unknown");
    assert_eq!(j["job_id"], "1");
    assert_eq!(j["result"]["state"], "running");
    assert!(
        r.err.contains("job 1 still running after 0.3 s"),
        "{}",
        r.err
    );
    for _ in 0..4 {
        se.fault("getJob", Fault::Drop);
    }
    se.world().job_time = Duration::ZERO;
    let r = run(&se, &["load", "VM1"]);
    assert_eq!(r.code, 4);
    assert!(r.err.contains("job 2 started, its end lost"), "{}", r.err);
    assert!(r.err.contains("ferritectl job 2 reads it"), "{}", r.err);
}

/// An SE that ends while the job runs: the job was sent, so nothing says
/// that nothing was.
#[test]
fn an_se_that_ends_during_a_job_leaves_its_outcome_unknown() {
    let se = two_cpcs();
    se.world().job_time = Duration::from_secs(60);
    let address = se.address().to_owned();
    let r = std::thread::scope(|scope| {
        let run = scope.spawn(|| run_with(&["--se", &address, "activate", "MVS1"], None));
        let polled = || se.seen().iter().any(|s| s.operation == Some("getJob"));
        while !polled() && !run.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(se);
        run.join().unwrap()
    });
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(
        r.err
            .contains("outcome unknown: job 1 started, its end lost: "),
        "{}",
        r.err
    );
    assert!(!r.err.contains("not sent"), "{}", r.err);
}

/// The console's guard (D240 Q2): activate and load are disruptive, and
/// while the CPC's disruptive tasks are locked out ferritectl sends
/// neither, which the SE would not refuse.
#[test]
fn the_lockout_holds_the_disruptive_tasks() {
    let se = two_cpcs();
    se.world().cpcs[0].lockout_disruptive_tasks = Some(true);
    for args in [
        &["activate", "MVS1", "--json"][..],
        &["load", "MVS1", "--json"],
    ] {
        let r = run(&se, args);
        assert_eq!(r.code, 1, "{}", r.err);
        assert_eq!(r.json()["outcome"], "refused");
        assert_eq!(
            r.err,
            format!(
                "ferritectl: refused, not sent: MVS1's disruptive tasks are locked out \
                 (lockout_disruptive_tasks), and {} is one\n",
                args[0]
            )
        );
    }
    let ops: Vec<_> = se.seen().iter().filter_map(|s| s.operation).collect();
    assert_eq!(ops, ["getCpc", "getCpc"]);
    // Each CPC's setting is its own.
    let r = run(&se, &["load", "VM1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    // The CPC not read: the task is not sent.
    se.fault("getCpc", Fault::Drop);
    let r = run(&se, &["activate", "VM1", "--json"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert_eq!(r.json()["outcome"], "not-sent");
    assert!(
        r.err.starts_with(
            "ferritectl: not sent, nothing done: activate needs VM1's lockout, and its read \
             failed: "
        ),
        "{}",
        r.err
    );
    assert!(!se.seen().iter().any(|s| s.operation == Some("activate")));
}

/// The SE's own "unknown" (D240 Q4): a 502 of an order that answers when
/// done, and a job that failed with it, exit 4.
#[test]
fn the_se_says_the_outcome_is_unknown() {
    let se = two_cpcs();
    let unknown = || Problem {
        detail: Some("the connection to the CPC process ended".into()),
        ..Problem::new(ProblemType::OutcomeUnknown, 502)
    };
    se.fault("consoleOutput", Fault::Refuse(unknown()));
    let r = run(&se, &["console", "MVS1", "--json"]);
    assert_eq!(r.code, 4, "{}", r.err);
    let j = r.json();
    assert_eq!(
        (j["outcome"].as_str(), j["status"].as_u64()),
        (Some("unknown"), Some(502))
    );
    assert_eq!(
        r.err,
        "ferritectl: outcome unknown: 502 outcome-unknown: the connection to the CPC process \
         ended; whether it was done shows in the state once the SE has the CPC again \
         (ferritectl status)\n"
    );
    se.fault("load", Fault::FailJob(unknown()));
    let r = run(&se, &["load", "MVS1", "--json"]);
    assert_eq!(r.code, 4, "{}", r.err);
    let j = r.json();
    assert_eq!(j["outcome"], "unknown");
    assert_eq!(j["job_id"], "1");
    assert!(j["request_id"].is_string());
    assert_eq!(j["request_id"], j["result"]["request_id"]);
    assert!(
        r.err.starts_with(
            "ferritectl: outcome unknown: job 1 failed: outcome-unknown: the connection to the \
             CPC process ended; "
        ),
        "{}",
        r.err
    );
}

#[test]
fn not_sent_and_not_the_apis_answer() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let r = run_with(&["list", "--json"], Some(&format!("127.0.0.1:{port}")));
    assert_eq!(r.code, 3, "{}", r.err);
    assert_eq!(r.json()["outcome"], "not-sent");
    assert!(
        r.err.starts_with("ferritectl: not sent, nothing done: "),
        "{}",
        r.err
    );
    // A peer that answers 200 with something else.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = l.local_addr().unwrap().to_string();
    let peer = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut reader = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 2 {
            line.clear();
        }
        let mut s = s;
        s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
        )
        .unwrap();
        let _ = s.read(&mut [0; 1]);
    });
    let r = run_with(&["list"], Some(&address));
    assert_eq!(r.code, 5, "{}", r.err);
    assert!(
        r.err
            .starts_with("ferritectl: an answer not of the API (200)"),
        "{}",
        r.err
    );
    peer.join().unwrap();
    // A read of a file without the ETag the API gives it.
    let se = start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/configuration", "[cpc]\n"),
    )
    .unwrap();
    se.fault("getConfiguration", Fault::WithoutEtag);
    let r = run(&se, &["config", "MVS1"]);
    assert_eq!((r.code, r.out.as_str()), (5, ""), "{}", r.err);
    assert!(
        r.err.contains("getConfiguration without its ETag"),
        "{}",
        r.err
    );
}

#[test]
fn usage_errors_exit_2_and_help_0() {
    let r = run_with(&["lis"], None);
    assert_eq!(r.code, 2);
    assert_eq!(
        r.err,
        "ferritectl: unknown command \"lis\"; ferritectl --help lists the commands\n"
    );
    let r = run_with(&["lockout", "--json"], None);
    assert_eq!(r.code, 2);
    assert_eq!(r.json()["outcome"], "usage");
    let r = run_with(&["--help"], None);
    assert_eq!(r.code, 0);
    let version = run_with(&["--version"], None).out;
    assert!(
        r.out.starts_with(&format!("{version}Usage: ferritectl")),
        "{}",
        r.out
    );
    // Alone it says its version, and what to ask for.
    let r = run_with(&[], None);
    assert_eq!((r.code, r.out.as_str()), (2, ""));
    assert_eq!(
        r.err,
        format!("{version}ferritectl: no command; ferritectl --help lists the commands\n")
    );
    // Its own build, no SE's (D251 Q7).
    for option in ["--version", "-V"] {
        let r = run_with(&[option], None);
        assert_eq!((r.code, r.err.as_str()), (0, ""));
        let start = format!("ferritectl {} (", env!("CARGO_PKG_VERSION"));
        assert!(r.out.starts_with(&start), "{}", r.out);
        assert_eq!(r.out.split(", ").count(), 3, "{}", r.out);
        assert!(r.out.ends_with(")\n"), "{}", r.out);
    }
}

#[test]
fn the_consoles_last_lines() {
    let se = two_cpcs();
    {
        let mut w = se.world();
        for n in 1..=30 {
            w.line("MVS1", "009", &format!("LINE {n:02}"));
        }
    }
    let r = run(&se, &["console", "MVS1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let lines: Vec<&str> = r.out.lines().collect();
    assert_eq!(lines.len(), 20);
    assert_eq!((lines[0], lines[19]), ("LINE 11", "LINE 30"));
    let r = run(&se, &["console", "MVS1", "009", "--lines", "2", "--plain"]);
    assert_eq!(
        r.out,
        "29\t2026-12-14T12:00:00Z\t009\tLINE 29\n30\t2026-12-14T12:00:00Z\t009\tLINE 30\n"
    );
    let r = run(
        &se,
        &["console", "MVS1", "--since", "27", "--lines", "0", "--json"],
    );
    let j = r.json();
    assert_eq!(j["result"].as_array().unwrap().len(), 3);
    let r = run(&se, &["console", "MVS1", "01F"]);
    assert_eq!(r.code, 1);
    // Of several consoles the integrated one (D251 Q7); none of them the
    // integrated one: which is not clear.
    {
        let mut w = se.world();
        let first = w.consoles.iter().position(|c| c.cpc == "MVS1").unwrap();
        let mut other = w.consoles[first].clone();
        other.console.device = DeviceNumber("00C".into());
        other.console.backend = ConsoleBackend::Telnet;
        other.lines.clear();
        w.consoles.insert(first, other);
    }
    let r = run(&se, &["console", "MVS1", "--lines", "1"]);
    assert_eq!((r.code, r.out.as_str()), (0, "LINE 30\n"), "{}", r.err);
    let backend = ConsoleBackend::Telnet;
    let mut w = se.world();
    w.console("MVS1", "009").unwrap().console.backend = backend;
    drop(w);
    let r = run(&se, &["console", "MVS1"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("MVS1 has consoles 00C, 009"), "{}", r.err);
}

#[test]
fn the_se_from_ferrite_se() {
    let se = two_cpcs();
    let r = run_with(&["list", "--plain"], Some(se.address()));
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.out.lines().count(), 2);
}

/// The bodies of the requests of `operation` the fake SE read, as JSON
/// (`null` for none).
fn bodies(se: &FakeSe, operation: &str) -> Vec<Value> {
    se.seen()
        .iter()
        .filter(|s| s.operation == Some(operation))
        .map(|s| serde_json::from_slice(&s.body).unwrap_or(Value::Null))
        .collect()
}

/// A device of the fake SE's IOCDS.
fn device(number: &str, kind: &str) -> Device {
    serde_json::from_value(serde_json::json!({
        "number": number, "type": kind, "attached": true, "ready": true,
    }))
    .unwrap()
}

/// `do` sends each command of step 1a as the operation that names it
/// (D246 Q4): a CPU only where the command names one, the console's line
/// at the integrated console, a mount's options as the medium's members,
/// a load, a script and quit as jobs.
#[test]
fn do_sends_each_command_as_its_operation() {
    let se = start(
        World::default()
            .with_cpc("MVS1", 2)
            .with_device("MVS1", device("00C", "2540R"))
            .with_device("MVS1", device("480", "3420"))
            .with_device("MVS1", device("190", "3350")),
    )
    .unwrap();
    let ok = |args: &[&str]| {
        let mut all = vec!["do", "MVS1"];
        all.extend(args);
        let r = run(&se, &all);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{args:?}");
        r
    };
    let r = ok(&["start", "1", "--plain"]);
    assert_eq!(
        r.out,
        "image\tMVS1\tMVS1\tnot-operating\ts370\t-\t-\n\
         cpu\tMVS1\tMVS1\t0\tstopped\t-\t-\t-\n\
         cpu\tMVS1\tMVS1\t1\toperating\t-\t-\t-\n"
    );
    assert_eq!(bodies(&se, "start"), [serde_json::json!({"cpu": 1})]);
    // Store status of a CPU that runs: the SE's refusal, exit 1.
    let r = run(&se, &["do", "MVS1", "store", "status", "cpu", "1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("wrong-state"), "{}", r.err);
    ok(&["stop"]);
    assert_eq!(bodies(&se, "stop"), [serde_json::json!({})]);
    ok(&["store", "status", "cpu", "1"]);
    ok(&["restart"]);
    assert_eq!(bodies(&se, "restart"), [serde_json::json!({})]);
    ok(&["interrupt", "1"]);
    assert_eq!(bodies(&se, "interrupt"), [serde_json::json!({"cpu": 1})]);
    let r = ok(&["checkstop", "1"]);
    assert!(r.out.contains("1    check-stop"), "{}", r.out);
    let r = ok(&["status", "1", "--plain"]);
    assert_eq!(
        r.out,
        "image\tMVS1\tMVS1\tnot-operating\ts370\t-\t-\n\
         cpu\tMVS1\tMVS1\t1\tcheck-stop\t-\t-\t-\n"
    );
    ok(&["reset", "clear"]);
    assert_eq!(bodies(&se, "reset"), [serde_json::json!({"type": "clear"})]);
    let r = ok(&["status", "--json"]);
    assert_eq!(r.json()["result"]["cpus"][1]["state"], "stopped");
    // The console's line and CANCEL, at the integrated console.
    ok(&["/D", "A,L"]);
    assert_eq!(
        bodies(&se, "consoleInput"),
        [serde_json::json!({"text": "D A,L"})]
    );
    ok(&["cancel"]);
    assert_eq!(bodies(&se, "consoleCancel").len(), 1);
    // A medium, and the device as the SE answers.
    let r = ok(&["mount", "00C", "decks/a.jcl", "binary", "noeof", "--plain"]);
    assert_eq!(r.out, "00C\t2540R\tdecks/a.jcl\tyes\n");
    assert_eq!(
        bodies(&se, "mount"),
        [serde_json::json!({"file": {"path": "decks/a.jcl"}, "binary": true, "eof": false})]
    );
    ok(&["mount", "480", "t.aws", "ro"]);
    ok(&["unmount", "480"]);
    assert!(se.world().devices[1].1.medium.is_none());
    ok(&["offload", "190"]);
    let r = run(&se, &["do", "MVS1", "offload", "191"]);
    assert_eq!(r.code, 1, "{}", r.err);
    // Load, script and quit: jobs, waited for.
    let r = ok(&["load", "mvs", "clear", "stop", "noscript", "--plain"]);
    assert!(r.out.contains("\tsucceeded\tload\t"), "{}", r.out);
    assert_eq!(
        bodies(&se, "load"),
        [serde_json::json!({"profile": "mvs", "type": "clear", "stop": true, "script": false})]
    );
    ok(&["script", "ipl.script"]);
    assert_eq!(
        bodies(&se, "runScript"),
        [serde_json::json!({"file": "ipl.script"})]
    );
    // CPU 0 runs since the load: quit is refused, quit force is not.
    let r = run(&se, &["do", "MVS1", "quit"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("system-operating"), "{}", r.err);
    ok(&["quit", "force"]);
    let r = run(&se, &["status", "MVS1", "--plain"]);
    assert!(r.out.starts_with("cpc\tMVS1\tno-power\t"), "{}", r.out);
}

/// What `do` refuses is a usage error with nothing sent (D246): no
/// operation of the SE API, a line the grammar refuses,
/// a fault the drive would refuse for its words.
#[test]
fn do_refuses_with_nothing_sent() {
    let se = two_cpcs();
    for (args, why) in [
        (
            &["do", "MVS1", "help", "frobnicate"][..],
            "\"frobnicate\" is no command",
        ),
        (
            &["do", "MVS1", "sh", "ls"],
            "sh is not an operation of the SE API",
        ),
        (&["do", "MVS1", "start", "1", "2"], "unknown command"),
        (&["do", "MVS1", "start", "10"], "not a CPU address"),
        (&["do", "MVS1", "frobnicate"], "unknown command"),
        (
            &["do", "MVS1", "fault", "190", "0", "0", "1", "data", "check"],
            "\"check\" is no kind",
        ),
        (
            &["do", "MVS1", "mount", "00C", "a.jcl", "RO"],
            "unknown option",
        ),
        (&["do", "MVS1"], "usage: ferritectl do [<cpc>] <command>"),
        (
            &["do", "MVS1", "stop", "--clear"],
            "--clear is not an option of do",
        ),
    ] {
        let r = run(&se, args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(r.err.contains(why), "{args:?}: {}", r.err);
    }
    assert!(se.seen().is_empty(), "{:?}", se.seen());
}

/// `do help` shows the console's help and sends nothing, without a CPC or
/// an SE too.
#[test]
fn do_help_needs_no_se() {
    let se = two_cpcs();
    let one = run(&se, &["do", "help", "dr"]);
    assert_eq!((one.code, one.err.as_str()), (0, ""));
    assert!(
        one.out
            .starts_with("display storage absolute|real|virtual ADDR")
    );
    assert!(one.out.contains("dr 412ac.20"), "{}", one.out);
    for args in [
        &["do", "MVS1", "help", "dr"][..],
        &["do", "NOSUCH", "h", "display", "storage", "--plain"],
    ] {
        let r = run(&se, args);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{args:?}");
        assert_eq!(r.out, one.out, "{args:?}");
    }
    let json = run(&se, &["do", "help", "dr", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&json.out).unwrap();
    assert_eq!(value["result"].as_str(), Some(one.out.trim_end()));
    let list = run(&se, &["do", "help"]);
    assert!(list.out.contains("\nquit [force] "), "{}", list.out);
    assert!(se.seen().is_empty(), "{:?}", se.seen());
}

/// The lockout holds `do`'s disruptive tasks, and a start or a stop that
/// names a CPU is none (D240 Q1).
#[test]
fn the_lockout_holds_do() {
    let se = two_cpcs();
    se.world().cpcs[0].lockout_disruptive_tasks = Some(true);
    for line in [
        &["stop"][..],
        &["restart", "1"],
        &["reset", "normal"],
        &["quit"],
    ] {
        let mut args = vec!["do", "MVS1"];
        args.extend(line);
        let r = run(&se, &args);
        assert_eq!(r.code, 1, "{line:?}: {}", r.err);
        assert!(r.err.contains("locked out"), "{}", r.err);
    }
    let r = run(&se, &["do", "MVS1", "stop", "1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run(&se, &["do", "MVS1", "/D", "T"]);
    assert_eq!(r.code, 0, "{}", r.err);
}

/// One rule for every command that waits for a job (D247 step 7): one that
/// succeeded with an error among its messages is exit code 1. What the
/// command writes of the job is written all the same.
#[test]
fn an_error_message_of_the_job_ends_each_command_not_done() {
    let se = two_cpcs();
    se.world().job_messages = vec![Message {
        id: "FE0819E".into(),
        severity: Severity::Error,
        text: "a base is not the one recorded".into(),
        time: None,
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }];
    let r = run(&se, &["do", "MVS1", "load", "--json"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(r.json()["outcome"], "failed");
    let dir = scratch("job-error");
    se.world().files.insert(
        "MVS1/iocds/A0/source".into(),
        "         ID    MSG1='GOOD'\n".into(),
    );
    for command in [
        &["activate", "MVS1"][..],
        &["load", "MVS1"],
        &["do", "MVS1", "load"],
        &["do", "MVS1", "dump", "core"],
        &["iocds", "MVS1", "build", "A0"],
        &["iocds", "MVS1", "build", "A0", "--check"],
        &["dasd", "MVS1", "init", "cpc/new.cckd", "3350"],
        &["dasd", "MVS1", "check", "cpc/new.cckd"],
        &["dasd", "MVS1", "copy", "cpc/new.cckd", "cpc/copy.cckd"],
        &["por", "MVS1", "--force"],
        &["deactivate", "MVS1", "--force"],
        &["power-on", "MVS1"],
    ] {
        let r = run_at(&se, command, &dir);
        assert_eq!(r.code, 1, "{command:?}: {}", r.err);
        assert!(
            r.err.contains("succeeded with FE0819E a base"),
            "{command:?}: {}",
            r.err
        );
    }
    assert!(dir.join("core.txt").is_file());
}

/// A power-on reset with an IOCDS older than its source is done, and the
/// user is told (FE0813W): on standard error, so that what a script reads
/// is as before. The other warnings of the job stay in it.
#[test]
fn an_iocds_older_than_its_source_is_told() {
    let se = two_cpcs();
    let warning = |id: &str, text: &str| Message {
        id: id.into(),
        severity: Severity::Warning,
        text: text.into(),
        time: None,
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    };
    se.world().job_messages = vec![
        warning("FE0813W", "IOCDS A0: A0.iocp has changed"),
        warning("FE0104W", "device 150: no volume"),
    ];
    for command in [&["activate", "MVS1"][..], &["por", "MVS1", "--force"]] {
        let r = run(&se, command);
        assert_eq!(r.code, 0, "{command:?}: {}", r.err);
        assert_eq!(r.err, "ferritectl: FE0813W IOCDS A0: A0.iocp has changed\n");
        assert_eq!(r.out.lines().count(), 1, "{}", r.out);
        let r = run(&se, &[command, &["--plain"]].concat());
        assert_eq!(r.code, 0, "{command:?}: {}", r.err);
        assert_eq!(r.err, "ferritectl: FE0813W IOCDS A0: A0.iocp has changed\n");
        assert_eq!(r.out.lines().count(), 1, "{}", r.out);
        let r = run(&se, &[command, &["--json"]].concat());
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{command:?}");
        assert_eq!(r.json()["result"]["messages"][0]["id"], "FE0813W");
        assert!(r.json().get("error").is_none(), "{}", r.out);
    }
}

/// An activation whose load waits for a client: where to connect is told
/// once while ferritectl waits for the job, and at the end of a cancelled
/// one why it no longer waits.
#[test]
fn a_load_that_waits_for_a_client_is_told() {
    let se = two_cpcs();
    se.world().job_time = Duration::from_secs(30);
    let info = |id: &str, text: &str| Message {
        id: id.into(),
        severity: Severity::Info,
        text: text.into(),
        time: None,
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    };
    let r = std::thread::scope(|s| {
        let waits = s.spawn(|| run(&se, &["activate", "MVS1"]));
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while se.world().jobs.is_empty() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        se.world().jobs[0].messages = Some(vec![info("FE0241I", "the load waits")]);
        // Time for several looks at the job.
        std::thread::sleep(Duration::from_millis(1000));
        {
            let mut world = se.world();
            let job = &mut world.jobs[0];
            job.state = ferrite_se_api::JobState::Cancelled;
            let all = job.messages.as_mut().unwrap();
            all.push(info("FE0242I", "its job was cancelled"));
        }
        waits.join().unwrap()
    });
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(
        r.err,
        "ferritectl: job 1: FE0241I the load waits\n\
         ferritectl: job 1 cancelled: FE0242I its job was cancelled\n"
    );
}

#[test]
fn load_from_an_address() {
    let se = two_cpcs();
    let r = run(&se, &["load", "MVS1", "--address", "0190"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        bodies(&se, "load"),
        [serde_json::json!({"address": "0190"})]
    );
    for bad in ["19", "xyz", "12345"] {
        let r = run(&se, &["load", "MVS1", "--address", bad]);
        assert_eq!(r.code, 2, "{bad}: {}", r.err);
        assert!(
            r.err.contains("--address takes a device number"),
            "{}",
            r.err
        );
    }
}

/// A fresh `$FERRITE_HOME` for a test, with ferritectl's configuration
/// directory in `config/ferritectl/` ([`places`]).
fn home(name: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("ferritectl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("config/ferritectl")).unwrap();
    home
}

/// The text of ferritectl's `cpcs.toml` in `home`.
fn inventory(home: &Path, text: &str) {
    std::fs::write(home.join("config/ferritectl/cpcs.toml"), text).unwrap();
}

/// A fake SE as one of this user that runs on this host (D251 M2): its
/// lock, its address and its record, and its token in the CPC directory.
struct Local {
    lock: std::fs::File,
    directory: PathBuf,
}

impl Local {
    /// `se` as the SE of the CPC `name` in `directory`, recorded in `home`.
    fn new(home: &Path, se: &FakeSe, name: &str, directory: &str) -> Self {
        std::fs::create_dir_all(home.join(directory)).unwrap();
        let directory = std::fs::canonicalize(home.join(directory)).unwrap();
        let lock = record::open_lock(&directory).unwrap();
        lock.try_lock().unwrap();
        let address = se.address().parse().unwrap();
        record::write_address(&directory, address).unwrap();
        let state = |_: &str| Some(home.join("state").into_os_string());
        Record::of_this_process(name, &directory, address, "0")
            .unwrap()
            .write(&ferrite_se_api::places::run(state).unwrap())
            .unwrap();
        let local = Self { lock, directory };
        let file = local.token_file(home);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, format!("{TOKEN}\n")).unwrap();
        local
    }

    /// The file of its token, as `ferritectl` run with [`places`] has it.
    fn token_file(&self, home: &Path) -> PathBuf {
        let file = ferrite_se_api::token::file(&self.directory).unwrap();
        if cfg!(windows) {
            home.join("state/Ferrite/tokens")
                .join(file.file_name().unwrap())
        } else {
            file
        }
    }
}

/// The SE of a CPC by its entry in `cpcs.toml` (D246 Q3), only where
/// neither `--se` nor `FERRITE_SE` names one; an SE not reached names where
/// its address came from.
#[test]
fn the_se_from_cpcs_toml() {
    let mvs = start(World::default().with_cpc("MVS1", 1)).unwrap();
    let vm = start(World::default().with_cpc("VM1", 1)).unwrap();
    let h = home("inventory");
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    std::fs::write(h.join("config/ferritectl/se.token"), format!("{TOKEN}\n")).unwrap();
    inventory(
        &h,
        &format!(
            "[[cpc]]\nname = \"MVS1\"\nse = \"{}\"\ntoken_file = \"se.token\"\n\n\
             [[cpc]]\nname = \"GONE\"\nse = \"127.0.0.1:{closed}\"\n",
            mvs.address()
        ),
    );
    let r = run_in(&["status", "MVS1", "--plain"], None, &h);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.starts_with("cpc\tMVS1\t"), "{}", r.out);
    // FERRITE_SE and --se come first: VM1's SE has no MVS1.
    let r = run_in(&["status", "MVS1"], Some(vm.address()), &h);
    assert_eq!(r.code, 1, "{}", r.err);
    let r = run_in(&["status", "MVS1", "--se", vm.address()], None, &h);
    assert_eq!(r.code, 1, "{}", r.err);
    // An SE not reached names where its address came from.
    let r = run_in(&["status", "GONE"], None, &h);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("is from GONE's entry in"), "{}", r.err);
    let r = run_in(&["status", "VM1"], Some(&format!("127.0.0.1:{closed}")), &h);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.ends_with("is from FERRITE_SE\n"), "{}", r.err);
    // A CPC that nothing names: not sent, and what makes it known.
    let r = run_in(&["status", "VM1"], None, &h);
    assert_eq!(r.code, 3, "{}", r.err);
    for part in [
        "no entry of VM1 in",
        "no SE of VM1 runs on this host",
        "ferrite se <directory>",
        "known: GONE, MVS1",
    ] {
        assert!(r.err.contains(part), "{part}: {}", r.err);
    }
    // A file that cannot be read: exit 2, but only where it is read.
    inventory(&h, "[[cpc]]\nname = 1\n");
    for args in [&["status", "MVS1"][..], &["jobs"]] {
        let r = run_in(args, None, &h);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(r.err.contains("cpcs.toml"), "{}", r.err);
    }
    let r = run_in(&["status", "MVS1", "--se", mvs.address()], None, &h);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run_in(&["jobs"], Some(mvs.address()), &h);
    assert_eq!(r.code, 0, "{}", r.err);
    let _ = std::fs::remove_dir_all(&h);
}

/// The token of an SE goes to that SE alone (D248 Q5, D251 Q1):
/// `--token-file` first; `FERRITE_SE_TOKEN` for an address typed; the file
/// an entry's `token_file` names, relative to the directory of `cpcs.toml`,
/// for that entry's SE, by its name or its address typed. A file written on
/// Windows, its line end `\r\n`, too.
#[test]
fn each_se_gets_its_own_token() {
    let mvs = start(World::default().with_cpc("MVS1", 1)).unwrap();
    let other = start(World::default().with_cpc("MVS1", 1)).unwrap();
    let h = home("token-file");
    inventory(
        &h,
        &format!(
            "[[cpc]]\nname = \"MVS1\"\nse = \"{}\"\ntoken_file = \"mvs1.token\"\n\n\
             [[cpc]]\nname = \"BARE\"\nse = \"{}\"\n",
            mvs.address(),
            other.address()
        ),
    );
    let bare = |args: &[&str], env_token: Option<&str>| spawn_with(args, None, env_token, &h, None);
    let typed = ["status", "MVS1", "--se", mvs.address()];
    let unauthenticated = |r: Run| {
        assert_eq!(r.code, 1, "{}", r.err);
        assert!(
            r.err.contains("refused: 401 unauthenticated")
                && r.err.contains("else the token_file of the SE's entry"),
            "{}",
            r.err
        );
    };
    // Not there: not sent, and which file.
    for args in [&["status", "MVS1"][..], &typed] {
        let r = bare(args, None);
        assert_eq!(r.code, 3, "{}", r.err);
        assert!(
            r.err.contains("not sent, nothing done: the SE's token: ")
                && r.err.contains("mvs1.token"),
            "{}",
            r.err
        );
    }
    for text in [format!("{TOKEN}\n"), format!("{TOKEN}\r\n")] {
        std::fs::write(h.join("config/ferritectl/mvs1.token"), &text).unwrap();
        let r = bare(&["status", "MVS1", "--plain"], None);
        assert_eq!(r.code, 0, "{text:?}: {}", r.err);
        assert!(r.out.starts_with("cpc\tMVS1\t"), "{}", r.out);
    }
    // An address typed that is the entry's takes its token, another none.
    let r = bare(&typed, None);
    assert_eq!(r.code, 0, "{}", r.err);
    unauthenticated(bare(&["status", "MVS1", "--se", other.address()], None));
    // FERRITE_SE_TOKEN goes to an address typed, before the entry's, and
    // not to an SE found by a CPC's name.
    unauthenticated(bare(&typed, Some(&"0".repeat(64))));
    let r = bare(&["status", "MVS1"], Some(&"0".repeat(64)));
    assert_eq!(r.code, 0, "{}", r.err);
    unauthenticated(bare(&["status", "BARE"], Some(TOKEN)));
    let r = bare(&typed, Some("secret"));
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("FERRITE_SE_TOKEN: not a token"), "{}", r.err);
    assert!(!r.err.contains("secret"), "{}", r.err);
    // --token-file comes before all of them; one that holds no token is a
    // usage error.
    let file = h.join("config/ferritectl/mvs1.token");
    let file = file.to_str().unwrap();
    let mut with_file = typed.to_vec();
    with_file.extend(["--token-file", file]);
    let r = bare(&with_file, Some(&"0".repeat(64)));
    assert_eq!(r.code, 0, "{}", r.err);
    let r = bare(
        &["status", "MVS1", "--token-file", "/nonexistent/se.token"],
        None,
    );
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains("--token-file /nonexistent/se.token: "),
        "{}",
        r.err
    );
    // A file that holds no token: not sent.
    std::fs::write(file, "secret\n").unwrap();
    let r = bare(&["status", "MVS1"], None);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("does not hold a token"), "{}", r.err);
    assert!(!r.err.contains("secret"), "{}", r.err);
    let _ = std::fs::remove_dir_all(&h);
}

/// An SE of this user that runs on this host is found by its record, with
/// the token of its CPC directory, and only while it runs at the address it
/// says (D251 Q1, Q4).
#[test]
fn a_local_se_by_its_record() {
    let vm = start(World::default().with_cpc("VM1", 1)).unwrap();
    let h = home("record");
    let bare = |args: &[&str]| spawn_with(args, None, None, &h, None);
    let r = bare(&["list"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("no CPC is known"), "{}", r.err);
    let local = Local::new(&h, &vm, "VM1", "vm1");
    let r = bare(&["do", "VM1", "status"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    // The only CPC known, for a command that reads and names none.
    for args in [
        &["status"][..],
        &["do", "status"],
        &["log"],
        &["jobs"],
        &["version"],
        &["host"],
        &["systems"],
    ] {
        let r = bare(args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        assert_eq!(r.err, "ferritectl: at VM1's SE, the only one known\n");
    }
    // Not for one that changes something, a command to the system among
    // them (D251 Q2).
    let seen = vm.seen().len();
    for args in [
        &["cancel", "1"][..],
        &["activate"],
        &["do", "stop"],
        &["do", "/D", "T"],
    ] {
        let r = bare(args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(
            r.err.contains("does not take the only one known, VM1"),
            "{}",
            r.err
        );
    }
    assert_eq!(vm.seen().len(), seen);
    // Its address typed, and its port of localhost, which may lead to
    // another program's listener of the other address family.
    let port = vm.address().rsplit_once(':').unwrap().1;
    for se in [vm.address(), &format!("localhost:{port}")] {
        let r = bare(&["status", "VM1", "--se", se]);
        assert_eq!(r.code, 0, "{se}: {}", r.err);
    }
    // An SE that listens on another of the host's addresses leaves
    // localhost to an `ssh -L`, whose SE does not get its token.
    record::write_address(
        &local.directory,
        format!("192.0.2.1:{port}").parse().unwrap(),
    )
    .unwrap();
    let r = bare(&["status", "VM1", "--se", &format!("localhost:{port}")]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("refused: 401"), "{}", r.err);
    record::write_address(&local.directory, vm.address().parse().unwrap()).unwrap();
    // The token's file gone: not sent, and which.
    let file = local.token_file(&h);
    std::fs::remove_file(&file).unwrap();
    let r = bare(&["status", "VM1"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("se.token"), "{}", r.err);
    std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
    // The SE listens elsewhere than its record says: it is found there,
    // and what has the port of the record gets nothing.
    let other = start(World::default().with_cpc("VM1", 1)).unwrap();
    let seen = vm.seen().len();
    record::write_address(&local.directory, other.address().parse().unwrap()).unwrap();
    let r = bare(&["status", "VM1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(!other.seen().is_empty());
    // It has not said where it listens.
    record::clear_address(&local.directory).unwrap();
    let r = bare(&["status", "VM1"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("says no address"), "{}", r.err);
    // The SE ended, its record left behind.
    drop(local.lock);
    let r = bare(&["status", "VM1"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(
        r.err.contains("no SE of VM1 runs on this host"),
        "{}",
        r.err
    );
    assert_eq!(vm.seen().len(), seen);
    let _ = std::fs::remove_dir_all(&h);
}

/// With an SE named, the CPC may be left out where the SE has one, and is
/// a check where it is given, for the SE's own commands too (D251 M5).
#[test]
fn a_cpc_left_out_with_an_se() {
    let one = start(World::default().with_cpc("MVS1", 1)).unwrap();
    for args in [
        &["status"][..],
        &["activate"],
        &["do", "stop"],
        &["do", "/D", "T"],
        &["lockout", "MVS1", "off"],
        &["job", "1"],
        &["job", "MVS1", "1"],
        &["jobs", "MVS1"],
        &["version", "MVS1"],
    ] {
        let r = run(&one, args);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{args:?}");
    }
    assert_eq!(sent(&one, "stop").len(), 1);
    // The SE has no such CPC: its job of that number is not cancelled.
    for args in [&["cancel", "VM1", "1"][..], &["host", "VM1"]] {
        let r = run(&one, args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.err);
        assert!(r.err.contains("has no CPC VM1 (it has MVS1)"), "{}", r.err);
    }
    assert!(sent(&one, "cancelJob").is_empty());
    assert!(sent(&one, "getHost").is_empty());
    let r = run(&one, &["do", "VM1", "stop"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(sent(&one, "stop").len(), 1);
    // A line that can be read both ways is the whole command, unless the
    // SE has a CPC of that name.
    let r = run(&one, &["do", "store", "status"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(sent(&one, "storeStatus").len(), 1);
    let store = World::default().with_cpc("MVS1", 1).with_cpc("store", 1);
    let store = start(store).unwrap();
    let r = run(&store, &["do", "store", "status"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("image store: "), "{}", r.out);
    assert!(sent(&store, "storeStatus").is_empty());
    // So with a short form, and a CPC of its name.
    for (words, id) in [
        (&["do", "s"][..], "start"),
        (&["do", "dp"], "displayRegisters"),
        (&["do", "da", "0.10"], "displayStorage"),
        (&["do", "s", "c"], "start"),
    ] {
        let se = start(World::default().with_cpc("MVS1", 13)).unwrap();
        let r = run(&se, words);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{words:?}");
        assert_eq!(sent(&se, id).len(), 1, "{words:?}");
    }
    for (name, words, id) in [
        ("s", &["do", "s", "c"][..], "listCompares"),
        ("s", &["do", "s", "s"], "start"),
        ("s", &["do", "s", "status"], "getImage"),
        ("d", &["do", "d", "stop"], "stop"),
        ("d", &["do", "d", "dp"], "displayRegisters"),
    ] {
        let se = World::default().with_cpc("MVS1", 1).with_cpc(name, 1);
        let se = start(se).unwrap();
        let r = run(&se, words);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{words:?}");
        assert_eq!(sent(&se, id).len(), 1, "{words:?}");
    }
    let two = two_cpcs();
    let r = run(&two, &["do", "store", "status"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("has several: MVS1, VM1"), "{}", r.err);
    let r = run(&two, &["activate"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("has several: MVS1, VM1"), "{}", r.err);
    let r = run(&start(World::default()).unwrap(), &["status"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("has no CPC"), "{}", r.err);
    // The question which CPC, lost: nothing was done.
    one.fault("listCpcs", Fault::Drop);
    let r = run(&one, &["do", "stop"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(
        r.err.contains("the read of the SE's CPCs failed"),
        "{}",
        r.err
    );
    assert_eq!(sent(&one, "stop").len(), 1);
}

/// `list` without an SE: each CPC known by the state its own SE gives, and
/// one whose SE does not answer or has it not, with why (D251 Q2).
#[test]
fn list_of_the_cpcs_known() {
    let vm = start(World::default().with_cpc("VM1", 1)).unwrap();
    let mvs = two_cpcs();
    let h = home("list");
    let _local = Local::new(&h, &vm, "VM1", "vm1");
    std::fs::create_dir_all(h.join("config/ferritectl")).unwrap();
    std::fs::write(h.join("config/ferritectl/t"), format!("{TOKEN}\n")).unwrap();
    let entry = |name: &str, cpc: &str, se: &str| {
        format!(
            "[[cpc]]\nname = \"{name}\"\ncpc_name = \"{cpc}\"\nse = \"{se}\"\ntoken_file = \"t\"\n"
        )
    };
    let gone = "127.0.0.1:1";
    let text = [
        entry("lab", "MVS1", mvs.address()),
        entry("OLD", "MVS9", mvs.address()),
        entry("OFF", "OFF", gone),
    ]
    .concat();
    inventory(&h, &text);
    let bare = |args: &[&str]| spawn_with(args, None, None, &h, None);
    let r = bare(&["list", "--plain"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        format!(
            "lab\tnot-operating\t-\t0\t{mvs}\nOFF\t-\t-\t-\t{gone}\nOLD\t-\t-\t-\t{mvs}\n\
             VM1\tnot-operating\t-\t0\t{vm}\n",
            mvs = mvs.address(),
            vm = vm.address()
        )
    );
    let said: Vec<&str> = r.err.lines().collect();
    assert_eq!(said.len(), 2, "{}", r.err);
    assert!(said[0].starts_with("ferritectl: OFF: "), "{}", r.err);
    assert!(
        said[0].contains("; the SE 127.0.0.1:1 is from OFF's entry in "),
        "{}",
        r.err
    );
    assert_eq!(said[1], "ferritectl: OLD: its SE has no CPC MVS9");
    let v = bare(&["list", "--json"]).json();
    let v = v["result"].as_array().unwrap();
    assert!(v[1]["error"].is_string(), "{v:?}");
    assert_eq!(v[0]["name"], "lab");
    assert_eq!(v[0]["cpc_name"], "MVS1");
    assert_eq!(v[0]["se"], mvs.address());
    assert_eq!(v[0]["state"], "not-operating");
    assert_eq!(v[3].get("cpc_name"), None);
    // The token of one SE is not shown to several.
    let file = h.join("config/ferritectl/t");
    let r = bare(&["list", "--token-file", file.to_str().unwrap()]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("the token of one SE"), "{}", r.err);
    let _ = std::fs::remove_dir_all(&h);
    // No SE reached at all, as a script sees by the exit code.
    let h = home("list-none");
    std::fs::write(h.join("config/ferritectl/t"), format!("{TOKEN}\n")).unwrap();
    inventory(&h, &entry("OFF", "OFF", gone));
    let r = spawn_with(&["list", "--plain"], None, None, &h, None);
    assert_eq!(r.code, 3, "{}", r.err);
    assert_eq!(r.out, format!("OFF\t-\t-\t-\t{gone}\n"));
    let _ = std::fs::remove_dir_all(&h);
}

/// A CPC's name is found in any case, and two that differ in no more than
/// that are refused, as two SEs of one name are.
#[test]
fn a_cpcs_name_in_any_case() {
    let vm = start(World::default().with_cpc("VM1", 1)).unwrap();
    let mvs = start(World::default().with_cpc("MVS1", 1)).unwrap();
    let h = home("any-case");
    let bare = |args: &[&str]| spawn_with(args, None, None, &h, None);
    let _local = Local::new(&h, &vm, "VM1", "vm1");
    std::fs::write(h.join("config/ferritectl/t"), format!("{TOKEN}\n")).unwrap();
    let entry = |name: &str, cpc: &str, se: &FakeSe| {
        format!(
            "[[cpc]]\nname = \"{name}\"\ncpc_name = \"{cpc}\"\nse = \"{}\"\ntoken_file = \"t\"\n",
            se.address()
        )
    };
    inventory(&h, &entry("Far", "MVS1", &mvs));
    for (typed, its) in [("vm1", "VM1"), ("FAR", "MVS1")] {
        let r = bare(&["status", typed, "--plain"]);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{typed}");
        assert!(r.out.starts_with(&format!("cpc\t{its}\t")), "{}", r.out);
    }
    // The alias beside the CPC's own name.
    let r = bare(&["status", "far"]);
    assert!(r.out.contains("known as  "), "{}", r.out);
    assert!(r.out.lines().any(|l| l.ends_with(" Far")), "{}", r.out);
    assert!(!bare(&["status", "vm1"]).out.contains("known as"));
    // An entry and a record of one SE: once, by the entry's name.
    inventory(&h, &entry("vm1", "vm1", &vm));
    let r = bare(&["list", "--plain"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("vm1\tnot-operating\t"), "{}", r.out);
    assert_eq!(r.out.lines().count(), 1, "{}", r.out);
    // Two in the file, and two that run here.
    inventory(
        &h,
        &[entry("lab", "VM1", &vm), entry("LAB", "MVS1", &mvs)].concat(),
    );
    let r = bare(&["status", "lab"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains("CPC LAB is listed twice, as lab too"),
        "{}",
        r.err
    );
    inventory(&h, "");
    let _other = Local::new(&h, &mvs, "vm1", "other");
    let r = bare(&["status", "VM1"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains(vm.address()) && r.err.contains(mvs.address()),
        "{}",
        r.err
    );
    let _ = std::fs::remove_dir_all(&h);
}

/// With the SE named, its CPC in any case too, as the SE finds it (D251):
/// also where `ferritectl` compares the name itself, with the SE's list and
/// with its events, which have the name as the CPC has it.
#[cfg(unix)]
#[test]
fn a_named_ses_cpc_in_any_case() {
    let se = two_cpcs();
    let r = run(&se, &["status", "mvs1", "--plain"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("cpc\tMVS1\t"), "{}", r.out);
    // By the SE's list first.
    let r = run(&se, &["host", "mvs1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    // By the console's events.
    se.world().read("MVS1", "009");
    let r = run(&se, &["do", "mvs1", "/D T", "--show"]);
    assert_eq!((r.code, r.err.as_str(), r.out.as_str()), (0, "", "D T\n"));
    let s = Streaming::start(se.address(), &["console", "mvs1", "--follow"]);
    assert_eq!(s.line(), "D T");
    se.world().line("MVS1", "009", "NEXT");
    assert_eq!(s.line(), "NEXT");
    assert_eq!(s.end(true).code, 0);
    let s = Streaming::start(se.address(), &["events", "mvs1", "--plain"]);
    let shown = loop {
        se.world().status("VM1");
        se.world().status("MVS1");
        if let Ok(line) = s.lines.recv_timeout(Duration::from_millis(100)) {
            break line;
        }
    };
    assert!(shown.contains("\tstatus\tMVS1\t"), "{shown}");
    assert_eq!(s.end(true).code, 0);
    // A word that can be the command's too is a CPC only as written.
    let se = start(World::default().with_cpc("STORE", 1)).unwrap();
    let r = run(&se, &["do", "store", "status"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(sent(&se, "storeStatus").len(), 1);
    let r = run(&se, &["do", "STORE", "status"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(sent(&se, "storeStatus").len(), 1);
}

/// A CPC of the user's whose SE does not run, by the record it left or its
/// directory in `$FERRITE_HOME/cpcs/`: the command that starts it, and no
/// file that the user never made.
#[test]
fn an_se_that_does_not_run() {
    let vm = start(World::default().with_cpc("VM1", 1)).unwrap();
    let h = home("stopped");
    let status = |name: &str| {
        let r = spawn_with(&["status", name], None, None, &h, None);
        assert_eq!(r.code, 3, "{}", r.err);
        assert!(!r.err.contains("cpcs.toml"), "{}", r.err);
        r.err
    };
    let start_it = |name: &str, dir: &Path| {
        format!(
            "ferritectl: not sent, nothing done: {name}'s SE does not run; start it with `ferrite \
             se {}`\n",
            dir.display()
        )
    };
    let dir = h.join("cpcs").join("MYCPC");
    std::fs::create_dir_all(&dir).unwrap();
    // A directory that is no CPC's.
    assert!(status("MYCPC").contains("no SE of MYCPC runs on this host"));
    std::fs::write(dir.join("cpc.toml"), "").unwrap();
    assert_eq!(status("mycpc"), start_it("MYCPC", &dir));
    let local = Local::new(&h, &vm, "VM1", "elsewhere");
    std::fs::write(local.directory.join("cpc.toml"), "").unwrap();
    drop(local.lock);
    assert_eq!(status("VM1"), start_it("VM1", &local.directory));
    std::fs::remove_file(local.directory.join("cpc.toml")).unwrap();
    assert!(status("VM1").contains("no SE of VM1 runs on this host"));
    let _ = std::fs::remove_dir_all(&h);
}

/// `login` keeps the token of an SE and an entry for its CPC, by its own
/// name or an alias, and renews a token; `logout` removes both, and the
/// user's own entries and comments stay (D251 M1, Q3).
#[test]
fn login_and_logout() {
    let world = |instance: &str| {
        let mut w = World::default().with_cpc("MVS1", 1);
        w.instance = instance.into();
        w
    };
    let mvs = start(world("one")).unwrap();
    let other = start(world("two")).unwrap();
    let h = home("login");
    let config = h.join("config").join("ferritectl");
    #[cfg(unix)]
    let mode = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    };
    #[cfg(unix)]
    let before = mode(&config);
    let own = "# Mine.\n[[cpc]]\nname = \"OWN\"\nse = \"127.0.0.1:1\"\n";
    inventory(&h, own);
    let text = || std::fs::read_to_string(config.join("cpcs.toml")).unwrap();
    let bare = |args: &[&str]| spawn_with(args, None, None, &h, None);
    let file = h.join("handed-on");
    std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
    let file = file.to_str().unwrap();
    let login = |more: &[&str]| {
        let mut args = vec!["login", "--token-file", file];
        args.extend(more);
        bare(&args)
    };
    let fails = |r: Run, code: i32, why: &str| {
        assert_eq!(r.code, code, "{}", r.err);
        assert!(r.err.contains(why), "{why}: {}", r.err);
    };

    // No terminal to ask on; the variable's token is for --se and
    // FERRITE_SE alone.
    let r = spawn_with(&["login", mvs.address()], None, Some(TOKEN), &h, None);
    fails(r, 2, "--token-file names a file");
    // Another SE's token, and a CPC the SE does not have: nothing is kept.
    std::fs::write(file, "0".repeat(64)).unwrap();
    fails(login(&[mvs.address()]), 1, "does not take this token");
    std::fs::write(file, format!("{TOKEN}\n")).unwrap();
    fails(
        login(&[mvs.address(), "VM1"]),
        1,
        "has no CPC VM1, but [\"MVS1\"]",
    );
    let r = login(&[mvs.address(), "--as", "../x"]);
    fails(r, 2, "--as \"../x\": a CPC's name is");
    assert_eq!(text(), own);
    assert_eq!(std::fs::read_dir(&config).unwrap().count(), 1);

    let r = login(&[mvs.address(), "--plain"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let kept = config.join("MVS1.token");
    assert_eq!(
        r.out,
        format!("MVS1\tMVS1\t{}\t{}\n", mvs.address(), kept.display())
    );
    let with_mvs1 = format!(
        "{own}\n[[cpc]]\nname = \"MVS1\"\nse = \"{}\"\ntoken_file = \"MVS1.token\"\nlogin = true\n",
        mvs.address()
    );
    assert_eq!(text(), with_mvs1);
    #[cfg(unix)]
    assert_eq!((mode(&kept), mode(&config)), (0o600, before));
    let r = bare(&["status", "MVS1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    // Again: the token is a new one, the entry stays.
    std::fs::write(&kept, "0".repeat(64)).unwrap();
    fails(
        bare(&["status", "MVS1"]),
        1,
        &format!(
            "refused: 401 unauthenticated: MVS1's token is no longer valid; `ferritectl login {}` \
             takes the new one\n",
            mvs.address()
        ),
    );
    let r = login(&[mvs.address(), "MVS1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("a new token"), "{}", r.out);
    assert_eq!(text(), with_mvs1);
    assert_eq!(bare(&["status", "MVS1"]).code, 0);
    let r = login(&[mvs.address(), "--as", "again"]);
    fails(r, 2, "is known as MVS1 already");

    // The same name at another address keeps no token, though that says it
    // is the same SE: what answers at either may say so.
    let same = start(world("one")).unwrap();
    std::fs::write(&kept, "0".repeat(64)).unwrap();
    let r = login(&[same.address()]);
    let first = format!("`ferritectl login {}` renews its token", mvs.address());
    fails(r, 2, &first);
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "0".repeat(64));
    assert_eq!(text(), with_mvs1);
    assert_eq!(login(&[mvs.address()]).code, 0);
    // A repository of the directory leaves the tokens out.
    let ignored = std::fs::read_to_string(config.join(".gitignore")).unwrap();
    assert_eq!(ignored, "*.token\n");

    // The same name at another SE needs an alias, by which the commands
    // then reach the CPC under its own name.
    fails(login(&[other.address()]), 2, "--as <alias>");
    // Without case: they are one file's name on some hosts.
    fails(login(&[other.address(), "--as", "mvs1"]), 2, "is known at");
    let r = login(&[other.address(), "--as", "lab"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(text().contains("name = \"lab\"\ncpc_name = \"MVS1\"\n"));
    let r = bare(&["status", "lab", "--plain"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("cpc\tMVS1\t"), "{}", r.out);
    let r = bare(&["do", "lab", "stop"]);
    assert_eq!(r.code, 0, "{}", r.err);

    // The user's own entries are not login's to change.
    fails(bare(&["logout", "OWN"]), 2, "is your own");
    fails(
        login(&[mvs.address(), "--as", "own"]),
        2,
        "is known as MVS1",
    );
    let r = bare(&["logout", "LAB"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(text(), with_mvs1);
    assert!(!config.join("lab.token").exists());
    assert_eq!(bare(&["logout", "MVS1"]).code, 0);
    assert_eq!(text(), own);
    assert!(!kept.exists());
    fails(bare(&["logout", "MVS1"]), 3, "MVS1 has no entry");
    // One at the same SE, with a token of the user's, or without one.
    inventory(
        &h,
        &own.replace("127.0.0.1:1", mvs.address())
            .replace("OWN", "MVS1"),
    );
    fails(login(&[mvs.address()]), 2, "is your own");
    // Nor are an entry that only looks like login's and its file, nor
    // such a file without an entry.
    let twin = with_mvs1.replace("login = true\n", "");
    inventory(&h, &twin);
    std::fs::write(&kept, "mine").unwrap();
    fails(login(&[mvs.address()]), 2, "is your own");
    fails(bare(&["logout", "MVS1"]), 2, "is your own");
    assert_eq!(text(), twin);
    inventory(&h, own);
    fails(login(&[mvs.address()]), 2, "does not write over it");
    assert_eq!(text(), own);
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "mine");
    std::fs::remove_file(&kept).unwrap();
    // A file whose form is not changed in place: no token is left.
    inventory(&h, "cpc = []\n");
    fails(
        login(&[mvs.address()]),
        2,
        "in a form that ferritectl does not change",
    );
    assert!(!kept.exists());
    // An SE of the user's own that runs here needs none.
    let _local = Local::new(&h, &mvs, "MVS1", "mvs1");
    fails(login(&[mvs.address()]), 2, "without a login");
    let _ = std::fs::remove_dir_all(&h);
    // The directory that login makes is the user's alone.
    #[cfg(unix)]
    {
        let h = home("login-new");
        std::fs::remove_dir(h.join("config/ferritectl")).unwrap();
        std::fs::write(h.join("t"), format!("{TOKEN}\n")).unwrap();
        let file = h.join("t");
        let args = [
            "login",
            mvs.address(),
            "mvs1",
            "--token-file",
            file.to_str().unwrap(),
        ];
        let r = spawn_with(&args, None, None, &h, None);
        assert_eq!((r.code, r.err.as_str()), (0, ""));
        assert!(r.out.starts_with("MVS1 at "), "{}", r.out);
        assert_eq!(mode(&h.join("config/ferritectl")), 0o700);
        let _ = std::fs::remove_dir_all(&h);
    }
}

/// A CPC's name at two SEs is refused, naming both; the same SE by its
/// entry and its record is one, as its instance tells (D251 Q1).
#[test]
fn a_name_at_two_ses_is_refused() {
    let instance = |name: &str| {
        let mut world = World::default().with_cpc("MVS1", 1);
        world.instance = name.into();
        start(world).unwrap()
    };
    let (here, there) = (instance("here"), instance("there"));
    let h = home("two-ses");
    let bare = |args: &[&str]| spawn_with(args, None, None, &h, None);
    let entry = |se: &str| inventory(&h, &format!("[[cpc]]\nname = \"MVS1\"\nse = \"{se}\"\n"));
    let _local = Local::new(&h, &here, "MVS1", "here");
    // The same address, and another that leads to the same SE.
    let port = here.address().rsplit_once(':').unwrap().1;
    for se in [here.address(), &format!("localhost:{port}")] {
        entry(se);
        let r = bare(&["status", "MVS1"]);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{se}");
    }
    entry(there.address());
    let r = bare(&["status", "MVS1"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains(here.address()) && r.err.contains(there.address()),
        "{}",
        r.err
    );
    let r = bare(&["status", "MVS1", "--se", here.address()]);
    assert_eq!(r.code, 0, "{}", r.err);
    // The entry's SE does not answer: not the other one instead.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    entry(&closed);
    let r = bare(&["status", "MVS1"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(
        r.err.contains("does not answer") && r.err.contains(here.address()),
        "{}",
        r.err
    );
    // Two that run here.
    inventory(&h, "");
    let _second = Local::new(&h, &there, "MVS1", "there");
    let r = bare(&["status", "MVS1"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains(here.address()) && r.err.contains(there.address()),
        "{}",
        r.err
    );
    let r = bare(&["status", "MVS1", "--se", there.address()]);
    assert_eq!(r.code, 0, "{}", r.err);
    let _ = std::fs::remove_dir_all(&h);
}

/// `do MVS1 <args>`, which must end done with nothing on stderr.
fn done(se: &FakeSe, args: &[&str]) -> Run {
    let mut all = vec!["do", "MVS1"];
    all.extend(args);
    let r = run(se, &all);
    assert_eq!((r.code, r.err.as_str()), (0, ""), "{args:?}");
    r
}

/// The registers (D246 step 1b): `display cpu` as `getCpu`, a set as
/// `displayRegisters`, and `alter` of registers as the whole set read
/// and put back (`alterRegisters`), refused with nothing altered where
/// the set has no such register; in the console's lines.
#[test]
fn do_shows_and_alters_the_registers() {
    let se = two_cpcs();
    {
        let mut w = se.world();
        let r = &mut w.machines[0].registers[1];
        r.gpr[3] = 0x1234_5678;
        r.psw = 0x070C_0000_0000_1000;
        r.prefix = 0x0000_3000;
    }
    let r = done(&se, &["display", "gpr", "cpu", "1", "--plain"]);
    assert_eq!(r.out.lines().count(), 16, "{}", r.out);
    assert!(r.out.contains("1\tgpr\t3\t12345678\n"), "{}", r.out);
    assert!(r.out.starts_with("1\tgpr\t0\t00000000\n"), "{}", r.out);
    let r = done(&se, &["display", "gpr", "cpu", "1"]);
    assert!(
        r.out
            .contains("GPR 0-3 00000000 00000000 00000000 12345678\n"),
        "{}",
        r.out
    );
    let r = done(&se, &["display", "psw", "cpu", "1"]);
    assert_eq!(r.out, "CPU 1 PSW 070C0000 00001000\n");
    let r = done(&se, &["display", "fpr", "--plain"]);
    assert_eq!(
        r.out,
        "0\tfpr\t0\t0000000000000000\n0\tfpr\t2\t0000000000000000\n\
         0\tfpr\t4\t0000000000000000\n0\tfpr\t6\t0000000000000000\n"
    );
    let r = done(&se, &["display", "cpu", "1"]);
    assert!(
        r.out
            .starts_with("CPU 1 stopped, PSW 070C0000 00001000, prefix 00003000\n"),
        "{}",
        r.out
    );
    assert!(
        r.out
            .ends_with("CPU timer 0000000000000000, clock comparator 0000000000000000\n"),
        "{}",
        r.out
    );
    let r = done(&se, &["display", "cpu", "1", "--json"]);
    assert_eq!(r.json()["result"]["gpr"][3], "12345678");
    let r = done(&se, &["display", "cpu", "--json"]);
    assert_eq!(r.json()["result"].as_array().map(Vec::len), Some(2));
    // An alter puts the whole set back, the others as they were.
    let r = done(
        &se,
        &["alter", "gpr", "2", "0000ABCD", "cpu", "1", "--plain"],
    );
    assert_eq!(r.out, "1\tgpr\t2\t0000ABCD\n");
    let mut values = vec![serde_json::json!("00000000"); 16];
    values[2] = "0000ABCD".into();
    values[3] = "12345678".into();
    assert_eq!(
        bodies(&se, "alterRegisters"),
        [serde_json::json!({"set": "gpr", "values": values})]
    );
    assert_eq!(se.world().machines[0].registers[1].gpr[2], 0xABCD);
    // A register the set does not have: nothing put.
    let r = run(
        &se,
        &["do", "MVS1", "alter", "fpr", "1", "0000000000000000"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err
            .contains("CPU 0 has no register 1 of the set (it has 0, 2, 4, 6), nothing altered"),
        "{}",
        r.err
    );
    assert_eq!(bodies(&se, "alterRegisters").len(), 1);
    // A CPU that runs: the SE's refusal.
    done(&se, &["start", "1"]);
    let r = run(
        &se,
        &["do", "MVS1", "alter", "gpr", "0", "00000001", "cpu", "1"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("not-stopped"), "{}", r.err);
}

/// Storage and its keys (D246 step 1b): `alter storage` as
/// `alterStorage`, `display storage` and `display key` as their reads,
/// with a line where storage ends before the length.
#[test]
fn do_shows_and_alters_storage() {
    let se = two_cpcs();
    let r = done(&se, &["alter", "storage", "absolute", "100", "C1C2C3"]);
    assert_eq!(r.out, "000100  3 bytes altered\n");
    assert_eq!(
        &se.world().machines[0].storage[0x100..0x104],
        b"\xC1\xC2\xC3\0"
    );
    assert_eq!(
        bodies(&se, "alterStorage"),
        [serde_json::json!({"space": "absolute", "address": "100", "data": "C1C2C3"})]
    );
    // The count is decimal with `--plain` too.
    let twelve = "0".repeat(24);
    let r = done(
        &se,
        &["alter", "storage", "absolute", "200", &twelve, "--plain"],
    );
    assert_eq!(r.out, "000200\t12\n");
    let r = done(
        &se,
        &["display", "storage", "absolute", "100", "20", "--plain"],
    );
    assert_eq!(
        r.out,
        "000100\tC1C2C300000000000000000000000000\n\
         000110\t00000000000000000000000000000000\n"
    );
    let r = done(&se, &["display", "storage", "absolute", "100", "10"]);
    assert!(r.out.starts_with("000100  C1C2C300 00000000"), "{}", r.out);
    assert!(r.out.ends_with("*ABC.............*\n"), "{}", r.out);
    let r = done(&se, &["display", "storage", "absolute", "FFF0", "20"]);
    assert!(r.out.ends_with("\n010000  beyond storage\n"), "{}", r.out);
    // Every CPU stopped, or nothing is stored.
    done(&se, &["start", "1"]);
    let r = run(
        &se,
        &["do", "MVS1", "alter", "storage", "absolute", "0", "FF"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("not-stopped"), "{}", r.err);
    assert_eq!(se.world().machines[0].storage[0], 0);
    se.world().machines[0].keys[1] = 0x36;
    let r = done(&se, &["display", "key", "800", "1000", "--plain"]);
    assert_eq!(r.out, "000800\t36\n001000\t00\n");
    let r = done(&se, &["display", "key", "800", "1"]);
    assert_eq!(
        r.out,
        "000800 key 3, fetch protection 0, reference 1, change 1\n"
    );
    // `alter key` as `alterKeys`; with CPU 1 started, refused.
    let r = run(&se, &["do", "MVS1", "ak", "800", "F8"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("not-stopped"), "{}", r.err);
    assert_eq!(se.world().machines[0].keys[1], 0x36);
    done(&se, &["stop", "1"]);
    let r = done(&se, &["ak", "900", "F8", "10"]);
    assert_eq!(
        r.out,
        "000800 key F, fetch protection 1, reference 0, change 0\n\
         001000 key 1, fetch protection 0, reference 0, change 0\n"
    );
    assert_eq!(
        bodies(&se, "alterKeys").last().unwrap(),
        &serde_json::json!({"address": "900", "block_size": 2048, "keys": ["F8", "10"]})
    );
    let r = done(&se, &["alter", "key", "800", "24", "--plain"]);
    assert_eq!(r.out, "000800\t24\n");
    let r = done(&se, &["display", "key", "FC00", "1000"]);
    assert!(r.out.ends_with("\n010000 beyond storage\n"), "{}", r.out);
}

/// The address compares, the rate control and the trace (D246 step 1b),
/// in the console's words.
#[test]
fn do_sets_compares_the_rate_and_shows_the_trace() {
    let se = two_cpcs();
    let r = done(&se, &["compare"]);
    assert_eq!(r.out, "no compare is set\n");
    let r = done(&se, &["compare", "instruction", "1000"]);
    assert_eq!(r.out, "compare 1: instruction 001000 logical, stop\n");
    let r = done(&se, &["compare", "io", "2000", "stop", "all", "cpu", "1"]);
    assert_eq!(r.out, "compare 2: io 002000 absolute, stop all, CPU 1\n");
    assert_eq!(
        bodies(&se, "setCompare")[1],
        serde_json::json!({
            "kind": "io", "address": "2000", "space": "absolute",
            "action": "stop-all", "cpu": 1,
        })
    );
    let r = done(&se, &["compare"]);
    assert_eq!(
        r.out,
        "compare 1: instruction 001000 logical, stop; 0 matches\n\
         compare 2: io 002000 absolute, stop all, CPU 1; 0 matches\n"
    );
    let r = done(&se, &["compare", "--plain"]);
    assert_eq!(
        r.out,
        "1\tinstruction\t1000\tlogical\tstop\t-\t0\n\
         2\tio\t2000\tabsolute\tstop-all\t1\t0\n"
    );
    let r = done(&se, &["compare", "off", "1"]);
    assert_eq!(r.out, "compare 1 ended\n");
    let r = run(&se, &["do", "MVS1", "compare", "off", "5"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("no compare 5 is set"), "{}", r.err);
    let r = done(&se, &["compare", "off", "all"]);
    assert_eq!(r.out, "every compare ended\n");
    assert!(se.world().machines[0].compares.is_empty());
    // The rate control, of a CPU or of each.
    let r = done(&se, &["rate", "step", "cpu", "1"]);
    assert_eq!(r.out, "rate control of CPU 1 at instruction step\n");
    assert_eq!(
        bodies(&se, "setRate"),
        [serde_json::json!({"rate": "step", "cpu": 1})]
    );
    let r = done(&se, &["status", "--json"]);
    let cpus = &r.json()["result"]["cpus"];
    assert_eq!(
        (&cpus[0]["rate"], &cpus[1]["rate"]),
        (&Value::Null, &"step".into())
    );
    let r = done(&se, &["rate", "process", "--plain"]);
    assert_eq!(r.out, "0\tprocess\tstopped\n1\tprocess\tstopped\n");
    let r = done(&se, &["rate", "process"]);
    assert_eq!(r.out, "rate control of every CPU at process\n");
    // The trace, its last entries, oldest first.
    let r = done(&se, &["display", "trace"]);
    assert_eq!(r.out, "the trace is empty\n");
    for (n, at) in [(1, "1000"), (2, "1004")] {
        let entry = serde_json::from_value(serde_json::json!({
            "sequence": n, "compare": 1, "cpu": 0, "kind": "instruction",
            "address": at, "psw": "070C000000001000",
        }))
        .unwrap();
        se.world().machines[0].trace.push(entry);
    }
    let r = done(&se, &["display", "trace", "1"]);
    assert_eq!(
        r.out,
        "2 compare 1 CPU 0 instruction 001004 PSW 070C0000 00001000\n"
    );
    let r = done(&se, &["display", "trace", "--plain"]);
    assert_eq!(
        r.out,
        "1\t1\tCPU 0\tinstruction\t1000\t070C000000001000\n\
         2\t1\tCPU 0\tinstruction\t1004\t070C000000001000\n"
    );
}

/// A fresh directory for a test's files.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferritectl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `dump FILE` (D246 step 1b): the SE takes the dump as a job, and `do`
/// writes its parts here as `ferrite run`'s `dump FILE` does, the trace
/// only where compares were set; it writes no file over another, and
/// does not send the dump then, nor with `--no-wait`.
#[test]
fn do_dumps_into_new_files_here() {
    let se = two_cpcs();
    let dir = scratch("dump");
    se.world().machines[0].storage[0x10] = 0xAB;
    let r = run_at(&se, &["do", "MVS1", "dump", "core"], &dir);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "dump-001 written to\n\
         core  65536 bytes (storage)\n\
         core.keys  32 bytes (keys)\n\
         core.txt  86 bytes (cpus)\n"
    );
    let storage = std::fs::read(dir.join("core")).unwrap();
    assert_eq!((storage.len(), storage[0x10]), (0x1_0000, 0xAB));
    assert_eq!(
        std::fs::read_to_string(dir.join("core.txt")).unwrap(),
        "CPU 0 PSW 0000000000000000 prefix 00000000\n\
         CPU 1 PSW 0000000000000000 prefix 00000000\n"
    );
    assert!(!dir.join("core.trace").exists());
    // A file there: nothing sent.
    for (args, why) in [
        (&["dump", "core"][..], "core exists"),
        (&["dump", "core2", "--no-wait"], "--no-wait is not for it"),
        (&["dump", "none/core"], "no directory none"),
    ] {
        let mut all = vec!["do", "MVS1"];
        all.extend(args);
        let r = run_at(&se, &all, &dir);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(r.err.contains(why), "{args:?}: {}", r.err);
    }
    std::fs::write(dir.join("other.keys"), "").unwrap();
    let r = run_at(&se, &["do", "MVS1", "dump", "other"], &dir);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("other.keys exists"), "{}", r.err);
    assert_eq!(bodies(&se, "dump").len(), 1);
    // With a compare set, the trace as well.
    done(&se, &["compare", "store", "10"]);
    let r = run_at(&se, &["do", "MVS1", "dump", "core2", "--json"], &dir);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.json()["dump"], "dump-002");
    assert!(dir.join("core2.trace").exists());
    // A part that fails after others were written: the files written
    // are named.
    se.fault("getDumpPart", Fault::Slow(Duration::ZERO));
    se.fault("getDumpPart", Fault::Slow(Duration::ZERO));
    se.fault(
        "getDumpPart",
        Fault::Refuse(Problem {
            detail: Some("the part is gone".into()),
            ..Problem::new(ProblemType::NotFound, 404)
        }),
    );
    let r = run_at(&se, &["do", "MVS1", "dump", "core3"], &dir);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.contains(
            "dump-003 taken; its part cpus not read, so core3 and core3.keys written, \
             core3.txt not: "
        ),
        "{}",
        r.err
    );
    assert!(dir.join("core3.keys").exists() && !dir.join("core3.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `do` goes to the CPC's one image, by the name `getCpc` gives it (D247
/// C1), and refuses a CPU the image does not have.
#[test]
fn do_goes_to_the_cpcs_one_image() {
    let se = two_cpcs();
    se.world().cpcs[0].images.as_mut().unwrap()[0].name = "PROD".into();
    let r = done(&se, &["status", "--plain"]);
    assert!(r.out.starts_with("image\tMVS1\tPROD\t"), "{}", r.out);
    done(&se, &["display", "psw"]);
    let targets: Vec<String> = se
        .seen()
        .iter()
        .filter(|s| s.operation == Some("displayRegisters"))
        .map(|s| s.head.target.clone())
        .collect();
    assert_eq!(
        targets,
        ["/api/v1/cpcs/MVS1/images/PROD/cpus/0/registers/psw"]
    );
    let r = run(&se, &["do", "MVS1", "status", "3"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.contains("the image PROD has no CPU 3 (it has 0, 1)"),
        "{}",
        r.err
    );
}

/// `load` without an image goes to the CPC's one image, by the name
/// `getCpc` gives it (D247 C1); an image named is the one taken.
#[test]
fn load_goes_to_the_cpcs_one_image() {
    let se = two_cpcs();
    se.world().cpcs[0].images.as_mut().unwrap()[0].name = "PROD".into();
    let r = run(&se, &["load", "MVS1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run(&se, &["load", "MVS1", "OTHER"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let targets: Vec<String> = se
        .seen()
        .iter()
        .filter(|s| s.operation == Some("load"))
        .map(|s| s.head.target.clone())
        .collect();
    assert_eq!(
        targets,
        [
            "/api/v1/cpcs/MVS1/images/PROD/load",
            "/api/v1/cpcs/MVS1/images/OTHER/load"
        ]
    );
}

/// `fault` (D246 step 1b-2): a disk's faults listed, set (new, and in
/// place of the one at its place and area) and cleared, as `listFaults`,
/// `setFault` and `clearFaults`, in the console's lines; the operands
/// read as the drive reads them, and a line the drive refuses for its
/// words refused with nothing sent, in its words.
#[test]
fn do_sets_lists_and_clears_a_disks_faults() {
    let se = start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_device("MVS1", device("190", "3350"))
            .with_device("MVS1", device("00C", "2540R")),
    )
    .unwrap();
    let fault = |args: &[&str]| {
        let mut all = vec!["fault"];
        all.extend(args);
        done(&se, &all).out
    };
    assert_eq!(fault(&["190"]), "device 190: faults: none\n");
    assert_eq!(
        fault(&["190", "10", "3", "1", "data", "correctable"]),
        "device 190: fault 10 3 1 data correctable at 0 pattern 80\n"
    );
    assert_eq!(
        fault(&["190", "10", "3", "1", "data", "permanent", "times", "2"]),
        "device 190: fault 10 3 1 data permanent times 2\n"
    );
    fault(&["190", "0", "0", "ha", "temporary"]);
    fault(&["190", "10", "3", "id", "a", "key", "permanent"]);
    // In the drive's order: by track, a record by its place before one
    // by its ID.
    assert_eq!(
        fault(&["190"]),
        "device 190: faults: 0 0 ha temporary; 10 3 1 data permanent times 2; \
         10 3 id 0A key permanent\n"
    );
    assert_eq!(
        fault(&["190", "--plain"]),
        "0 0\tha\ttemporary\t-\t-\t-\n\
         10 3 1\tdata\tpermanent\t2\t-\t-\n\
         10 3 id 0A\tkey\tpermanent\t-\t-\t-\n"
    );
    // Sent as the API's members: `at` and `pattern` of a correctable
    // fault only, a record by its place or its ID.
    let sent = bodies(&se, "setFault");
    assert_eq!(
        sent[0],
        serde_json::json!({
            "place": { "track": { "cylinder": 10, "head": 3, "record": { "place": 1 } } },
            "area": "data", "kind": "correctable", "at": 0, "pattern": "80",
        })
    );
    assert_eq!(
        sent[1],
        serde_json::json!({
            "place": { "track": { "cylinder": 10, "head": 3, "record": { "place": 1 } } },
            "area": "data", "kind": "permanent", "times": 2,
        })
    );
    assert_eq!(
        sent[3]["place"]["track"]["record"],
        serde_json::json!({ "id": 10 })
    );
    assert_eq!(
        fault(&["190", "clear", "10", "3"]),
        "device 190: faults cleared at 10 3\n"
    );
    let cleared: Vec<String> = se
        .seen()
        .iter()
        .filter(|s| s.operation == Some("clearFaults"))
        .map(|s| s.head.target.clone())
        .collect();
    assert_eq!(
        cleared,
        ["/api/v1/cpcs/MVS1/devices/190/faults?place=10%203"]
    );
    assert_eq!(fault(&["190"]), "device 190: faults: 0 0 ha temporary\n");
    assert_eq!(fault(&["190", "clear"]), "device 190: faults cleared\n");
    assert_eq!(fault(&["190"]), "device 190: faults: none\n");
    // The drive's words refused here: nothing sent.
    let before = se.seen().len();
    for (args, why) in [
        (
            &["190", "0", "0", "1", "data", "check"][..],
            "fault 190: \"check\" is no kind: correctable, temporary or permanent; not sent",
        ),
        (
            &["190", "block", "7", "id", "18", "data", "permanent"],
            "a block has no record ID",
        ),
        (
            &["190", "0", "0", "ha", "permanent", "at", "3"],
            "at is for a correctable fault",
        ),
        (
            &["190", "clear", "0", "0", "ha", "x"],
            "\"x\" after the place to clear",
        ),
    ] {
        let mut all = vec!["do", "MVS1", "fault"];
        all.extend(args);
        let r = run(&se, &all);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(r.err.contains(why), "{args:?}: {}", r.err);
    }
    assert_eq!(se.seen().len(), before);
    // The SE's: a device that is no disk.
    let r = run(&se, &["do", "MVS1", "fault", "00C"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("fault 00C: no disk at 00C"), "{}", r.err);
}

/// The CPC's own tasks (D246 step 2): deactivate, power-on and a
/// power-on reset as jobs waited for, the SE's refusals exit 1; the
/// lockout set and lifted, and holding them while set.
#[test]
fn power_on_por_and_deactivate() {
    let se = two_cpcs();
    // The IOCDS slot A0 of each: the default reset profile's (D246
    // step 3).
    for cpc in ["MVS1", "VM1"] {
        let path = format!("{cpc}/iocds/A0/source");
        se.world().files.insert(path, "IOCP\n".into());
    }
    let state = |cpc: &str| {
        let r = run(&se, &["status", cpc, "--plain"]);
        r.out.split('\t').nth(2).unwrap_or_default().to_owned()
    };
    let r = run(&se, &["deactivate", "MVS1", "--plain"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("1\tsucceeded\tdeactivate\t"), "{}", r.out);
    assert_eq!(state("MVS1"), "no-power");
    // A power-on reset needs power.
    let r = run(&se, &["por", "MVS1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("409 wrong-state"), "{}", r.err);
    let r = run(&se, &["power-on", "MVS1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.starts_with("job 2 succeeded: powerOn"), "{}", r.out);
    assert_eq!(state("MVS1"), "powered");
    let r = run(&se, &["power-on", "MVS1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let r = run(&se, &["por", "MVS1", "--reset", "nosuch"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("no reset profile nosuch"), "{}", r.err);
    let r = run(&se, &["por", "MVS1", "--iocds", "A0", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.json()["result"]["state"], "succeeded");
    assert_eq!(
        bodies(&se, "powerOnReset"),
        [
            serde_json::json!({}),
            serde_json::json!({"reset_profile": "nosuch"}),
            serde_json::json!({"iocds": "A0"}),
        ]
    );
    let r = run(&se, &["status", "MVS1", "--json"]);
    assert_eq!(r.json()["result"]["last_reset"]["iocds"], "A0");
    assert_eq!(state("MVS1"), "not-operating");
    // A system up: deactivate and a reset are forced, or refused.
    assert_eq!(run(&se, &["do", "MVS1", "start"]).code, 0);
    for args in [&["deactivate", "MVS1"][..], &["por", "MVS1"]] {
        let r = run(&se, args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.err);
        assert!(r.err.contains("system-operating"), "{}", r.err);
    }
    let r = run(&se, &["por", "MVS1", "--force", "--plain"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        bodies(&se, "powerOnReset").last(),
        Some(&serde_json::json!({"force": true}))
    );
    assert_eq!(run(&se, &["do", "MVS1", "start"]).code, 0);
    let r = run(&se, &["deactivate", "MVS1", "--force"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        bodies(&se, "deactivate").last(),
        Some(&serde_json::json!({"force": true}))
    );
    // Not waited for.
    se.world().job_time = Duration::from_secs(5);
    let r = run(&se, &["power-on", "MVS1", "--no-wait", "--plain"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("\trunning\tpowerOn\t"), "{}", r.out);
    se.world().job_time = Duration::ZERO;
    // The lockout: set, it holds the disruptive tasks; lifted, they go.
    let r = run(&se, &["lockout", "VM1", "on"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "VM1: disruptive tasks locked out\n")
    );
    assert_eq!(
        bodies(&se, "changeCpcSettings"),
        [serde_json::json!({"lockout_disruptive_tasks": true})]
    );
    // Power-on is no disruptive task: the SE's own refusal.
    for args in [&["deactivate", "VM1"][..], &["por", "VM1"]] {
        let r = run(&se, args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.err);
        assert!(r.err.contains("refused, not sent"), "{}", r.err);
    }
    let r = run(&se, &["lockout", "VM1", "off", "--plain"]);
    assert_eq!((r.code, r.out.as_str()), (0, "VM1\tno\n"));
    let r = run(&se, &["por", "VM1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run(&se, &["lockout", "VM1", "maybe"]);
    assert_eq!(r.code, 2, "{}", r.err);
}

/// `cancel` asks the SE to cancel a running job; its end is the job's.
/// A job whose operation cannot be cancelled is the SE's refusal.
#[test]
fn a_job_cancelled() {
    let se = two_cpcs();
    se.world().job_time = Duration::from_secs(30);
    let r = run(
        &se,
        &["do", "MVS1", "script", "ipl.script", "--no-wait", "--plain"],
    );
    assert!(r.out.starts_with("1\trunning\trunScript\t"), "{}", r.out);
    let r = run(&se, &["cancel", "1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "job 1: cancel asked; ferritectl job 1 reads its end\n"
    );
    let r = run(&se, &["job", "1", "--plain"]);
    assert!(r.out.starts_with("1\tcancelled\trunScript\t"), "{}", r.out);
    let r = run(&se, &["cancel", "1", "--json"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(r.json()["status"], 409);
    let r = run(&se, &["load", "VM1", "--no-wait", "--plain"]);
    assert!(r.out.starts_with("2\trunning\tload\t"), "{}", r.out);
    let r = run(&se, &["cancel", "2"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err
            .contains("409 wrong-state: a load cannot be cancelled"),
        "{}",
        r.err
    );
    let r = run(&se, &["cancel", "9"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("404 not-found: no job 9"), "{}", r.err);
}

/// What the SE shows of a CPC (D246 step 2): its devices or one, its
/// consoles, the CPUs of an image and its images, in the three forms.
#[test]
fn devices_consoles_cpus_and_images() {
    let se = start(
        World::default()
            .with_cpc("MVS1", 2)
            .with_device("MVS1", device("00C", "2540R"))
            .with_device("MVS1", device("190", "3350")),
    )
    .unwrap();
    let r = run(&se, &["devices", "MVS1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "DEVICE  TYPE   MODEL  ATTACHED  READY  MEDIUM\n\
         00C     2540R  -      yes       yes    -\n\
         190     3350   -      yes       yes    -\n"
    );
    let r = run(&se, &["devices", "MVS1", "--plain"]);
    assert_eq!(
        r.out,
        "00C\t2540R\t-\tyes\tyes\t-\n190\t3350\t-\tyes\tyes\t-\n"
    );
    assert_eq!(run(&se, &["do", "MVS1", "mount", "00C", "a.jcl"]).code, 0);
    let r = run(&se, &["devices", "MVS1", "00c"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "device    00C\ntype      2540R\nattached  yes\nready     yes\nmedium    a.jcl\n"
    );
    let r = run(&se, &["devices", "MVS1", "00C", "--json"]);
    assert_eq!(r.json()["result"]["medium"]["file"]["path"], "a.jcl");
    let r = run(&se, &["devices", "MVS1", "191"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.contains("device 191 is not in the IOCDS in use"),
        "{}",
        r.err
    );
    let r = run(&se, &["devices", "MVS1", "xyz"]);
    assert_eq!(r.code, 2, "{}", r.err);
    let r = run(&se, &["consoles", "MVS1"]);
    assert_eq!(
        r.out,
        "DEVICE  TYPE  BACKEND     PROCEED  TYPED AHEAD  CONNECTED\n\
         009     3215  integrated  no       0            -\n"
    );
    let r = run(&se, &["consoles", "MVS1", "--plain"]);
    assert_eq!(r.out, "009\t3215\tintegrated\tno\t0\t-\n");
    let r = run(&se, &["cpus", "MVS1"]);
    assert_eq!(
        r.out,
        "CPU  STATE    UTIL%  PSW\n0    stopped  -      -\n1    stopped  -      -\n"
    );
    let r = run(&se, &["cpus", "MVS1", "MVS1", "--plain"]);
    assert_eq!(
        r.out,
        "cpu\tMVS1\tMVS1\t0\tstopped\t-\t-\t-\ncpu\tMVS1\tMVS1\t1\tstopped\t-\t-\t-\n"
    );
    let r = run(&se, &["cpus", "MVS1", "NONE"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let r = run(&se, &["images", "MVS1", "--plain"]);
    assert_eq!(
        r.out,
        "image\tMVS1\tMVS1\tnot-operating\ts370\t-\t-\n\
         cpu\tMVS1\tMVS1\t0\tstopped\t-\t-\t-\n\
         cpu\tMVS1\tMVS1\t1\tstopped\t-\t-\t-\n"
    );
    let r = run(&se, &["images", "MVS1"]);
    assert!(
        r.out
            .starts_with("image MVS1: not-operating, s370\nCPU  STATE"),
        "{}",
        r.out
    );
    let r = run(&se, &["images", "MVS1", "--json"]);
    assert_eq!(r.json()["result"][0]["cpus"][1]["address"], 1);
}

/// The systems an image is put on with, and the check of one against the
/// CPC's hardware (D247 step 5b).
#[test]
fn systems_and_the_check_of_one() {
    let mut w = World::default().with_cpc("MVS1", 1);
    w.systems = serde_json::from_value(serde_json::json!([
        {"name": "broken", "source": "home", "unusable": "system.toml: no title"},
        {"name": "mvsce", "title": "MVS/CE", "version": "4.1.2", "template": "3033-mvsce",
         "image": "MVSCE", "source": "built-in", "placed": true},
        {"name": "tk4", "version": "8", "template": "3033-tk4", "image": "TK4",
         "source": "built-in", "fetchable": true},
        {"name": "tk5", "title": "MVS 3.8j TK5", "version": "6", "template": "3033-tk5",
         "image": "TK5", "source": "release"}
    ]))
    .unwrap();
    w.system_checks = serde_json::from_value(serde_json::json!([
        {"system": "mvsce", "version": "4.1.2", "slot": "A1", "errors": 1, "warnings": 1,
         "lines": [
            {"severity": "E", "code": "storage", "subject": "storage",
             "text": "the system needs 16 MiB at least, the CPC has 1 MiB",
             "hint": "cpc.toml: storage = 16"},
            {"severity": "W", "code": "cu-model", "subject": "device 150", "text": "another"}
         ]}
    ]))
    .unwrap();
    let se = start(w).unwrap();
    let r = run(&se, &["systems"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "SYSTEM  VERSION  TITLE         TEMPLATE    IMAGE  SOURCE    PLACED  FETCH\n\
         broken  -        -             -           -      home      -       -\n\
         mvsce   4.1.2    MVS/CE        3033-mvsce  MVSCE  built-in  yes     no\n\
         tk4     8        -             3033-tk4    TK4    built-in  no      yes\n\
         tk5     6        MVS 3.8j TK5  3033-tk5    TK5    release   no      no\n\
         broken cannot be used: system.toml: no title\n"
    );
    let r = run(&se, &["systems", "--plain"]);
    assert_eq!(
        r.out,
        "broken\t-\t-\t-\t-\thome\t-\tsystem.toml: no title\t-\n\
         mvsce\t4.1.2\tMVS/CE\t3033-mvsce\tMVSCE\tbuilt-in\tyes\t-\tno\n\
         tk4\t8\t-\t3033-tk4\tTK4\tbuilt-in\tno\t-\tyes\n\
         tk5\t6\tMVS 3.8j TK5\t3033-tk5\tTK5\trelease\tno\t-\tno\n"
    );
    let r = run(&se, &["systems", "--json"]);
    assert_eq!(r.json()["result"][1]["placed"], true);

    // One that does not fit is a failure, its lines on standard output.
    let r = run(&se, &["images", "MVS1", "check", "mvsce"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.contains("mvsce does not fit MVS1: 1 error"),
        "{}",
        r.err
    );
    assert_eq!(
        r.out,
        "E storage: the system needs 16 MiB at least, the CPC has 1 MiB; \
         cpc.toml: storage = 16\n\
         W device 150: another\n\
         mvsce 4.1.2 on MVS1 (IOCDS A1): 1 error, 1 warning\n"
    );
    let r = run(&se, &["images", "MVS1", "check", "mvsce", "--plain"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(
        r.out,
        "E\tstorage\tstorage\tthe system needs 16 MiB at least, the CPC has 1 MiB\t\
         cpc.toml: storage = 16\n\
         W\tcu-model\tdevice 150\tanother\t-\n\
         check\tmvsce\t4.1.2\tA1\t1\t1\n"
    );
    let r = run(&se, &["images", "MVS1", "check", "mvsce", "--json"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(r.json()["result"]["lines"][0]["code"], "storage");
    // One that fits.
    let r = run(&se, &["images", "MVS1", "check", "tk5"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(r.out, "tk5 6 on MVS1 (IOCDS A0): 0 errors, 0 warnings\n");
    // One that is none, one that cannot be used, and words that are none.
    for (name, said) in [("nosuch", "no system nosuch"), ("broken", "no title")] {
        let r = run(&se, &["images", "MVS1", "check", name]);
        assert_eq!(r.code, 1, "{}", r.err);
        assert!(r.err.contains(said), "{}", r.err);
    }
    for args in [
        &["images", "MVS1", "check"][..],
        &["images", "MVS1", "test", "tk5"],
        &["systems", "MVS1", "tk5"],
        &["systems", "MVS1", "fetch"],
        &["systems", "MVS1", "remove", "tk5"],
        &["systems", "--no-wait"],
        &["images", "MVS1", "check", "tk5", "--fetch"],
        &["images", "MVS1", "check", "tk5", "--standalone"],
    ] {
        assert_eq!(run(&se, args).code, 2, "{args:?}");
    }
}

/// A system put on the CPC as its image and taken off again, and what
/// the SE refuses before the job (D247 step 5c).
#[test]
fn a_system_put_on_and_taken_off() {
    let mut w = World::default().with_cpc("MVS1", 1);
    w.systems = serde_json::from_value(serde_json::json!([
        {"name": "far", "version": "1", "image": "FAR", "source": "built-in"},
        {"name": "mvsce", "version": "4.1.2", "image": "MVSCE", "source": "built-in",
         "placed": true},
        {"name": "small", "version": "2", "image": "SMALL", "source": "home", "placed": true}
    ]))
    .unwrap();
    w.system_checks = serde_json::from_value(serde_json::json!([
        {"system": "small", "version": "2", "slot": "A0", "errors": 1, "warnings": 0,
         "lines": [{"severity": "E", "code": "storage", "subject": "storage", "text": "too few"}]}
    ]))
    .unwrap();
    let se = start(w).unwrap();
    // With power: refused.
    let r = run(&se, &["images", "MVS1", "new", "mvsce"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("power it off first"), "{}", r.err);
    assert_eq!(run(&se, &["deactivate", "MVS1", "--force"]).code, 0);

    // One that does not fit: the check's lines; one whose release is
    // missing.
    let r = run(&se, &["images", "MVS1", "new", "small"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("422 hardware-mismatch"), "{}", r.err);
    assert_eq!(
        r.out,
        "E storage: too few\nsmall 2 on MVS1 (IOCDS A0): 1 error, 0 warnings\n"
    );
    let r = run(&se, &["images", "MVS1", "new", "far"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("409 release-missing"), "{}", r.err);

    // On, by a name of its own; the job's messages after its line.
    let added: Message = serde_json::from_value(serde_json::json!({
        "id": "FE0834I", "severity": "I", "text": "image MINE on MVS1"
    }))
    .unwrap();
    se.world().job_messages = vec![added];
    let r = run(&se, &["images", "MVS1", "new", "mvsce", "--image", "mine"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let asked = |se: &FakeSe| {
        let body = sent(se, "addImage").last().unwrap().body.clone();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let mut mine = serde_json::json!({"system": "mvsce", "image": "mine"});
    assert_eq!(asked(&se), mine);
    assert!(r.out.contains("succeeded: addImage"), "{}", r.out);
    assert!(
        r.out.ends_with("\nFE0834I image MINE on MVS1\n"),
        "{}",
        r.out
    );
    se.world().job_messages.clear();
    let r = run(&se, &["images", "MVS1", "--json"]);
    assert_eq!(r.json()["result"][0]["name"], "MINE");
    assert_eq!(r.json()["result"][0]["system"], "mvsce");
    let r = run(&se, &["images", "MVS1", "new", "mvsce"]);
    assert!(r.err.contains("409 exists"), "{}", r.err);

    // Off: its shadow files and what else is there asked about first.
    se.world().image_shadows = vec!["a_1.3350".into()];
    se.world().image_files = vec!["notes.txt".into()];
    let r = run(&se, &["images", "MVS1", "remove", "mine"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("409 has-shadows"), "{}", r.err);
    assert!(r.err.contains("(--discard-changes)"), "{}", r.err);
    assert_eq!(r.out, "shadow a_1.3350\nfile notes.txt\n");
    let r = run(&se, &["images", "MVS1", "remove", "mine", "--plain"]);
    assert_eq!(r.out, "shadow\ta_1.3350\nfile\tnotes.txt\n");
    let off = ["images", "MVS1", "remove", "mine", "--discard-changes"];
    let r = run(&se, &off);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let r = run(&se, &off);
    assert!(r.err.contains("no image mine"), "{}", r.err);
    // With its bases in the CPC directory.
    let own = [
        "images",
        "MVS1",
        "new",
        "mvsce",
        "--image",
        "mine",
        "--standalone",
    ];
    let r = run(&se, &own);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    mine["standalone"] = true.into();
    assert_eq!(asked(&se), mine);
    assert_eq!(run(&se, &off).code, 0);
    let r = run(&se, &["images", "MVS1", "remove", "MVS1"]);
    assert!(r.err.contains("the CPC's own image"), "{}", r.err);

    for args in [
        &["images", "MVS1", "new"][..],
        &["images", "MVS1", "remove"],
        &["images", "MVS1", "check", "mvsce", "--image", "A"],
        &["images", "MVS1", "new", "mvsce", "--discard-changes"],
        &["images", "MVS1", "remove", "MINE", "--image", "A"],
    ] {
        assert_eq!(run(&se, args).code, 2, "{args:?}");
    }
}

/// A system's release fetched to the SE's host, alone and with the image
/// (D247 step 5e).
#[test]
fn a_release_fetched_by_the_se() {
    let mut w = World::default().with_cpc("MVS1", 1);
    w.systems = serde_json::from_value(serde_json::json!([
        {"name": "mine", "version": "1", "image": "MINE", "source": "home"},
        {"name": "tk4", "version": "8", "image": "TK4", "source": "built-in", "fetchable": true},
        {"name": "tk5", "version": "6", "image": "TK5", "source": "built-in", "fetchable": true}
    ]))
    .unwrap();
    let se = start(w).unwrap();
    // The CPC may run, and the job's messages come after its line.
    let said: Message = serde_json::from_value(serde_json::json!({
        "id": "FE0830I", "severity": "I", "text": "the release in downloads/tk5-6"
    }))
    .unwrap();
    se.world().job_messages = vec![said];
    let r = run(&se, &["systems", "MVS1", "fetch", "tk5"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert!(r.out.contains("succeeded: fetchRelease"), "{}", r.out);
    let last = "\nFE0830I the release in downloads/tk5-6\n";
    assert!(r.out.ends_with(last), "{}", r.out);
    se.world().job_messages.clear();
    for (system, said) in [
        ("tk5", "409 exists"),
        ("mine", "409 wrong-state"),
        ("nosuch", "no system nosuch"),
    ] {
        let r = run(&se, &["systems", "MVS1", "fetch", system]);
        assert_eq!(r.code, 1, "{}", r.err);
        assert!(r.err.contains(said), "{}", r.err);
    }

    // With the image: refused without --fetch, which says so where the SE
    // can fetch the release.
    assert_eq!(run(&se, &["deactivate", "MVS1", "--force"]).code, 0);
    let r = run(&se, &["images", "MVS1", "new", "tk4"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("409 release-missing"), "{}", r.err);
    assert!(r.err.contains("(--fetch)"), "{}", r.err);
    let r = run(&se, &["images", "MVS1", "new", "mine", "--fetch"]);
    assert!(r.err.contains("409 release-missing"), "{}", r.err);
    assert!(!r.err.contains("(--fetch)"), "{}", r.err);
    let r = run(&se, &["images", "MVS1", "new", "tk4", "--fetch"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(se.world().releases, ["tk5", "tk4"]);
}

/// The hardware messages listed and one deleted, the log by its query,
/// and the SE's version (D246 step 2).
#[test]
fn hardware_messages_the_log_the_version_and_the_host() {
    let se = two_cpcs();
    {
        let mut w = se.world();
        w.hardware_message("MVS1", "FE0101W", Severity::Warning, "a disk is slow");
        w.hardware_message("MVS1", "FE0102E", Severity::Error, "a disk failed");
        for (n, (id, severity)) in [
            ("FE0001I", Severity::Info),
            ("FE0002W", Severity::Warning),
            ("FE0003E", Severity::Error),
        ]
        .into_iter()
        .enumerate()
        {
            let entry = Message {
                id: id.into(),
                severity,
                text: format!("entry {n}"),
                time: Some(format!("2026-12-14T12:00:0{n}Z")),
                cpu: None,
                device: None,
                acting_user: Some("oper".into()),
                request_id: None,
                line: None,
            };
            w.log.push(("MVS1".into(), entry));
        }
    }
    let r = run(&se, &["messages", "MVS1"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "NUMBER  TIME                  MESSAGE  TEXT\n\
         1       2026-12-14T12:00:00Z  FE0101W  a disk is slow\n\
         2       2026-12-14T12:00:00Z  FE0102E  a disk failed\n"
    );
    let r = run(&se, &["messages", "MVS1", "delete", "1", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.json()["status"], 204);
    let r = run(&se, &["messages", "MVS1", "--plain"]);
    assert_eq!(r.out, "2\t2026-12-14T12:00:00Z\tFE0102E\ta disk failed\n");
    let r = run(&se, &["messages", "MVS1", "delete", "1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let r = run(&se, &["messages", "MVS1", "delete", "2"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "message 2 deleted\n"),
        "{}",
        r.err
    );
    let r = run(&se, &["messages", "MVS1", "remove", "1"]);
    assert_eq!(r.code, 2, "{}", r.err);
    let r = run(&se, &["log", "MVS1"]);
    assert_eq!(
        r.out,
        "2026-12-14T12:00:00Z  FE0001I entry 0\n\
         2026-12-14T12:00:01Z  FE0002W entry 1\n\
         2026-12-14T12:00:02Z  FE0003E entry 2\n"
    );
    let r = run(
        &se,
        &["log", "MVS1", "--severity", "w", "--last", "1", "--plain"],
    );
    assert_eq!(
        r.out,
        "2026-12-14T12:00:02Z\tFE0003E\t-\t-\toper\tentry 2\n"
    );
    let r = run(
        &se,
        &["log", "MVS1", "--since", "2026-12-14T12:00:01Z", "--json"],
    );
    assert_eq!(r.json()["result"].as_array().map(Vec::len), Some(2));
    let targets: Vec<String> = se
        .seen()
        .iter()
        .filter(|s| s.operation == Some("getLog"))
        .map(|s| s.head.target.clone())
        .collect();
    assert_eq!(targets[1], "/api/v1/cpcs/MVS1/log?severity=W&last=1");
    for bad in [
        &["log", "MVS1", "--severity", "x"][..],
        &["log", "MVS1", "--last", "0"],
    ] {
        let r = run(&se, bad);
        assert_eq!(r.code, 2, "{bad:?}: {}", r.err);
    }
    let r = run(&se, &["version", "--plain"]);
    assert_eq!(
        r.out,
        format!("{}\t-\tv1\tfake-1\n", env!("CARGO_PKG_VERSION"))
    );
    let r = run(&se, &["version"]);
    assert!(r.out.contains("API versions  v1\n"), "{}", r.out);
    assert!(r.out.ends_with("instance      fake-1\n"), "{}", r.out);
    // The host (D249 Q5): what it tells, the rest left out.
    let r = run(&se, &["host", "--plain"]);
    assert_eq!(r.out, format!("host\tfake{}\n", "\t-".repeat(13)));
    assert_eq!(run(&se, &["host"]).out, "host  fake\n");
    se.world().host = Host {
        name: Some("myhost".into()),
        os: Some(HostOs {
            name: Some("Debian GNU/Linux".into()),
            version: Some("13".into()),
            kernel: Some("6.12.48".into()),
        }),
        arch: Some("x86_64".into()),
        processors: Some(HostProcessors {
            logical: 16,
            physical: Some(8),
        }),
        memory: Some(HostMemory {
            total: 32 << 30,
            available: 12 << 30,
        }),
        load: Some(HostLoad {
            one: 0.5,
            five: 1.25,
            fifteen: 2.0,
        }),
        cpu_busy: Some(23.4),
        uptime_s: Some(3 * 86_400 + 4 * 3600 + 5 * 60 + 6),
        file_systems: Some(vec![HostFileSystem {
            holds: "cpc".into(),
            total: 500 << 30,
            available: 1536 << 20,
        }]),
    };
    let r = run(&se, &["host", "--plain"]);
    assert_eq!(
        r.out,
        "host\tmyhost\tDebian GNU/Linux\t13\t6.12.48\tx86_64\t16\t8\t34359738368\t\
         12884901888\t0.50\t1.25\t2.00\t23.4\t273906\n\
         fs\tcpc\t536870912000\t1610612736\n"
    );
    let r = run(&se, &["host"]);
    assert_eq!(
        r.out,
        "host        myhost\n\
         os          Debian GNU/Linux 13, kernel 6.12.48\n\
         arch        x86_64\n\
         processors  16 logical, 8 physical\n\
         memory      32.0 GiB, 12.0 GiB free\n\
         load        0.50 1.25 2.00\n\
         cpu busy    23.4 %\n\
         up          3 d 04:05:06\n\
         cpc files   500.0 GiB, 1.5 GiB free\n"
    );
}

/// A stream of `ferritectl`, its lines read as they come.
#[cfg(unix)]
struct Streaming {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
}

#[cfg(unix)]
impl Streaming {
    /// `ferritectl --se <address> args...`, started.
    fn start(address: &str, args: &[&str]) -> Self {
        use std::process::Stdio;
        let none = std::env::temp_dir().join("ferritectl-test-no-home");
        let mut c = Command::new(env!("CARGO_BIN_EXE_ferritectl"));
        places(&mut c, &none);
        let mut child = c
            .arg("--se")
            .arg(address)
            .args(args)
            .env_remove("FERRITE_SE")
            .env("FERRITE_SE_TOKEN", TOKEN)
            .env("USER", "tester")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("ferritectl runs");
        let out = child.stdout.take().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    /// The next line; it comes within 10 s.
    fn line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(10))
            .expect("a line within 10 s")
    }

    /// The next line that does not contain `skipped`.
    fn line_not(&self, skipped: &str) -> String {
        loop {
            let line = self.line();
            if !line.contains(skipped) {
                return line;
            }
        }
    }

    /// The end: its exit code and standard error, `interrupt`ed first
    /// with SIGINT where asked.
    fn end(mut self, interrupt: bool) -> Run {
        if interrupt {
            let pid = self.child.id().to_string();
            let killed = Command::new("kill").args(["-INT", &pid]).status();
            assert!(killed.is_ok_and(|s| s.success()), "kill -INT {pid}");
        }
        let mut err = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        let status = self.child.wait().unwrap();
        let out: Vec<String> = self.lines.try_iter().collect();
        Run {
            code: status.code().expect("an exit code"),
            out: out.join("\n"),
            err,
        }
    }
}

/// `events` (D246 step 2): a line per event as it comes, a CPC's only
/// where one is named; exit 0 when interrupted, 4 when the stream is lost
/// (naming the last event, from which `--since` resumes it), 3 where it
/// was never opened (D246 Q2).
#[cfg(unix)]
#[test]
fn events_until_interrupted_or_lost() {
    let se = two_cpcs();
    let s = Streaming::start(se.address(), &["events", "MVS1", "--plain"]);
    // The stream is open once an event of now comes.
    let first = loop {
        se.world().status("MVS1");
        if let Ok(line) = s.lines.recv_timeout(Duration::from_millis(100)) {
            break line;
        }
    };
    assert!(
        first.contains("\tstatus\tMVS1\t-\tnot-operating"),
        "{first}"
    );
    {
        let mut w = se.world();
        w.line("VM1", "009", "NOT SHOWN");
        w.line("MVS1", "009", "IEA101A SPECIFY SYSTEM PARAMETERS");
    }
    let line = s.line_not("\tstatus\t");
    let fields: Vec<&str> = line.split('\t').collect();
    assert_eq!(
        fields[1..],
        [
            "2026-12-14T12:00:00Z",
            "console",
            "MVS1",
            "-",
            "009: IEA101A SPECIFY SYSTEM PARAMETERS"
        ]
    );
    let r = s.end(true);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    // All CPCs, as JSON, until the SE drops the connection.
    let s = Streaming::start(se.address(), &["events", "--json", "--topic", "console"]);
    let first = loop {
        se.world().line("VM1", "009", "READY");
        if let Ok(line) = s.lines.recv_timeout(Duration::from_millis(100)) {
            break line;
        }
    };
    let event: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(
        (&event["type"], &event["cpc"], &event["console"]["text"]),
        (&"console".into(), &"VM1".into(), &"READY".into())
    );
    std::thread::sleep(Duration::from_millis(200));
    se.world().status("VM1");
    let last = se.world().sequence;
    se.world().line("VM1", "009", "THE LAST");
    let line = s.line_not("READY");
    assert!(line.contains("THE LAST"), "{line}");
    se.drop_connections();
    let r = s.end(false);
    assert_eq!(r.code, 4, "{}", r.err);
    let resume = format!(
        "last event {} of SE instance fake-1; ferritectl events --topic console --since {} \
         --instance fake-1 resumes it",
        last + 1,
        last + 1
    );
    assert!(r.err.contains(&resume), "{}", r.err);
    assert!(
        r.err.starts_with("ferritectl: the stream was lost ("),
        "{}",
        r.err
    );
    // Resumed after an event: those after it, kept by the SE, come first.
    let since = (last - 2).to_string();
    let s = Streaming::start(
        se.address(),
        &["events", "--since", &since, "--topic", "console,status"],
    );
    let lines = [s.line(), s.line(), s.line()];
    assert!(lines[0].contains(" VM1 console 009: READY"), "{lines:?}");
    assert!(lines[1].contains(" VM1 status not-operating"), "{lines:?}");
    assert!(
        lines[2].ends_with(" VM1 console 009: THE LAST"),
        "{lines:?}"
    );
    assert!(lines[2].starts_with(&format!("{} ", last + 1)), "{lines:?}");
    assert_eq!(s.end(true).code, 0);
    // Events the SE no longer keeps: a gap, a line of its own.
    {
        let mut w = se.world();
        w.events_kept = 2;
        for n in 1..=4 {
            w.line("MVS1", "009", &format!("KEPT {n}"));
        }
    }
    let now = se.world().sequence;
    let s = Streaming::start(
        se.address(),
        &["events", "--since", "1", "--topic", "console"],
    );
    assert_eq!(
        s.line(),
        format!("{now} gap: events 2 to {} lost (expired)", now - 2)
    );
    // After a gap the SE sends what comes, not what it kept.
    se.world().line("MVS1", "009", "AFTER");
    let line = s.line();
    assert!(line.ends_with(" MVS1 console 009: AFTER"), "{line}");
    let r = s.end(true);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    // The SE never reached.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let r = run_with(
        &["events", "--se", &format!("127.0.0.1:{port}"), "--json"],
        None,
    );
    assert_eq!(r.code, 3, "{}", r.err);
    assert_eq!(r.json()["outcome"], "not-sent");
}

/// `console --follow` (D246 step 2): the last lines, then each new line
/// of that console as it comes, none twice, until interrupted.
#[cfg(unix)]
#[test]
fn a_console_followed() {
    let se = two_cpcs();
    {
        let mut w = se.world();
        for n in 1..=5 {
            w.line("MVS1", "009", &format!("LINE {n:02}"));
        }
    }
    let s = Streaming::start(
        se.address(),
        &["console", "MVS1", "--follow", "--lines", "2"],
    );
    assert_eq!([s.line(), s.line()], ["LINE 04", "LINE 05"]);
    {
        let mut w = se.world();
        w.line("VM1", "009", "NOT SHOWN");
        w.line("MVS1", "009", "LINE 06");
    }
    assert_eq!(s.line(), "LINE 06");
    let r = s.end(true);
    assert_eq!((r.code, r.err.as_str(), r.out.as_str()), (0, "", ""));
    // As JSON, a console line an object; lost, exit 4.
    let s = Streaming::start(
        se.address(),
        &[
            "console", "MVS1", "009", "--follow", "--lines", "1", "--json",
        ],
    );
    let line: Value = serde_json::from_str(&s.line()).unwrap();
    assert_eq!(
        (&line["text"], &line["device"]),
        (&"LINE 06".into(), &"009".into())
    );
    se.world().line("MVS1", "009", "LINE 07");
    let line: Value = serde_json::from_str(&s.line()).unwrap();
    assert_eq!(line["text"], "LINE 07");
    se.drop_connections();
    let r = s.end(false);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(
        r.err
            .contains("; ferritectl console MVS1 009 --follow --lines 0 --since "),
        "{}",
        r.err
    );
    assert!(
        r.err.ends_with(" --instance fake-1 resumes it\n"),
        "{}",
        r.err
    );
    // A console the CPC does not have.
    let r = run(&se, &["console", "MVS1", "01F", "--follow"]);
    assert_eq!(r.code, 1, "{}", r.err);
}

/// `do /text --show` (D251 Q6): the lines after the text until the console
/// is quiet, those of no other console; exit 0 with a note where none came,
/// or more than its time; not sent where the lines cannot be had.
#[cfg(unix)]
#[test]
fn a_text_and_the_lines_after_it() {
    let se = two_cpcs();
    se.world().line("MVS1", "009", "BEFORE");
    // A read waits each time, so that the console writes the text.
    let started = std::time::Instant::now();
    se.world().read("MVS1", "009");
    let s = Streaming::start(se.address(), &["do", "MVS1", "/D", "T", "--show"]);
    assert_eq!(s.line(), "D T");
    {
        let mut w = se.world();
        w.line("VM1", "009", "NOT SHOWN");
        w.line("MVS1", "009", "IEE136I LOCAL: TIME=12.00.00");
    }
    assert_eq!(s.line(), "IEE136I LOCAL: TIME=12.00.00");
    let r = s.end(false);
    assert_eq!((r.code, r.err.as_str(), r.out.as_str()), (0, "", ""));
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(1), "{took:?}");
    assert!(took < Duration::from_secs(9), "{took:?}");
    // As JSON, one object, as of a command that ends by itself.
    se.world().read("MVS1", "009");
    let r = run(&se, &["do", "MVS1", "/D U", "--show", "--json"]);
    let v = r.json();
    assert_eq!((&v["exit"], &v["status"]), (&0.into(), &202.into()), "{v}");
    assert_eq!(v["result"][0]["text"], "D U");
    assert_eq!(v["result"].as_array().unwrap().len(), 1);
    // Typed ahead, nothing is written.
    let r = run(&se, &["do", "MVS1", "/D T", "--show=0.3"]);
    assert_eq!((r.code, r.out.as_str()), (0, ""));
    assert_eq!(
        r.err,
        "ferritectl: no line came in 0.3 s; ferritectl console MVS1 shows later ones\n"
    );
    let typed = sent(&se, "consoleInput").len();
    assert_eq!(typed, 3);
    // Lines that do not end.
    let s = Streaming::start(se.address(), &["do", "VM1", "/Q", "--show=0.8"]);
    while sent(&se, "consoleInput").len() == typed {
        std::thread::sleep(Duration::from_millis(5));
    }
    se.world().line("VM1", "009", "LINE");
    let r = s.end(false);
    assert_eq!(r.code, 0);
    assert!(r.err.contains("lines still came after 0.8 s"), "{}", r.err);
    // The stream lost after the text was sent: the command was done. The
    // first read takes the text typed ahead.
    se.world().read("VM1", "009");
    se.world().read("VM1", "009");
    let s = Streaming::start(se.address(), &["do", "VM1", "/Q", "--show"]);
    s.line();
    se.drop_connections();
    let r = s.end(false);
    assert_eq!(r.code, 0);
    let lost = "the text was sent; the console's lines are lost";
    assert!(r.err.contains(lost), "{}", r.err);
    // No stream: not sent.
    let typed = sent(&se, "consoleInput").len();
    se.fault("events", Fault::Drop);
    let r = run(&se, &["do", "VM1", "/Q", "--show"]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert_eq!(sent(&se, "consoleInput").len(), typed);
}

/// A console followed across a gap: the lines of the events lost are
/// read again, none twice. A stream resumed after the SE restarted: a
/// gap (`instance`) where `--instance` names the instance before.
#[cfg(unix)]
#[test]
fn streams_across_a_gap_or_a_restart() {
    let se = two_cpcs();
    se.world().line("MVS1", "009", "BEFORE");
    let s = Streaming::start(
        se.address(),
        &["console", "MVS1", "--follow", "--lines", "1"],
    );
    assert_eq!(s.line(), "BEFORE");
    // The stream falls behind the events the SE keeps; the console keeps
    // the lines.
    let before = {
        let mut w = se.world();
        let before = w.sequence;
        w.events_kept = 2;
        for n in 1..=5 {
            w.line("MVS1", "009", &format!("GAP {n}"));
        }
        before
    };
    let lines: Vec<String> = (0..5).map(|_| s.line()).collect();
    assert_eq!(lines, ["GAP 1", "GAP 2", "GAP 3", "GAP 4", "GAP 5"]);
    se.world().line("MVS1", "009", "AFTER");
    assert_eq!(s.line(), "AFTER");
    let r = s.end(true);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.err,
        format!(
            "ferritectl: {} gap: events {} to {} lost (expired)\n",
            before + 3,
            before + 1,
            before + 3
        )
    );
    // The SE restarts: the events after one of the instance before are
    // lost, a gap of its own.
    let old = {
        let mut w = se.world();
        w.events_kept = 10_000;
        let old = w.sequence.to_string();
        w.restart("fake-2");
        old
    };
    let s = Streaming::start(
        se.address(),
        &[
            "events",
            "--since",
            &old,
            "--instance",
            "fake-1",
            "--topic",
            "console",
        ],
    );
    assert_eq!(s.line(), "0 gap: events lost (instance)");
    se.world().line("MVS1", "009", "NEW");
    let line = s.line();
    assert!(
        line.starts_with("1 ") && line.ends_with(" MVS1 console 009: NEW"),
        "{line}"
    );
    let r = s.end(true);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    se.world().line("MVS1", "009", "NEWER");
    // Of the instance as it is: resumed.
    let s = Streaming::start(
        se.address(),
        &[
            "events",
            "--since",
            "1",
            "--instance",
            "fake-2",
            "--topic",
            "console",
        ],
    );
    assert!(s.line().ends_with(" MVS1 console 009: NEWER"));
    assert_eq!(s.end(true).code, 0);
    // A console followed: its lines begin again.
    let s = Streaming::start(
        se.address(),
        &[
            "console",
            "MVS1",
            "--follow",
            "--since",
            &old,
            "--instance",
            "fake-1",
        ],
    );
    assert_eq!([s.line(), s.line()], ["NEW", "NEWER"]);
    let r = s.end(true);
    assert_eq!(
        (r.code, r.err.as_str()),
        (0, "ferritectl: 2 gap: events lost (instance)\n")
    );
    let s = Streaming::start(
        se.address(),
        &[
            "console",
            "MVS1",
            "--follow",
            "--since",
            "1",
            "--instance",
            "fake-2",
        ],
    );
    assert_eq!(s.line(), "NEWER");
    let r = s.end(true);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
}

/// `etag "..."` as a read writes it on standard error.
fn etag_line(se: &FakeSe, path: &str) -> String {
    format!("etag {}\n", se.world().etag(path).expect("the file"))
}

/// The requests of an operation the fake SE saw.
fn sent(se: &FakeSe, operation: &str) -> Vec<ferrite_se_fake::Seen> {
    se.seen()
        .into_iter()
        .filter(|s| s.operation == Some(operation))
        .collect()
}

/// `config` and `profile` (D246 step 3): a read writes the file as
/// stored and its ETag on standard error; a write sends the ETag given
/// as `If-Match`, or `If-None-Match: *` with `--create`, and never one it
/// read itself (D246 Q4): without either, a usage error, nothing sent.
#[test]
fn the_configuration_and_the_profiles_read_and_written() {
    let cpc_toml = "# MVS1's own\n[cpc]\nmodel = \"3033\"\n";
    let night = "description = \"the night's\"\niocds = \"A1\"\n";
    let se = start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/configuration", cpc_toml)
            .with_file("MVS1/profiles/reset/night", night)
            .with_file("MVS1/profiles/load/mvs", "address = \"148\"\n"),
    )
    .unwrap();
    let dir = scratch("config");
    let r = run(&se, &["config", "MVS1"]);
    assert_eq!((r.code, r.out.as_str()), (0, cpc_toml), "{}", r.err);
    assert_eq!(r.err, etag_line(&se, "MVS1/configuration"));
    let tag = se.world().etag("MVS1/configuration").unwrap();
    let r = run(&se, &["config", "MVS1", "get", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.json()["etag"], tag.as_str());
    assert_eq!(r.json()["result"]["cpc"]["model"], "3033");
    assert_eq!(r.err, "");
    // Written: with the ETag read, quoted by the shell or not.
    let new = "# MVS1's own\n[cpc]\nmodel = \"3031\"\n";
    std::fs::write(dir.join("cpc.toml"), new).unwrap();
    let r = run_at(&se, &["config", "MVS1", "put", "cpc.toml"], &dir);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("needs --if-match <etag>"), "{}", r.err);
    for args in [
        &["config", "MVS1", "put", "cpc.toml", "--create"][..],
        &["config", "MVS1", "put", "cpc.toml", "--if-match", "*"],
        &["config", "MVS1", "get", "--if-match", "\"1\""],
        &[
            "config",
            "MVS1",
            "put",
            "nosuch.toml",
            "--if-match",
            "\"1\"",
        ],
    ] {
        let r = run_at(&se, args, &dir);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
    }
    assert!(sent(&se, "putConfiguration").is_empty());
    let bare = tag.trim_matches('"');
    let r = run_at(
        &se,
        &["config", "MVS1", "put", "cpc.toml", "--if-match", bare],
        &dir,
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: cpc.toml stored\n"),
        "{}",
        r.err
    );
    assert_eq!(r.err, etag_line(&se, "MVS1/configuration"));
    let put = &sent(&se, "putConfiguration")[0];
    assert_eq!(put.head.headers.get("if-match"), Some(tag.as_str()));
    assert_eq!(
        put.head.headers.get("content-type"),
        Some("application/toml")
    );
    assert_eq!(put.body, new.as_bytes());
    assert_eq!(se.world().files["MVS1/configuration"], new);
    // The old ETag again: changed meanwhile, the SE's 412.
    let r = run_at(
        &se,
        &[
            "config",
            "MVS1",
            "put",
            "cpc.toml",
            "--if-match",
            &tag,
            "--json",
        ],
        &dir,
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(r.json()["status"], 412);
    assert_eq!(r.json()["problem"]["type"], "urn:ferrite:problem:changed");

    // The profiles: both kinds, or one.
    let r = run(&se, &["profile", "MVS1"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "KIND   NAME     IN USE  DESCRIPTION\n\
             reset  default  no      -\n\
             reset  night    no      the night's\n\
             load   mvs      no      -\n"
        ),
        "{}",
        r.err
    );
    let r = run(&se, &["profile", "MVS1", "list", "load", "--plain"]);
    assert_eq!(r.out, "load\tmvs\tno\t-\n");
    let r = run(&se, &["profile", "MVS1", "get", "reset", "night"]);
    assert_eq!((r.code, r.out.as_str()), (0, night), "{}", r.err);
    assert_eq!(r.err, etag_line(&se, "MVS1/profiles/reset/night"));
    // Created, not twice; replaced with its ETag; deleted.
    std::fs::write(dir.join("day.toml"), "iocds = \"A2\"\n").unwrap();
    let put = |extra: &[&str]| {
        let mut args = vec!["profile", "MVS1", "put", "reset", "day", "day.toml"];
        args.extend(extra);
        run_at(&se, &args, &dir)
    };
    let r = put(&["--create"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: reset profile day created\n"),
        "{}",
        r.err
    );
    let created = sent(&se, "putProfile");
    assert_eq!(created[0].head.headers.get("if-none-match"), Some("*"));
    assert_eq!(created[0].head.headers.get("if-match"), None);
    let r = put(&["--create"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("412 changed"), "{}", r.err);
    let r = put(&[]);
    assert_eq!(r.code, 2, "{}", r.err);
    let r = put(&["--create", "--if-match", "\"1\""]);
    assert_eq!(r.code, 2, "{}", r.err);
    let tag = se.world().etag("MVS1/profiles/reset/day").unwrap();
    let r = put(&["--if-match", &tag, "--plain"]);
    assert_eq!((r.code, r.out.as_str()), (0, "stored\t-\t-\n"), "{}", r.err);
    let r = run(&se, &["profile", "MVS1", "delete", "reset", "day"]);
    assert_eq!(r.code, 2, "{}", r.err);
    let r = run(
        &se,
        &[
            "profile",
            "MVS1",
            "delete",
            "reset",
            "day",
            "--if-match",
            &tag,
        ],
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: reset profile day deleted\n"),
        "{}",
        r.err
    );
    assert!(!se.world().files.contains_key("MVS1/profiles/reset/day"));
    for args in [
        &["profile", "MVS1", "get", "image", "x"][..],
        &["profile", "MVS1", "list", "reset", "--check"],
        &["profile", "MVS1", "rename", "reset", "x"],
        &["profile", "list"],
    ] {
        let r = run(&se, args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `devmap` (D246 step 3): `emio.toml` and a device's entry, which is
/// read, written and deleted with the map's ETag.
#[test]
fn the_device_map_and_its_entries() {
    let map = "# the devices\n[device.00C]\nfile = \"reader.jcl\"\n";
    let se = start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/device-map", map),
    )
    .unwrap();
    let dir = scratch("devmap");
    let r = run(&se, &["devmap", "MVS1"]);
    assert_eq!((r.code, r.out.as_str()), (0, map), "{}", r.err);
    assert_eq!(r.err, etag_line(&se, "MVS1/device-map"));
    let r = run(&se, &["devmap", "MVS1", "entry", "get", "00C"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "file = \"reader.jcl\"\n"),
        "{}",
        r.err
    );
    assert_eq!(r.err, etag_line(&se, "MVS1/device-map"));
    let r = run(&se, &["devmap", "MVS1", "entry", "get", "00C", "--json"]);
    assert_eq!(r.json()["result"]["file"], "reader.jcl");
    // A new entry, created; then deleted with the map's new ETag.
    std::fs::write(dir.join("00e.toml"), "file = \"print.txt\"\n").unwrap();
    let r = run_at(
        &se,
        &[
            "devmap", "MVS1", "entry", "put", "00E", "00e.toml", "--create",
        ],
        &dir,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "MVS1: the entry of device 00E created, without the old file's comments\n"
    );
    assert_eq!(
        bodies(&se, "putDeviceMapEntry"),
        [serde_json::json!({"file": "print.txt"})]
    );
    assert_eq!(r.err, etag_line(&se, "MVS1/device-map"));
    std::fs::write(dir.join("bad.toml"), "file = \n").unwrap();
    let r = run_at(
        &se,
        &[
            "devmap", "MVS1", "entry", "put", "00F", "bad.toml", "--create",
        ],
        &dir,
    );
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("bad.toml is not TOML"), "{}", r.err);
    let tag = se.world().etag("MVS1/device-map").unwrap();
    let r = run(
        &se,
        &[
            "devmap",
            "MVS1",
            "entry",
            "delete",
            "00E",
            "--if-match",
            &tag,
        ],
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: the entry of device 00E deleted\n"),
        "{}",
        r.err
    );
    let r = run(&se, &["devmap", "MVS1", "entry", "get", "00E"]);
    assert_eq!(r.code, 1, "{}", r.err);
    // The whole map: replaced with its ETag only.
    std::fs::write(dir.join("emio.toml"), map).unwrap();
    let tag = se.world().etag("MVS1/device-map").unwrap();
    let r = run_at(
        &se,
        &["devmap", "MVS1", "put", "emio.toml", "--if-match", &tag],
        &dir,
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: emio.toml stored\n"),
        "{}",
        r.err
    );
    assert_eq!(se.world().files["MVS1/device-map"], map);
    for args in [
        &["devmap", "MVS1", "put", "emio.toml", "--create"][..],
        &["devmap", "MVS1", "entry", "get", "0Z"],
        &["devmap", "MVS1", "entry", "delete", "00C"],
    ] {
        let r = run_at(&se, args, &dir);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `iocds` (D246 step 3): the slots, a slot's source written and read,
/// a build checked and written as a job, its report and its IOCDS read,
/// the write protection, and an erase that keeps the source.
#[test]
fn the_iocds_slots_built_protected_and_erased() {
    let source = "  ID MSG1='MVS1IO'\n  CHPID PATH=00,TYPE=BL\n";
    let se = start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/iocds/A1/source", source),
    )
    .unwrap();
    let dir = scratch("iocds");
    let r = run(&se, &["iocds", "MVS1", "--plain"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "A0\t-\tno\tno\t-\t-\t-\n\
             A1\t-\tno\tno\t-\t-\t-\n\
             A2\t-\tno\tno\t-\t-\t-\n\
             A3\t-\tno\tno\t-\t-\t-\n"
        ),
        "{}",
        r.err
    );
    let r = run(&se, &["iocds", "MVS1", "source", "get", "A1"]);
    assert_eq!((r.code, r.out.as_str()), (0, source), "{}", r.err);
    assert_eq!(r.err, etag_line(&se, "MVS1/iocds/A1/source"));
    std::fs::write(dir.join("a2.iocp"), source).unwrap();
    let r = run_at(
        &se,
        &[
            "iocds", "MVS1", "source", "put", "A2", "a2.iocp", "--create",
        ],
        &dir,
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: the IOCP source of slot A2 created\n"),
        "{}",
        r.err
    );
    let put = &sent(&se, "putIocpSource")[0];
    assert_eq!(put.head.headers.get("content-type"), Some("text/plain"));
    // Checked: the report, nothing written.
    let r = run(&se, &["iocds", "MVS1", "build", "A1", "--check"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.starts_with("job 1 succeeded: buildIocds"),
        "{}",
        r.out
    );
    assert!(
        r.out.ends_with(
            "return code 0\nIOCP report of IOCDS slot A1 (MVS1IO)\n2 cards read, return code 0\n"
        ),
        "{}",
        r.out
    );
    assert_eq!(
        bodies(&se, "buildIocds"),
        [serde_json::json!({"check": true})]
    );
    let r = run(&se, &["iocds", "MVS1", "report", "A1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    // Built: its report and its IOCDS.
    let r = run(&se, &["iocds", "MVS1", "build", "A1", "--plain"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run(&se, &["iocds", "MVS1", "report", "A1"]);
    assert_eq!(
        (r.code, r.out.as_str(), r.err.as_str()),
        (
            0,
            "IOCP report of IOCDS slot A1 (MVS1IO)\n2 cards read, return code 0\n",
            ""
        )
    );
    let r = run(&se, &["iocds", "MVS1", "data", "A1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.starts_with("[generated]\nformat = 1\n"), "{}", r.out);
    let r = run(&se, &["iocds", "MVS1", "data", "A1", "--json"]);
    assert!(
        r.json()["result"]
            .as_str()
            .is_some_and(|t| t.contains("name = \"MVS1IO\"")),
        "{}",
        r.out
    );
    let r = run(&se, &["iocds", "MVS1", "get", "A1"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("name             MVS1IO\n"), "{}", r.out);
    assert!(r.out.contains("current          yes\n"), "{}", r.out);
    let tag = r.err.strip_prefix("etag ").unwrap().trim_end().to_owned();
    // Protected: not erased; unprotected: erased, the source kept.
    let r = run(&se, &["iocds", "MVS1", "protect", "A1", "on"]);
    assert_eq!(r.code, 2, "{}", r.err);
    let r = run(
        &se,
        &["iocds", "MVS1", "protect", "A1", "on", "--if-match", &tag],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("write-protected  yes\n"), "{}", r.out);
    assert_eq!(
        bodies(&se, "changeIocdsSlot"),
        [serde_json::json!({"write_protected": true})]
    );
    let tag = r.err.strip_prefix("etag ").unwrap().trim_end().to_owned();
    let r = run(&se, &["iocds", "MVS1", "erase", "A1", "--if-match", &tag]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("409 write-protected"), "{}", r.err);
    let r = run(
        &se,
        &["iocds", "MVS1", "protect", "A1", "off", "--if-match", &tag],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let tag = r.err.strip_prefix("etag ").unwrap().trim_end().to_owned();
    let r = run(&se, &["iocds", "MVS1", "erase", "A1", "--if-match", &tag]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: the IOCDS of slot A1 erased, its source kept\n"),
        "{}",
        r.err
    );
    let r = run(&se, &["iocds", "MVS1", "report", "A1"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(se.world().files.contains_key("MVS1/iocds/A1/source"));
    // A slot without a source is not built; options not of the verb.
    let r = run(&se, &["iocds", "MVS1", "build", "A3"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("404 not-found"), "{}", r.err);
    // A source with errors: its check ends with exit code 1, the report
    // written (N2 to D246 step 3); its build fails and names the command
    // that gives the report (N3).
    se.world().files.insert(
        "MVS1/iocds/A3/source".into(),
        "         ID    MSG1='BAD'\nERROR CARD\n".into(),
    );
    let r = run(&se, &["iocds", "MVS1", "build", "A3", "--check"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.out
            .contains("\nreturn code 8\nIOCP report of IOCDS slot A3 (BAD)\n")
            && r.out
                .ends_with("card 2: ERROR CARD: an error\n2 cards read, return code 8\n"),
        "{}",
        r.out
    );
    assert_eq!(
        r.err,
        "ferritectl: IOCP return code 8: the source has errors\n"
    );
    let r = run(&se, &["iocds", "MVS1", "build", "A3", "--json"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let error = r.json()["error"].as_str().unwrap().to_owned();
    assert!(
        error.contains("IOCDS A3 has errors: it was not built")
            && error.ends_with("; the report: ferritectl iocds MVS1 build A3 --check"),
        "{error}"
    );
    for args in [
        &["iocds", "MVS1", "erase", "A1", "--check"][..],
        &["iocds", "MVS1", "build", "A1", "--create"],
        &[
            "iocds",
            "MVS1",
            "protect",
            "A1",
            "maybe",
            "--if-match",
            "\"1\"",
        ],
        &["iocds", "MVS1", "source", "A1"],
    ] {
        let r = run(&se, args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ETag of the fake SE's medium `path` of `library`.
fn medium_tag(se: &FakeSe, library: MediaLibrary, path: &str) -> String {
    se.world()
        .media
        .iter()
        .find(|m| m.library == library && m.path == path)
        .map(FakeMedium::etag)
        .expect("the medium")
}

/// `media` (D246 step 4): the libraries listed; a file downloaded into a
/// new file here, its ETag on standard error; a file uploaded with
/// `If-None-Match: *` or the ETag given, its body after the SE's `100
/// Continue` and never for a refusal; and a file deleted with its ETag.
#[test]
fn the_media_listed_read_stored_and_deleted() {
    let mut w = World::default().with_cpc("MVS1", 1);
    let mut attached = FakeMedium::of_cpc("MVS1", "mvs/WORK01.cckd", b"work");
    attached.in_use_by.push(InUse {
        cpc: "MVS1".into(),
        device: DeviceNumber("0A1".into()),
    });
    let mut held = FakeMedium::shared("tapes/HELD.aws", b"held");
    held.locked = true;
    w.media.extend([
        FakeMedium::shared("tapes/T1.aws", b"tape"),
        FakeMedium::of_cpc("MVS1", "mvs/MVSRES.cckd", b"volume"),
        attached,
        held,
    ]);
    let se = start(w).unwrap();
    let dir = scratch("media");
    let r = run(&se, &["media", "MVS1"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "LIBRARY  PATH             KIND  SIZE  MODIFIED              IN USE\n\
             cpc      mvs/MVSRES.cckd  dasd  6     2026-12-14T12:00:00Z  -\n\
             cpc      mvs/WORK01.cckd  dasd  4     2026-12-14T12:00:00Z  MVS1 0A1\n\
             shared   tapes/HELD.aws   tape  4     2026-12-14T12:00:00Z  locked\n\
             shared   tapes/T1.aws     tape  4     2026-12-14T12:00:00Z  -\n"
        ),
        "{}",
        r.err
    );
    let r = run(&se, &["media", "MVS1", "list", "shared", "--plain"]);
    let t1 = medium_tag(&se, MediaLibrary::Shared, "tapes/T1.aws");
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out.lines().nth(1),
        Some(
            format!("shared\ttapes/T1.aws\ttape\t4\t2026-12-14T12:00:00Z\t{t1}\t-\t-\t-").as_str()
        )
    );
    assert_eq!(
        sent(&se, "listMedia")[1].head.target,
        "/api/v1/cpcs/MVS1/media?library=shared"
    );

    // The library of the CPC's image: the SE's 404 with no system put on
    // the CPC, then its shadow files with their bases in `shared`.
    let list = ["media", "MVS1", "list", "image"];
    let r = run(&se, &list);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.contains("404 not-found: no image library"),
        "{}",
        r.err
    );
    {
        let mut w = se.world();
        for i in w.cpcs[0].images.iter_mut().flatten() {
            i.system = Some("mvsce".into());
        }
        let mut shadow = FakeMedium::of_image("MVS1", "dasd/res_1.cckd", b"delta");
        shadow.kind = MediaKind::Shadow;
        shadow.base = Some("mvsce/res.cckd".into());
        w.media.push(shadow);
    }
    let r = run(&se, &list);
    assert_eq!(
        r.out.lines().nth(1),
        Some(
            "image    dasd/res_1.cckd  shadow of shared/mvsce/res.cckd  5     \
             2026-12-14T12:00:00Z  -"
        ),
        "{}",
        r.err
    );
    // One whose base is the image's own.
    {
        let mut w = se.world();
        let shadow = w.media.iter_mut().find(|m| m.path == "dasd/res_1.cckd");
        let shadow = shadow.unwrap();
        shadow.base = Some("bases/res.cckd".into());
        shadow.base_library = Some(MediaLibrary::Image);
    }
    let r = run(&se, &list);
    assert!(r.out.contains("shadow of bases/res.cckd  5"), "{}", r.out);
    let r = run(&se, &["media", "MVS1", "list", "image", "--plain"]);
    assert!(r.out.ends_with("\tbases/res.cckd\timage\n"), "{}", r.out);
    let get = [
        "media",
        "MVS1",
        "get",
        "image/dasd/res_1.cckd",
        "--out",
        "res_1",
    ];
    let r = run_at(&se, &get, &dir);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(std::fs::read(dir.join("res_1")).unwrap(), b"delta");

    // Downloaded into a new file here, its ETag beside.
    let res = medium_tag(&se, MediaLibrary::Cpc, "mvs/MVSRES.cckd");
    let get = [
        "media",
        "MVS1",
        "get",
        "cpc/mvs/MVSRES.cckd",
        "--out",
        "res.cckd",
    ];
    let r = run_at(&se, &get, &dir);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "MVS1: cpc/mvs/MVSRES.cckd written to res.cckd, 6 bytes\n"
        ),
        "{}",
        r.err
    );
    assert_eq!(r.err, format!("etag {res}\n"));
    assert_eq!(std::fs::read(dir.join("res.cckd")).unwrap(), b"volume");
    // Not over a file here: nothing sent.
    let r = run_at(&se, &get, &dir);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("res.cckd exists"), "{}", r.err);
    assert_eq!(
        sent(&se, "downloadMedium").len(),
        2,
        "one for each file above"
    );
    // A volume a CPC writes: the SE's 409, no file left.
    let r = run_at(
        &se,
        &[
            "media",
            "MVS1",
            "get",
            "cpc/mvs/WORK01.cckd",
            "--out",
            "w",
            "--json",
        ],
        &dir,
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert_eq!(r.json()["problem"]["type"], "urn:ferrite:problem:in-use");
    assert!(!dir.join("w").exists());

    // Uploaded: a new file, then over it with its ETag.
    std::fs::write(dir.join("new.aws"), b"a new tape").unwrap();
    let put = |write: &[&str]| {
        let mut args = vec!["media", "MVS1", "put", "shared/tapes/NEW.aws", "new.aws"];
        args.extend(write);
        run_at(&se, &args, &dir)
    };
    let r = put(&["--create"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: shared/tapes/NEW.aws created, 10 bytes\n"),
        "{}",
        r.err
    );
    let new = medium_tag(&se, MediaLibrary::Shared, "tapes/NEW.aws");
    assert_eq!(r.err, format!("etag {new}\n"));
    let seen = &sent(&se, "uploadMedium")[0];
    assert_eq!(seen.head.headers.get("if-none-match"), Some("*"));
    assert_eq!(seen.head.headers.get("expect"), Some("100-continue"));
    assert_eq!(seen.head.headers.get("content-length"), Some("10"));
    assert_eq!(seen.body, b"a new tape");
    // Refused before its body: the body never sent.
    let r = put(&["--create", "--json"]);
    assert_eq!(
        (r.code, r.json()["status"].as_u64()),
        (1, Some(412)),
        "{}",
        r.err
    );
    assert!(sent(&se, "uploadMedium")[1].body.is_empty());
    std::fs::write(dir.join("new.aws"), b"tape 2").unwrap();
    let r = put(&["--if-match", &new, "--plain"]);
    assert_eq!((r.code, r.out.as_str()), (0, "stored\t6\n"), "{}", r.err);
    assert_eq!(
        sent(&se, "uploadMedium")[2].head.headers.get("if-match"),
        Some(new.as_str())
    );
    let new = medium_tag(&se, MediaLibrary::Shared, "tapes/NEW.aws");
    // A file that cannot be read, or none of the two: nothing sent.
    for args in [
        &[
            "media",
            "MVS1",
            "put",
            "shared/x.aws",
            "nosuch.aws",
            "--create",
        ][..],
        &["media", "MVS1", "put", "shared/x.aws", ".", "--create"],
        &["media", "MVS1", "put", "shared/x.aws", "new.aws"],
    ] {
        let r = run_at(&se, args, &dir);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
        assert!(r.err.contains("nothing sent"), "{args:?}: {}", r.err);
    }
    assert_eq!(sent(&se, "uploadMedium").len(), 3);

    // Deleted with its ETag.
    let r = run(
        &se,
        &[
            "media",
            "MVS1",
            "delete",
            "shared/tapes/NEW.aws",
            "--if-match",
            &new,
        ],
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "MVS1: shared/tapes/NEW.aws deleted\n"),
        "{}",
        r.err
    );
    assert!(!se.world().media.iter().any(|m| m.path == "tapes/NEW.aws"));
    let r = run(
        &se,
        &[
            "media",
            "MVS1",
            "delete",
            "cpc/mvs/WORK01.cckd",
            "--if-match",
            "1",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("refused: 409 in-use"), "{}", r.err);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `dasd` (D246 step 4): a volume made, checked and copied by the SE's
/// jobs, waited for as `activate`'s; a check's exit code after its job.
#[test]
fn the_dasd_jobs() {
    let mut w = World::default().with_cpc("MVS1", 1);
    let mut old = FakeMedium::of_cpc("MVS1", "mvs/OLD.cckd", b"old");
    old.check_code = 4;
    let mut held = FakeMedium::of_cpc("MVS1", "mvs/HELD.cckd", b"held");
    held.locked = true;
    w.media.extend([old, held]);
    let se = start(w).unwrap();
    let r = run(
        &se,
        &[
            "dasd",
            "MVS1",
            "init",
            "cpc/mvs/WORK02.cckd",
            "3390-3",
            "--volser",
            "WORK02",
        ],
    );
    let fields: Vec<&str> = r.out.trim_end().split(' ').collect();
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        fields[..5],
        [
            "job",
            "1",
            "succeeded:",
            "newDasd",
            "/api/v1/cpcs/MVS1/media/files?library=cpc&path=mvs%2FWORK02.cckd"
        ],
        "{}",
        r.out
    );
    assert_eq!(
        bodies(&se, "newDasd")[0],
        serde_json::json!({
            "file": { "library": "cpc", "path": "mvs/WORK02.cckd" },
            "type": "3390-3",
            "volser": "WORK02"
        })
    );
    // The size: blocks for an FBA type, cylinders for a CKD one.
    let r = run(
        &se,
        &[
            "dasd",
            "MVS1",
            "init",
            "shared/F.cfba",
            "3370",
            "9000",
            "--raw",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let r = run(
        &se,
        &[
            "dasd",
            "MVS1",
            "init",
            "cpc/G.cckd",
            "3350",
            "100",
            "--no-wait",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let sent_init = bodies(&se, "newDasd");
    assert_eq!(
        (
            sent_init[1]["blocks"].as_u64(),
            sent_init[1]["raw"].as_bool()
        ),
        (Some(9000), Some(true))
    );
    assert_eq!(sent_init[2]["cylinders"], 100);
    assert!(sent_init[1].get("cylinders").is_none() && sent_init[2].get("blocks").is_none());
    let r = run(
        &se,
        &["dasd", "MVS1", "init", "cpc/mvs/work02.CCKD", "3390-3"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("refused: 409 exists"), "{}", r.err);

    // A check: its exit code after the job's line; a repair.
    let r = run(&se, &["dasd", "MVS1", "check", "cpc/mvs/OLD.cckd"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.ends_with("\nexit code 4 (warnings)\n"), "{}", r.out);
    let r = run(
        &se,
        &[
            "dasd",
            "MVS1",
            "check",
            "cpc/mvs/OLD.cckd",
            "--repair",
            "--plain",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.ends_with("\ncheck\t4\twarnings\tyes\n"), "{}", r.out);
    assert_eq!(bodies(&se, "checkDasd")[1]["repair"], true);
    let r = run(
        &se,
        &["dasd", "MVS1", "check", "cpc/mvs/OLD.cckd", "--json"],
    );
    assert_eq!(r.json()["result"]["result"]["exit_code"], 0);
    // A volume locked, not checked: exit code 1 (N2 to D246 step 3), as
    // for a check that found errors.
    let r = run(&se, &["dasd", "MVS1", "check", "cpc/mvs/HELD.cckd"]);
    assert!(r.out.ends_with("\nexit code 12 (locked)\n"), "{}", r.out);
    assert_eq!(
        (r.code, r.err.as_str()),
        (1, "ferritectl: the check's exit code 12 (locked)\n")
    );
    let r = run(
        &se,
        &[
            "dasd",
            "MVS1",
            "check",
            "cpc/mvs/OLD.cckd",
            "--shadow",
            "cpc/mvs/OLD.cckd_*",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        bodies(&se, "checkDasd").last().unwrap()["shadow"],
        serde_json::json!({ "library": "cpc", "path": "mvs/OLD.cckd_*" })
    );

    // A copy into another format; the target never written over.
    let copy = [
        "dasd",
        "MVS1",
        "copy",
        "cpc/mvs/OLD.cckd",
        "shared/NEW.cckd64",
        "--format",
        "cckd64",
    ];
    let r = run(&se, &copy);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(bodies(&se, "copyDasd")[0]["format"], "cckd64");
    assert!(se.world().media.iter().any(|m| m.path == "NEW.cckd64"));
    let r = run(&se, &copy);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("refused: 409 exists"), "{}", r.err);
}

/// `dumps` (D246 step 4): the dumps the SE keeps, and one read into new
/// files here as `do <cpc> dump FILE` writes them, or one part alone.
#[test]
fn the_dumps_listed_and_read() {
    let mut w = World::default().with_cpc("MVS1", 1);
    w.machines[0].dumps.extend([
        FakeDump {
            id: "wait-001".into(),
            reason: DumpReason::DisabledWait,
            storage: vec![0xEE; 2048],
            keys: vec![0x10],
            cpus: "CPU 0 PSW 000A0000 00000BAD\n".into(),
            trace: Some("a trace\n".into()),
        },
        FakeDump {
            id: "dump-001".into(),
            reason: DumpReason::Operator,
            storage: vec![0xAB; 4096],
            keys: vec![0x00, 0x10],
            cpus: "CPU 0 PSW 0000000000000000 prefix 00000000\n".into(),
            trace: None,
        },
    ]);
    let se = start(w).unwrap();
    let dir = scratch("dumps");
    let r = run(&se, &["dumps", "MVS1"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "DUMP      TIME                  REASON         SIZE\n\
             dump-001  2026-12-14T12:00:00Z  operator       4096\n\
             wait-001  2026-12-14T12:00:00Z  disabled-wait  2048\n"
        ),
        "{}",
        r.err
    );
    let r = run_at(
        &se,
        &["dumps", "MVS1", "get", "dump-001", "--out", "d1"],
        &dir,
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "dump-001 written to\n\
             d1  4096 bytes (storage)\n\
             d1.keys  2 bytes (keys)\n\
             d1.txt  43 bytes (cpus)\n"
        ),
        "{}",
        r.err
    );
    assert_eq!(std::fs::read(dir.join("d1")).unwrap(), vec![0xAB; 4096]);
    assert!(!dir.join("d1.trace").exists());
    let r = run_at(
        &se,
        &[
            "dumps", "MVS1", "get", "wait-001", "--out", "w.trace", "--part", "trace",
        ],
        &dir,
    );
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, "wait-001's trace written to w.trace, 8 bytes\n"),
        "{}",
        r.err
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("w.trace")).unwrap(),
        "a trace\n"
    );
    // No trace without compares: the SE's 404, no file.
    let r = run_at(
        &se,
        &[
            "dumps", "MVS1", "get", "dump-001", "--out", "t", "--part", "trace",
        ],
        &dir,
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(!dir.join("t").exists());
    // Not over a file here: nothing sent.
    let before = sent(&se, "getDumpPart").len();
    for args in [
        &["dumps", "MVS1", "get", "dump-001", "--out", "d1"][..],
        &[
            "dumps", "MVS1", "get", "dump-001", "--out", "d1", "--part", "keys",
        ],
        &["dumps", "MVS1", "get", "dump-001", "--out", "none/d"],
    ] {
        let r = run_at(&se, args, &dir);
        assert_eq!(r.code, 2, "{args:?}: {}", r.err);
    }
    assert_eq!(sent(&se, "getDumpPart").len(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every operation of the SE API is reached by a command of ferritectl
/// (D246 Q5), but the TN3270 tunnel, a 3270 terminal's (the HMC's
/// window's until D250).
#[test]
fn every_operation_is_reached_by_a_command() {
    // `events`: by its own tests above; the tunnel: by no command. The
    // release's fetch is described in draft.13 and gains its command with
    // the step that builds it (D247 step 5e); the check below fails once a
    // command reaches it, to take it off this list.
    const ELSEWHERE: &[&str] = &["events", "tn3270Tunnel"];
    let reached: &[(&[&str], &[&str])] = &[
        (&["version"], &["getVersion"]),
        (&["host"], &["getHost"]),
        (&["list"], &["listCpcs"]),
        (&["status", "MVS1"], &["getCpc"]),
        (&["lockout", "MVS1", "off"], &["changeCpcSettings"]),
        (&["activate", "MVS1"], &["activate"]),
        (&["images", "MVS1"], &["listImages"]),
        (&["systems"], &["listSystems"]),
        (&["systems", "MVS1", "fetch", "mvsce"], &["fetchRelease"]),
        (&["images", "MVS1", "check", "mvsce"], &["checkSystem"]),
        (&["images", "MVS1", "new", "mvsce"], &["addImage"]),
        (&["images", "MVS1", "remove", "MVSCE"], &["removeImage"]),
        (&["do", "MVS1", "status"], &["getImage"]),
        (&["load", "MVS1"], &["load"]),
        (&["do", "MVS1", "stop"], &["stop"]),
        (&["do", "MVS1", "start", "1"], &["start"]),
        (&["do", "MVS1", "restart", "1"], &["restart"]),
        (&["do", "MVS1", "interrupt", "1"], &["interrupt"]),
        (&["do", "MVS1", "stop", "1"], &["stop"]),
        (
            &["do", "MVS1", "store", "status", "cpu", "1"],
            &["storeStatus"],
        ),
        (&["do", "MVS1", "checkstop", "1"], &["checkstop"]),
        (&["do", "MVS1", "reset", "normal"], &["reset"]),
        (&["cpus", "MVS1"], &["listCpus"]),
        (&["do", "MVS1", "display", "cpu", "1"], &["getCpu"]),
        (&["do", "MVS1", "display", "psw"], &["displayRegisters"]),
        (
            &["do", "MVS1", "alter", "gpr", "1", "00000001"],
            &["alterRegisters"],
        ),
        (
            &["do", "MVS1", "display", "storage", "absolute", "0", "10"],
            &["displayStorage"],
        ),
        (
            &["do", "MVS1", "alter", "storage", "absolute", "0", "00"],
            &["alterStorage"],
        ),
        (
            &["do", "MVS1", "display", "key", "0", "1"],
            &["displayKeys"],
        ),
        (&["do", "MVS1", "alter", "key", "0", "00"], &["alterKeys"]),
        (&["do", "MVS1", "dump", "core"], &["dump", "getDumpPart"]),
        (&["do", "MVS1", "compare"], &["listCompares"]),
        (
            &["do", "MVS1", "compare", "instruction", "1000"],
            &["setCompare"],
        ),
        (&["do", "MVS1", "compare", "off", "1"], &["clearCompare"]),
        (&["do", "MVS1", "compare", "off", "all"], &["clearCompares"]),
        (&["do", "MVS1", "rate", "process"], &["setRate"]),
        (&["do", "MVS1", "display", "trace"], &["displayTrace"]),
        (&["do", "MVS1", "script", "ipl.script"], &["runScript"]),
        (&["consoles", "MVS1"], &["listConsoles"]),
        (&["do", "MVS1", "/D", "T"], &["consoleInput"]),
        (&["do", "MVS1", "cancel"], &["consoleCancel"]),
        (&["console", "MVS1"], &["consoleOutput"]),
        (&["devices", "MVS1"], &["listDevices"]),
        (&["devices", "MVS1", "00C"], &["getDevice"]),
        (&["do", "MVS1", "mount", "00C", "a.jcl"], &["mount"]),
        (&["do", "MVS1", "unmount", "00C"], &["unmount"]),
        (&["do", "MVS1", "offload", "190"], &["offload"]),
        (&["do", "MVS1", "fault", "190"], &["listFaults"]),
        (
            &["do", "MVS1", "fault", "190", "0", "0", "ha", "temporary"],
            &["setFault"],
        ),
        (&["do", "MVS1", "fault", "190", "clear"], &["clearFaults"]),
        (&["messages", "MVS1"], &["listHardwareMessages"]),
        (
            &["messages", "MVS1", "delete", "1"],
            &["deleteHardwareMessage"],
        ),
        (&["log", "MVS1"], &["getLog"]),
        (&["jobs"], &["listJobs"]),
        (&["job", "1"], &["getJob"]),
        (&["cancel", "1"], &["cancelJob"]),
        (&["do", "MVS1", "quit", "force"], &["powerOff"]),
        (&["power-on", "MVS1"], &["powerOn"]),
        (&["por", "MVS1"], &["powerOnReset"]),
        (&["deactivate", "MVS1", "--force"], &["deactivate"]),
        (&["config", "MVS1"], &["getConfiguration"]),
        (
            &["config", "MVS1", "put", "f.toml", "--if-match", "1"],
            &["putConfiguration"],
        ),
        (&["profile", "MVS1", "list", "reset"], &["listProfiles"]),
        (&["profile", "MVS1", "get", "reset", "x"], &["getProfile"]),
        (
            &["profile", "MVS1", "put", "reset", "x", "f.toml", "--create"],
            &["putProfile"],
        ),
        (
            &["profile", "MVS1", "delete", "reset", "x", "--if-match", "1"],
            &["deleteProfile"],
        ),
        (&["iocds", "MVS1"], &["listIocds"]),
        (&["iocds", "MVS1", "get", "A0"], &["getIocdsSlot"]),
        (
            &["iocds", "MVS1", "protect", "A0", "on", "--if-match", "1"],
            &["changeIocdsSlot"],
        ),
        (
            &["iocds", "MVS1", "erase", "A0", "--if-match", "1"],
            &["eraseIocds"],
        ),
        (
            &["iocds", "MVS1", "source", "get", "A0"],
            &["getIocpSource"],
        ),
        (
            &["iocds", "MVS1", "source", "put", "A0", "f.toml", "--create"],
            &["putIocpSource"],
        ),
        (&["iocds", "MVS1", "build", "A0"], &["buildIocds"]),
        (&["iocds", "MVS1", "report", "A0"], &["getIocpReport"]),
        (&["iocds", "MVS1", "data", "A0"], &["getIocds"]),
        (&["devmap", "MVS1"], &["getDeviceMap"]),
        (
            &["devmap", "MVS1", "put", "f.toml", "--if-match", "1"],
            &["putDeviceMap"],
        ),
        (
            &["devmap", "MVS1", "entry", "get", "00C"],
            &["getDeviceMapEntry"],
        ),
        (
            &[
                "devmap", "MVS1", "entry", "put", "00C", "f.toml", "--create",
            ],
            &["putDeviceMapEntry"],
        ),
        (
            &[
                "devmap",
                "MVS1",
                "entry",
                "delete",
                "00C",
                "--if-match",
                "1",
            ],
            &["deleteDeviceMapEntry"],
        ),
        (&["media", "MVS1"], &["listMedia"]),
        (
            &["media", "MVS1", "get", "cpc/a.cckd", "--out", "a.out"],
            &["downloadMedium"],
        ),
        (
            &["media", "MVS1", "put", "cpc/b.cckd", "f.toml", "--create"],
            &["uploadMedium"],
        ),
        (
            &["media", "MVS1", "delete", "cpc/b.cckd", "--if-match", "1"],
            &["deleteMedium"],
        ),
        (
            &["dasd", "MVS1", "init", "cpc/c.cckd", "3390"],
            &["newDasd"],
        ),
        (&["dasd", "MVS1", "check", "cpc/a.cckd"], &["checkDasd"]),
        (
            &["dasd", "MVS1", "copy", "cpc/a.cckd", "cpc/d.cckd"],
            &["copyDasd"],
        ),
        (&["dumps", "MVS1"], &["listDumps"]),
        (
            &[
                "dumps", "MVS1", "get", "dump-001", "--out", "d", "--part", "keys",
            ],
            &["getDumpPart"],
        ),
    ];
    let mut w = World::default()
        .with_cpc("MVS1", 2)
        .with_device("MVS1", device("00C", "2540R"))
        .with_device("MVS1", device("190", "3350"));
    w.media.push(FakeMedium::of_cpc("MVS1", "a.cckd", b"a"));
    let se = start(w).unwrap();
    se.world()
        .hardware_message("MVS1", "FE0101W", Severity::Warning, "a disk is slow");
    let dir = scratch("reached");
    std::fs::write(dir.join("f.toml"), "a = 1\n").unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (args, operations) in reached {
        let before = se.seen().len();
        let r = run_at(&se, args, &dir);
        let sent: Vec<&str> = se.seen()[before..]
            .iter()
            .filter_map(|s| s.operation)
            .collect();
        for operation in *operations {
            assert!(
                sent.contains(operation),
                "{args:?} did not send {operation}: {sent:?}; {}",
                r.err
            );
        }
        seen.extend(sent);
    }
    let _ = std::fs::remove_dir_all(&dir);
    let all: std::collections::BTreeSet<&str> =
        ferrite_se_api::OPERATIONS.iter().map(|o| o.id).collect();
    let later: std::collections::BTreeSet<&str> = ELSEWHERE.iter().copied().collect();
    assert!(later.is_subset(&all), "{:?}", later.difference(&all));
    assert!(seen.is_disjoint(&later), "{:?}", seen.intersection(&later));
    let missing: Vec<_> = all
        .difference(&seen)
        .filter(|o| !later.contains(*o))
        .collect();
    assert!(missing.is_empty(), "reached by no command: {missing:?}");
}
