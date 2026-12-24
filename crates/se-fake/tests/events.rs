//! The fake SE's event stream through se-client: what a subscription
//! gets, a stream resumed after a drop, the two gaps, and the hardware
//! messages with their events.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ferrite_se_api::{
    ActivateRequest, CpcSummary, DeviceNumber, Event, EventType, GapReason, HardwareMessage,
    JobState, Method, ProblemType, Severity, Topic,
};
use ferrite_se_client::{Client, Error, Events, Item, Options, Request, Tcp};
use ferrite_se_fake::{FakeSe, World};

const WAIT: Duration = Duration::from_secs(5);

fn client(se: &FakeSe) -> Client {
    Client::new(
        Arc::new(Tcp::new(se.address())),
        Options {
            token: Some(se.token()),
            read_timeout: WAIT,
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            ..Options::default()
        },
    )
}

fn open(c: &Client, topics: Vec<Topic>) -> (Events, Receiver<Item>) {
    let (tx, rx) = mpsc::channel();
    let events = c
        .events(topics, move |item| {
            let _ = tx.send(item);
        })
        .unwrap();
    (events, rx)
}

/// The next item but drops; the stream's own retries are not the test's.
fn next(rx: &Receiver<Item>) -> Item {
    loop {
        match rx.recv_timeout(WAIT).expect("an item in time") {
            Item::Dropped { .. } => continue,
            item => return item,
        }
    }
}

/// The next event, as its type and number.
fn event(rx: &Receiver<Item>) -> (EventType, u64) {
    match next(rx) {
        Item::Event(e) => (e.kind, e.sequence),
        other => panic!("not an event: {other:?}"),
    }
}

fn subscribed(rx: &Receiver<Item>) -> (u64, String, bool) {
    match next(rx) {
        Item::Subscribed {
            subscribed,
            read_state,
        } => (subscribed.sequence, subscribed.instance, read_state),
        other => panic!("not subscribed: {other:?}"),
    }
}

#[test]
fn a_jobs_events_in_their_order() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    se.world().line("MVS1", "009", "before");
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Status, Topic::Jobs, Topic::Console]);
    // Subscribed at the last event; what came before is the state's.
    assert_eq!(subscribed(&rx), (1, "fake-1".into(), true));
    c.send(
        Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")
            .json(&ActivateRequest::default())
            .unwrap(),
    )
    .unwrap();
    // The start: the busy job's status, the job; its end (the clock
    // settles it without a request): the state, the job.
    assert_eq!(event(&rx), (EventType::Status, 2));
    assert_eq!(event(&rx), (EventType::Job, 3));
    match next(&rx) {
        Item::Event(e) => {
            assert_eq!((e.kind, e.sequence), (EventType::Status, 4));
            let cpc = e.status.unwrap();
            assert_eq!(cpc.busy_job, None);
            assert_eq!(
                cpc.images.unwrap()[0].loaded_from.as_deref(),
                Some("default")
            );
        }
        other => panic!("{other:?}"),
    }
    match next(&rx) {
        Item::Event(e) => {
            assert_eq!(e.sequence, 5);
            assert_eq!(e.job.unwrap().state, JobState::Succeeded);
        }
        other => panic!("{other:?}"),
    }
    se.world().line("MVS1", "009", "IEA101A");
    match next(&rx) {
        Item::Event(e) => {
            assert_eq!((e.kind, e.sequence), (EventType::Console, 6));
            assert_eq!(e.console.unwrap().text, "IEA101A");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_topics_choose_the_events() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let (events, rx) = open(&c, vec![Topic::Console]);
    subscribed(&rx);
    se.world().status("MVS1");
    se.world().line("MVS1", "009", "one");
    assert_eq!(event(&rx), (EventType::Console, 2));
    // A topic the SE does not know: refused, the topics stay.
    events
        .subscribe(vec![Topic::Unknown("weather".into())])
        .unwrap();
    match next(&rx) {
        Item::Refused(e) => {
            assert_eq!(e.frame.as_deref(), Some("subscribe"));
            assert_eq!(e.problem.problem_type(), Some(ProblemType::Invalid));
        }
        other => panic!("{other:?}"),
    }
    events.subscribe(vec![Topic::Status]).unwrap();
    assert!(subscribed(&rx).2);
    se.world().line("MVS1", "009", "two");
    se.world().status("MVS1");
    assert_eq!(event(&rx), (EventType::Status, 4));
    // The console's input is not the fake's yet: refused, as later.
    events
        .console_input(DeviceNumber("009".into()), "D A,L")
        .unwrap();
    match next(&rx) {
        Item::Refused(e) => {
            assert_eq!(e.frame.as_deref(), Some("console-input"));
            assert_eq!(e.problem.problem_type(), Some(ProblemType::Later));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_stream_resumed_gets_what_it_missed() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Console]);
    subscribed(&rx);
    se.world().line("MVS1", "009", "a");
    assert_eq!(event(&rx), (EventType::Console, 1));
    {
        let mut world = se.world();
        se.drop_connections();
        world.line("MVS1", "009", "b");
        world.line("MVS1", "009", "c");
    }
    // Resumed with `since`: no state to read, the lines missed follow.
    assert_eq!(subscribed(&rx), (3, "fake-1".into(), false));
    assert_eq!(event(&rx), (EventType::Console, 2));
    assert_eq!(event(&rx), (EventType::Console, 3));
}

#[test]
fn a_gap_when_the_events_are_gone() {
    let mut world = World::default().with_cpc("MVS1", 1);
    world.events_kept = 2;
    let se = FakeSe::start(world).unwrap();
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Console]);
    subscribed(&rx);
    {
        let mut world = se.world();
        se.drop_connections();
        for text in ["a", "b", "c", "d", "e"] {
            world.line("MVS1", "009", text);
        }
    }
    assert_eq!(subscribed(&rx).0, 5);
    match next(&rx) {
        Item::Gap { sequence, gap } => {
            let gap = gap.unwrap();
            assert_eq!(sequence, 5);
            assert_eq!(
                (gap.reason, gap.from, gap.to),
                (GapReason::Expired, Some(1), Some(3))
            );
        }
        other => panic!("{other:?}"),
    }
    se.world().line("MVS1", "009", "f");
    assert_eq!(event(&rx), (EventType::Console, 6));
}

#[test]
fn a_gap_when_the_se_restarted() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Console]);
    subscribed(&rx);
    se.world().line("MVS1", "009", "a");
    assert_eq!(event(&rx), (EventType::Console, 1));
    {
        let mut world = se.world();
        se.drop_connections();
        world.restart("fake-2");
    }
    assert_eq!(subscribed(&rx), (0, "fake-2".into(), false));
    match next(&rx) {
        Item::Gap { sequence: 0, gap } => {
            assert_eq!(gap.unwrap().reason, GapReason::Instance);
        }
        other => panic!("{other:?}"),
    }
    se.world().line("MVS1", "009", "b");
    assert_eq!(event(&rx), (EventType::Console, 1));
}

/// The next event, whole.
fn whole(rx: &Receiver<Item>) -> Event {
    match next(rx) {
        Item::Event(e) => *e,
        other => panic!("not an event: {other:?}"),
    }
}

/// A hardware message's change: its number added, or deleted.
fn change(rx: &Receiver<Item>) -> (Option<u64>, Option<u64>) {
    let e = whole(rx);
    assert_eq!(e.kind, EventType::HardwareMessage);
    let change = e.hardware_message.expect("a change");
    (change.added.map(|m| m.number), change.deleted)
}

#[test]
fn hardware_messages_are_kept_until_deleted() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1).with_cpc("MVS2", 1)).unwrap();
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Messages, Topic::HardwareMessages]);
    subscribed(&rx);
    // Said as a message, then added with its number.
    let text = "the CPC process ended";
    let one = se
        .world()
        .hardware_message("MVS1", "FE0712E", Severity::Error, text);
    assert_eq!(one, 1);
    let said = whole(&rx);
    assert_eq!(said.kind, EventType::Message);
    assert_eq!(said.message.map(|m| m.id), Some("FE0712E".into()));
    assert_eq!(change(&rx), (Some(1), None));
    se.world()
        .hardware_message("MVS2", "FE0807W", Severity::Warning, "two");
    whole(&rx);
    assert_eq!(change(&rx), (Some(2), None));
    // Each CPC's, oldest first; the summary counts them.
    let list: Vec<HardwareMessage> = c.get("/api/v1/cpcs/MVS1/hardware-messages").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].number, 1);
    assert_eq!(list[0].message.text, text);
    let cpcs: Vec<CpcSummary> = c.get("/api/v1/cpcs").unwrap();
    let counts: Vec<_> = cpcs.iter().map(|s| s.hardware_messages).collect();
    assert_eq!(counts, [Some(1), Some(1)]);
    // Deleted: another CPC's number and one not a number refused.
    let delete = |target: &str| c.send(Request::new(Method::Delete, target));
    match delete("/api/v1/cpcs/MVS1/hardware-messages/2") {
        Err(e @ Error::Status { status: 404, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::NotFound));
        }
        other => panic!("{other:?}"),
    }
    match delete("/api/v1/cpcs/MVS1/hardware-messages/one") {
        Err(e @ Error::Status { status: 422, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::Invalid));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        delete("/api/v1/cpcs/MVS1/hardware-messages/1")
            .unwrap()
            .status,
        204
    );
    assert_eq!(change(&rx), (None, Some(1)));
    let list: Vec<HardwareMessage> = c.get("/api/v1/cpcs/MVS1/hardware-messages").unwrap();
    assert!(list.is_empty());
    // Beyond those kept the oldest goes, with its event; a number is
    // never given twice.
    se.world().hardware_kept = 1;
    let three = se
        .world()
        .hardware_message("MVS1", "FE0809W", Severity::Warning, "three");
    assert_eq!(three, 3);
    whole(&rx);
    assert_eq!(change(&rx), (Some(3), None));
    assert_eq!(change(&rx), (None, Some(2)));
    let list: Vec<HardwareMessage> = c.get("/api/v1/cpcs/MVS2/hardware-messages").unwrap();
    assert!(list.is_empty());
}

/// What a running job does now, in its events and its state, and a
/// console's line that waits for the operator.
#[test]
fn a_running_jobs_progress_and_a_line_for_the_operator() {
    let mut world = World::default().with_cpc("MVS1", 1);
    world.job_time = Duration::from_secs(60);
    let se = FakeSe::start(world).unwrap();
    let c = client(&se);
    let (_events, rx) = open(&c, vec![Topic::Jobs, Topic::Console]);
    assert!(subscribed(&rx).2);
    c.send(
        Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")
            .json(&ActivateRequest::default())
            .unwrap(),
    )
    .unwrap();
    let job = |rx: &Receiver<Item>| match next(rx) {
        Item::Event(e) if e.kind == EventType::Job => e.job.unwrap(),
        other => panic!("not a job's event: {other:?}"),
    };
    assert_eq!(job(&rx).progress.as_deref(), Some("started"));
    // Nothing for a job that does not run.
    se.world().progress("9", "nothing");
    se.world().progress("1", "IPL from 0150");
    let running = job(&rx);
    assert_eq!(running.state, JobState::Running);
    assert_eq!(running.progress.as_deref(), Some("IPL from 0150"));
    let read: ferrite_se_api::Job = c.get("/api/v1/jobs/1").unwrap();
    assert_eq!(read.progress.as_deref(), Some("IPL from 0150"));
    se.world()
        .attention("MVS1", "009", "IEA101A SPECIFY SYSTEM PARAMETERS");
    match next(&rx) {
        Item::Event(e) => {
            assert_eq!(e.kind, EventType::Console);
            let line = e.console.unwrap();
            assert_eq!(line.attention, Some(true));
            assert_eq!(line.device, DeviceNumber("009".into()));
        }
        other => panic!("{other:?}"),
    }
    se.world().end_job("1");
    assert_eq!(job(&rx).state, JobState::Succeeded);
    se.world().progress("1", "too late");
    se.world().line("MVS1", "009", "after");
    match next(&rx) {
        Item::Event(e) => assert_eq!(e.kind, EventType::Console),
        other => panic!("{other:?}"),
    }
}
