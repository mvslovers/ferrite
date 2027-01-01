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
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ferrite_control::{Cpc, Event, Order, OrderKind, Refused, Reply, ReplyKind};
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

/// The SE's power-off of the CPC: the run ends once it is done.
#[derive(Debug, Default)]
pub struct Off {
    state: Mutex<OffState>,
    told: Condvar,
}

/// How far the SE's power-off is.
#[derive(Debug, Default)]
struct OffState {
    /// The order is out at the CPC, or its reply not told yet.
    out: bool,
    /// What it reported, until the run takes it.
    done: Option<PoweredOff>,
}

impl Off {
    fn state(&self) -> MutexGuard<'_, OffState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The SE is about to give the order.
    pub fn begins(&self) {
        self.state().out = true;
    }

    /// The CPC has replied: what it reported, none if it refused.
    pub fn ends(&self, done: Option<PoweredOff>) {
        let mut state = self.state();
        state.out = false;
        if done.is_some() {
            state.done = done;
        }
        self.told.notify_all();
    }

    /// Whether the SE has powered the CPC off.
    pub fn is_done(&self) -> bool {
        self.state().done.is_some()
    }

    /// What the power-off reported, if it is done, taken.
    pub fn take(&self) -> Option<PoweredOff> {
        self.state().done.take()
    }

    /// The same for a run whose own power-off the CPC refused, as it was
    /// off already: the SE's order that did it has its reply, which may not
    /// be told here yet.
    pub fn take_told(&self) -> Option<PoweredOff> {
        let state = self.state();
        let mut state = self
            .told
            .wait_while(state, |s| s.out)
            .unwrap_or_else(PoisonError::into_inner);
        state.done.take()
    }
}

/// The run's CPC as the SE has it: its orders go to the CPC within this
/// process, whose connection is never lost; the reply to a power-off
/// tells the run's loop, which then ends.
struct Shared {
    cpc: Arc<dyn Cpc + Send + Sync>,
    off: Arc<Off>,
    /// The run's inputs, which the power-off wakes.
    wake: Sender<Input>,
}

impl Cpc for Shared {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        if !matches!(order.kind, OrderKind::PowerOff) {
            return self.cpc.order(order);
        }
        self.off.begins();
        let reply = self.cpc.order(order);
        let done = match reply.as_ref().map(|r| &r.kind) {
            Ok(ReplyKind::PoweredOff { messages, failed }) => Some(PoweredOff {
                messages: messages.clone(),
                failed: *failed,
            }),
            _ => None,
        };
        let off = done.is_some();
        self.off.ends(done);
        if off {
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
    pub off: Arc<Off>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Screen;
    use std::sync::mpsc::channel;
    use std::thread;

    /// A CPC whose replies take their time to come to the SE.
    struct Slow(Arc<InProcess>, Sender<()>);

    impl Cpc for Slow {
        fn order(&self, order: Order) -> Result<Reply, Refused> {
            let reply = self.0.order(order);
            let _ = self.1.send(());
            thread::sleep(Duration::from_millis(500));
            reply
        }
    }

    /// The run ends while the SE has powered the CPC off and has not said so
    /// yet: the run's own power-off is refused, and it is the SE's that
    /// counts, not a failure.
    #[test]
    fn a_power_off_of_the_se_that_is_not_told_yet_counts() {
        let d = std::env::temp_dir().join(format!("ferrite-off-{}", std::process::id()));
        std::fs::create_dir_all(d.join("iocds")).unwrap();
        let add = |name: &str, text: &str| std::fs::write(d.join(name), text).unwrap();
        add(
            "cpc.toml",
            "name = \"OFF\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
        );
        add(
            "iocds/A0.iocp",
            " CHPID PATH=((00,0,0)),TYPE=BY\n \
             CNTLUNIT CUNUMBR=00C,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,1))\n \
             IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=00C\n",
        );
        let dir = CpcDirectory::open(&d).unwrap();
        let (cpc, _events) = InProcess::power_on(dir, "default").unwrap();
        let cpc = Arc::new(cpc);
        let (wake, inputs) = channel();
        let mut se = crate::se::Se::new(Arc::clone(&cpc), 1, inputs, Screen::plain());
        let (replied, reply) = channel();
        let shared = Shared {
            cpc: Arc::new(Slow(cpc, replied)),
            off: se.off(),
            wake,
        };
        let failed = thread::scope(|s| {
            s.spawn(|| shared.order(Order::new(1, OrderKind::PowerOff)).unwrap());
            reply.recv().unwrap();
            se.power_off(Box::new(|_| ()))
        });
        std::fs::remove_dir_all(&d).unwrap();
        assert!(!failed);
    }
}
