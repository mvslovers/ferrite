//! `ferrite run --api` (D229 step 3e): the SE API over the CPC of the
//! run. The Support Element of crates/se-server serves it within the
//! run's process, on threads of its own, beside the run's own service
//! element: both give the CPC orders, numbered by one counter, and both
//! hear its events. The run carries out a DIAGNOSE X'008' as without the
//! API, and the SE never hears of one; the CPC has the power-on reset of
//! the run's start, so the SE gives it none; a power-off through the API
//! ends the run as `quit force` does.

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ferrite_control::{Cpc, Event, Order, Refused, Reply, ReplyKind};
use ferrite_cpc::Input;
use ferrite_se::config::CpcDirectory;
use ferrite_se_server::{Config, Link, Running, Se, Server, StartError, Started, Starter, WITHIN};

use crate::inprocess::InProcess;
use crate::message::Message;

/// What the SE's power-off of the CPC reported: its messages, and whether
/// a medium could not take its changes.
#[derive(Clone, Debug, Default)]
pub struct PoweredOff {
    /// The power-off's messages.
    pub messages: Vec<Message>,
    /// A medium could not take its changes.
    pub failed: bool,
}

/// Set once the SE has powered the CPC off; the run then ends.
pub type Off = Arc<Mutex<Option<PoweredOff>>>;

/// The run's CPC as the SE has it: its orders go to the CPC within this
/// process, whose connection is never lost; the reply to a power-off
/// tells the run's loop, which then ends.
struct Shared {
    cpc: Arc<InProcess>,
    off: Off,
    /// The run's inputs, which the power-off wakes.
    wake: Sender<Input>,
}

impl Cpc for Shared {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let reply = self.cpc.order(order);
        if let Ok(Reply {
            kind: ReplyKind::PoweredOff { messages, failed },
            ..
        }) = &reply
        {
            *self.off.lock().unwrap_or_else(PoisonError::into_inner) = Some(PoweredOff {
                messages: messages.clone(),
                failed: *failed,
            });
            // An input the loop passes over: it finds the CPC powered
            // off before it takes the input.
            let _ = self.wake.send(Input::Order);
        }
        reply
    }
}

impl Link for Shared {
    fn lost(&self) -> bool {
        false
    }
}

/// How the SE comes to the run's CPC: it is there from the SE's start,
/// once; a CPC of the SE's own power-on reset is not.
struct Within {
    found: Mutex<Option<Started>>,
    orders: Arc<AtomicU64>,
}

impl Starter for Within {
    fn find(&self) -> Option<Started> {
        self.found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn start(&self, _: &str, _: Option<&str>, _: &dyn Fn() -> bool) -> Result<Started, StartError> {
        Err(StartError::Failed(WITHIN.into()))
    }

    fn within(&self) -> bool {
        true
    }

    fn orders(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.orders)
    }
}

/// The run's CPC for its SE.
pub struct Run {
    /// The CPC.
    pub cpc: Arc<InProcess>,
    /// Its events for the SE, a DIAGNOSE X'008' not among them.
    pub events: Receiver<Event>,
    /// The counter of the orders, the next one's, which the run's own
    /// service element shares.
    pub orders: Arc<AtomicU64>,
    /// Set by the SE's power-off.
    pub off: Off,
    /// The run's inputs.
    pub wake: Sender<Input>,
}

/// What the SE API's start does with its token (D248).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenStart {
    /// A new token replaces the one kept (`--new-token`).
    pub new: bool,
    /// FE0840I shows the token itself, not only its file: standard error
    /// is a terminal.
    pub show: bool,
}

/// Binds the SE API of the CPC directory `dir` over the run's CPC, as
/// `ferrite se` does ([`Server::bind`]): `[se] listen`, `[se] host_names`
/// and `[se] allow_origins`, `run/se.port` for port 0, and its token as `token`
/// says. The messages of its start, FE0801I or FE0802W, then FE0840I;
/// FE0803E if it cannot listen, FE0841E if its token file is bad, FE0843E
/// if another SE runs for the CPC directory. The SE is recorded for the
/// user's programs while the run lasts (D251 M2).
pub fn bind(
    dir: &CpcDirectory,
    run: Run,
    token: TokenStart,
) -> Result<(Server, Vec<Message>), Message> {
    let commit = crate::version::COMMIT;
    let mut config = Config::of(
        dir,
        crate::version::PACKAGE,
        (commit != "unknown").then_some(commit),
    );
    config.settings = ferrite_system::storage::settings();
    config.new_token = token.new;
    config.show_token = token.show;
    config.records = ferrite_system::places::run(ferrite_system::places::env);
    let Run {
        cpc,
        events,
        orders,
        off,
        wake,
    } = run;
    let starter = Within {
        found: Mutex::new(Some(Started {
            cpc: Arc::new(Shared { cpc, off, wake }),
            events,
            process: None,
        })),
        orders,
    };
    Server::bind(&config, Box::new(starter))
}

/// How long the end of the run waits for the SE's power off to end its
/// job.
pub const SETTLE: Duration = Duration::from_secs(5);

/// The SE that serves the API.
pub struct Serving(Arc<Se>, Arc<Running>);

impl Serving {
    /// The run loaded its CPC with the load profile `profile`, at its
    /// start or by its operator: the SE's image shows where the system
    /// came from (`loaded_from`).
    pub fn loaded(&self, profile: &str) {
        self.0.loaded_by_run(profile);
    }

    /// Waits up to [`SETTLE`] for the SE's power off to end, its job's
    /// end published, so that the run does not end before it, and removes
    /// the SE's record: the run ends.
    pub fn settle(&self) {
        self.0.settled(SETTLE);
        self.1.end();
    }
}

/// Serves the SE API on a thread of its own until the run ends.
pub fn serve(server: Server) -> Result<Serving, String> {
    let (se, running) = (Arc::clone(server.se()), Arc::clone(server.running()));
    std::thread::Builder::new()
        .name("se".into())
        .spawn(move || server.serve())
        .map(|_| Serving(se, running))
        .map_err(|e| format!("the SE's thread: {e}"))
}
