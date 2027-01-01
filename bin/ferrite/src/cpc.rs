//! `ferrite cpc <name|cpc-directory>`: the CPC process of the split mode
//! (D229 step 2). It powers the CPC of the directory on by its reset
//! profile ([`InProcess`]), with another IOCDS slot where `--iocds`
//! names one (step 3c), the slot's IOCDS as built with `--as-built`
//! (D242 Q4), and serves it to its service element over the control
//! connection ([`Server`], D229): on a free port of the loopback,
//! written to `run/cpc.port` with the token (Q7) once the power-on reset
//! is done, so that the port's file means that this start's CPC listens.
//! It runs until the service element powers it off; a service element
//! that leaves without a power-off leaves it running, its events kept
//! for the next (Q5).
//!
//! It does not detach itself: detaching is its starter's (D228 Q2), so
//! that a test or a script can end a CPC it started. Its messages go to
//! standard error, as `ferrite run`'s do without the window, the build
//! first (FE0004I): the CPC's messages as it gives them to its service
//! element too, the power-off's among them, and the process's own
//! (FE0714I to FE0717I). The control connection's own messages (FE0701W to
//! FE0707E) go to the service element alone.
//!
//! While a power-off lasts, the process says every 10 seconds that it goes
//! on, with the disk images not closed yet (FE0717I, D240 B3): closing a
//! large compressed volume packs its tracks, and its service element waits
//! for a process that says so rather than kill it, which would leave the
//! images "opened".
//!
//! From its start to its end the process holds `run/cpc.lock` locked: a
//! service element that took it over and is no parent of it sees by the
//! lock when it is gone, its media's locks with it. A second CPC process
//! for the directory does not start.
//!
//! The power-off removes both files before its reply goes out, so that a
//! service element that has the reply finds them gone, and a CPC it starts
//! again writes its own. SIGTERM, SIGHUP, SIGQUIT and Ctrl-C end it as
//! they end `ferrite run` (D183): the CPC is powered off as by its service
//! element, writing and closing the media and removing the files, and the
//! service element connected gets the power-off's messages, then the end
//! of its connection (FE0716I). During that end the first further one
//! names the disk images not closed yet, the next ends the process at
//! once. A process killed, or ended so at once, leaves the files; the next
//! start replaces them, and a starter that finds no CPC answering removes
//! them before it starts one (B1). Such an end does not close the media: a
//! compressed image keeps its option "opened" until the next clean end
//! clears it, as with `ferrite run` (B5). On Windows the process runs
//! detached, without a console (D228 Q2), so only its service element's
//! power-off reaches it there.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_control::files::Files;
use ferrite_control::number::{CPC_ENDS, CPC_POWERING_OFF, CPC_SERVES, CPC_SIGNAL};
use ferrite_control::{
    Cpc, Event, Events, Order, OrderKind, Refused, Reply, ReplyKind, Server, Stopper,
};
use ferrite_cpc::Interrupt;
use ferrite_media::lock::{self, Lock, LockError};
use ferrite_se::config::CpcDirectory;

use crate::SlotChoice;
use crate::ending::{End, Verdict};
use crate::inprocess::InProcess;
use crate::message::{Message, number};

/// How often the process says that its power-off goes on (FE0717I, D240
/// B3): well within the minute without news after which its service
/// element kills it.
const PROGRESS: Duration = Duration::from_secs(10);

/// Says every `every` that the power-off begun at `began` goes on, with
/// the disk images `open` names, until `done` ends.
fn progress(
    every: Duration,
    done: &Receiver<()>,
    began: Instant,
    open: impl Fn() -> Option<String>,
    say: impl Fn(Message),
) {
    while let Err(RecvTimeoutError::Timeout) = done.recv_timeout(every) {
        let seconds = began.elapsed().as_secs();
        say(Message::info(
            CPC_POWERING_OFF,
            match open() {
                Some(images) => format!(
                    "the power-off goes on ({seconds} s), writing and closing the media; disk \
                     images not closed yet: {images}"
                ),
                None => format!("the power-off goes on ({seconds} s); each disk image is closed"),
            },
        ));
    }
}

/// The CPC as its service element orders it: on the reply to the
/// power-off, which ends the CPC, the files are removed before the reply
/// goes out, its messages are shown, and whether a medium could not take
/// its changes is noted. While the power-off lasts, its progress goes to
/// the service element and to standard error ([`progress`]).
struct Served {
    cpc: InProcess,
    files: Files,
    /// To standard error, in order.
    say: Sender<Option<Message>>,
    /// To the service element.
    events: Events,
    /// The end of the process, as Ctrl-C and the signals see it (D183).
    end: Arc<End>,
    /// A medium could not take its changes (FE0505E).
    failed: AtomicBool,
    /// The files could not be removed.
    unremoved: Mutex<Option<String>>,
}

impl Cpc for Served {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let off = matches!(order.kind, OrderKind::PowerOff);
        let progress = off.then(|| {
            // A signal during the power-off names what is not closed yet.
            self.end.begin();
            self.progress()
        });
        let reply = self.cpc.order(order);
        // Its last progress before the reply, which ends the connection.
        if let Some((done, thread)) = progress.flatten() {
            drop(done);
            let _ = thread.join();
        }
        let reply = reply?;
        if off && let ReplyKind::PoweredOff { messages, failed } = &reply.kind {
            for m in messages {
                let _ = self.say.send(Some(m.clone()));
            }
            self.failed.store(*failed, Ordering::Relaxed);
            if let Err(e) = self.files.remove() {
                *self.unremoved.lock().unwrap() = Some(format!(
                    "{} or {}: {e}",
                    self.files.port.display(),
                    self.files.token.display()
                ));
            }
        }
        Ok(reply)
    }
}

impl Served {
    /// The thread that tells the power-off's progress ([`progress`]),
    /// until the sender it gives is dropped; none if it cannot start.
    fn progress(&self) -> Option<(Sender<()>, thread::JoinHandle<()>)> {
        let (done, waiting) = mpsc::channel();
        let (end, say, events) = (Arc::clone(&self.end), self.say.clone(), self.events.clone());
        let began = Instant::now();
        let thread = thread::Builder::new()
            .name("power-off-progress".into())
            .spawn(move || {
                progress(
                    PROGRESS,
                    &waiting,
                    began,
                    || end.not_closed(),
                    |m| tell(&say, &events, m),
                );
            })
            .ok()?;
        Some((done, thread))
    }
}

/// `file` relative to the CPC directory `dir` when it is in it.
fn within(file: &Path, dir: &Path) -> String {
    file.strip_prefix(dir).unwrap_or(file).display().to_string()
}

/// Writes `m` to standard error; not a panic when it is gone.
fn show(m: &Message) {
    let _ = writeln!(std::io::stderr().lock(), "{m}");
}

/// SIGINT, SIGTERM, SIGHUP and SIGQUIT, taken from the start, so that one
/// that comes during the power-on reset ends the CPC once it is served.
#[cfg(unix)]
fn signals() -> Result<Receiver<Interrupt>, String> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
    let (tx, rx) = mpsc::channel();
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP, SIGQUIT])
        .map_err(|e| format!("signals: {e}"))?;
    thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            for signal in signals.forever() {
                let i = match signal {
                    SIGINT => Interrupt::CtrlC,
                    SIGTERM => Interrupt::Terminate,
                    SIGHUP => Interrupt::HangUp,
                    SIGQUIT => Interrupt::Quit,
                    _ => continue,
                };
                if tx.send(i).is_err() {
                    return;
                }
            }
        })
        .map_err(|e| format!("the signals' thread: {e}"))?;
    Ok(rx)
}

/// Ctrl-C and Ctrl-Break, when the process has a console.
#[cfg(windows)]
fn signals() -> Result<Receiver<Interrupt>, String> {
    let (tx, rx) = mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = tx.send(Interrupt::CtrlC);
    })
    .map_err(|e| format!("Ctrl-C: {e}"))?;
    Ok(rx)
}

/// A message to standard error and to the service element.
fn tell(say: &Sender<Option<Message>>, events: &Events, m: Message) {
    let _ = say.send(Some(m.clone()));
    events.send(Event::Message(m));
}

/// Takes Ctrl-C and the signals on a thread of its own, which acts also
/// while the CPC is powered off (D183): the first begins the end on a
/// thread of its own, the power-off as by the service element, after
/// which its messages go to the service element connected and the serving
/// ends; during the end the first further one names the disk images not
/// closed yet, the next ends the process at once.
fn interrupts(
    interrupted: Receiver<Interrupt>,
    served: Arc<Served>,
    events: Events,
    stopper: Stopper,
) -> Result<(), String> {
    thread::Builder::new()
        .name("interrupts".into())
        .spawn(move || {
            for i in interrupted {
                match served.end.signal(i) {
                    Verdict::Begin => {
                        tell(
                            &served.say,
                            &events,
                            Message::info(
                                CPC_SIGNAL,
                                format!(
                                    "{}: the CPC is powered off as by its service element, \
                                     writing and closing the media; then the CPC process ends",
                                    i.name()
                                ),
                            ),
                        );
                        let (served, events, stopper) =
                            (Arc::clone(&served), events.clone(), stopper.clone());
                        let _ = thread::Builder::new()
                            .name("power-off".into())
                            .spawn(move || {
                                let off = served.order(Order::new(0, OrderKind::PowerOff));
                                if let Ok(Reply {
                                    kind: ReplyKind::PoweredOff { messages, .. },
                                    ..
                                }) = off
                                {
                                    for m in messages {
                                        events.send(Event::Message(m));
                                    }
                                }
                                stopper.stop();
                            });
                    }
                    Verdict::GoOn(m) => tell(&served.say, &events, m),
                    Verdict::Exit(code, m) => {
                        show(&m);
                        std::process::exit(code);
                    }
                    _ => {}
                }
            }
        })
        .map(|_| ())
        .map_err(|e| format!("the interrupts' thread: {e}"))
}

/// Takes the lock of the CPC process, `run/cpc.lock`, for as long as the
/// process lives; refused where another CPC process of the directory holds
/// it, after the tries of a second, in which a service element's look may
/// hold it. Without the lock where the file system has none: a service
/// element then sees the process's end by its media alone.
fn hold(files: &Files) -> Result<(), String> {
    let taken = files
        .open_lock()
        .map_err(LockError::Io)
        .and_then(|file| lock::lock(&file, Lock::Exclusive).map(|()| file));
    match taken {
        // Never closed but by the process's end: the threads of the run
        // hold the media until then, also after `serve` has returned.
        Ok(file) => std::mem::forget(file),
        Err(LockError::InUse) => {
            return Err(format!(
                "a CPC process runs for this CPC directory already: it holds {}",
                files.lock.display()
            ));
        }
        Err(LockError::Io(_)) => {}
    }
    Ok(())
}

/// Powers the CPC of `dir` on by the reset profile `reset`, with the
/// IOCDS that `iocds` chooses (another slot than the profile's where one
/// is named, as built where asked), and serves it until its service
/// element powers it off, or a signal does. True when every medium took
/// its changes at the power-off.
pub fn serve(dir: CpcDirectory, reset: &str, iocds: &SlotChoice) -> Result<bool, String> {
    let started = Instant::now();
    let name = dir.cpc.name.clone();
    let dir_path = dir.path.clone();
    let files = Files::of(&dir.path).map_err(|e| format!("the control connection's files: {e}"))?;
    hold(&files)?;
    let server = Server::bind().map_err(|e| format!("the control connection: {e}"))?;
    let interrupted = signals()?;
    // The CPC's messages, shown on a thread of their own, so that neither
    // the "cpc" thread nor a CPU waits on standard error (D229 Q9), until
    // the process ends (none).
    let (say, said) = mpsc::channel::<Option<Message>>();
    let shown = thread::Builder::new()
        .name("messages".into())
        .spawn(move || said.iter().map_while(|m| m).for_each(|m| show(&m)))
        .map_err(|e| format!("the messages' thread: {e}"))?;
    let shown = move |say: Sender<Option<Message>>| {
        let _ = say.send(None);
        let _ = shown.join();
    };
    let events = server.events();
    let to = say.clone();
    let sink = {
        let events = events.clone();
        Box::new(move |e: Event| {
            if let Event::Message(m) = &e {
                let _ = to.send(Some(m.clone()));
            }
            events.send(e);
        })
    };
    let (cpc, up) = match InProcess::power_on_to(dir, reset, iocds, sink) {
        Ok(up) => up,
        Err(e) => {
            // What the CPC said before it failed.
            shown(say);
            return Err(e);
        }
    };
    if let Err(e) = files.write(server.port(), server.token()) {
        drop(cpc);
        shown(say);
        return Err(format!(
            "{}: {e}: the CPC is powered off again",
            files.port.display()
        ));
    }
    let _ = say.send(Some(Message::info(
        CPC_SERVES,
        format!(
            "CPC {name} powered on (reset profile {reset}), served on 127.0.0.1:{} ({}), \
             the token in {}",
            server.port(),
            within(&files.port, &dir_path),
            within(&files.token, &dir_path)
        ),
    )));
    // The power-off tells the end which disk images it has closed (D183).
    let end = Arc::new(End::new(up.written.clone()));
    let closing = Arc::clone(&end);
    cpc.on_closed(Box::new(move |address| closing.closed(address)));
    let port = within(&files.port, &dir_path);
    let served = Arc::new(Served {
        cpc,
        files,
        say: say.clone(),
        events: events.clone(),
        end,
        failed: AtomicBool::new(false),
        unremoved: Mutex::new(None),
    });
    if let Err(e) = interrupts(interrupted, Arc::clone(&served), events, server.stopper()) {
        // Without it the signals would do nothing.
        let _ = served.order(Order::new(0, OrderKind::PowerOff));
        shown(say);
        return Err(format!("{e}: the CPC is powered off again"));
    }
    server.serve(&*served);
    let failed = served.failed.load(Ordering::Relaxed);
    let unremoved = served.unremoved.lock().unwrap().take();
    let seconds = started.elapsed().as_secs_f64();
    let steps = up.progress.load(Ordering::Relaxed);
    let _ = say.send(Some(Message::info(
        number::STEPS,
        format!(
            "{steps} steps in {seconds:.3} s ({:.1} million per second)",
            steps as f64 / seconds.max(1e-9) / 1e6
        ),
    )));
    if unremoved.is_none() {
        let _ = say.send(Some(Message::info(
            CPC_ENDS,
            format!("CPC {name} powered off: the CPC process ends, {port} and the token removed"),
        )));
    }
    shown(say);
    match unremoved {
        Some(e) => Err(format!(
            "CPC {name} powered off, its files not removed: {e}"
        )),
        None => Ok(!failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits up to 10 s for `said` to hold a message for which `found`
    /// holds.
    fn until(said: &Mutex<Vec<String>>, found: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !said.lock().unwrap().iter().any(|m| found(m)) {
            assert!(Instant::now() < end, "{:?}", said.lock().unwrap());
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_power_off_tells_its_progress_until_it_ends() {
        let (done, waiting) = mpsc::channel::<()>();
        let said = Arc::new(Mutex::new(Vec::new()));
        let open = Arc::new(Mutex::new(Some("140 v140.cckd".to_string())));
        let thread = {
            let (said, open) = (Arc::clone(&said), Arc::clone(&open));
            thread::spawn(move || {
                progress(
                    Duration::from_millis(20),
                    &waiting,
                    Instant::now(),
                    || open.lock().unwrap().clone(),
                    |m| said.lock().unwrap().push(m.to_string()),
                );
            })
        };
        until(&said, |m| {
            m.starts_with("FE0717I the power-off goes on (")
                && m.ends_with(
                    " s), writing and closing the media; disk images not closed yet: 140 \
                     v140.cckd",
                )
        });
        *open.lock().unwrap() = None;
        until(&said, |m| m.ends_with(" s); each disk image is closed"));
        drop(done);
        thread.join().unwrap();
        let n = said.lock().unwrap().len();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(said.lock().unwrap().len(), n, "nothing after the end");
    }
}
