//! The SE's events and the streams that carry them (`/events`, D220 Q5,
//! draft.5): one log of this SE instance's events, numbered from 1 and
//! kept for a client that resumes, and per stream its topics, how far it
//! has been sent, and the frames it waits to send.
//!
//! An event is numbered when it is published, under the log's lock, and
//! a stream sends the events of its topics in their order. A `subscribe`
//! takes effect under the same lock, so that the `subscribed` frame's
//! number is the last event before it, and every later event of its
//! topics follows it.
//!
//! The `rate` events come from a thread of their own ([`send_rates`]):
//! once a second, while a stream subscribes to them, the CPUs'
//! instruction counts are read and their difference published, in
//! millions of instructions a second. Only the newest is kept for the
//! streams, and a client that resumes gets none it missed.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use ferrite_se_api::{
    CpuAddress, CpuRate, ErrorFrame, ErrorTag, Event, EventSubscribe, EventType, Gap, GapReason,
    Job, Problem, Subscribed, SubscribedTag, Topic,
};

use crate::Se;
use crate::cpc::paths::Paths;

/// The events kept for a client that resumes (openapi.yaml, `/events`).
pub const KEPT: usize = 10_000;

/// How [`Events::wait_for`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// An event it waited for was published.
    Seen,
    /// The deadline came first.
    TimedOut,
    /// It was told to end.
    Ended,
}

/// What a stream's writer sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// A text frame: a JSON frame of the SE.
    Text(String),
    /// A pong, with the ping's payload.
    Pong(Vec<u8>),
    /// A close with its code and reason; the stream ends after it.
    Close(u16, String),
}

/// A stream's state.
#[derive(Debug, Default)]
struct Stream {
    /// The topics in effect; none before the first `subscribe`.
    topics: Vec<Topic>,
    /// The last event's number that the stream has been given or passed.
    cursor: u64,
    /// The frames waiting, before any event after `cursor`.
    out: VecDeque<Out>,
    /// The stream has ended.
    ended: bool,
}

#[derive(Debug, Default)]
struct Log {
    /// The last event's number; 0 before the first.
    last: u64,
    /// The last [`KEPT`] events, in their order, but the `rate` events
    /// a newer one superseded.
    kept: VecDeque<Event>,
    /// The number of the last event let go of for [`KEPT`]'s sake; 0
    /// before the first. The events after it are kept, but the rates
    /// superseded, which a stream does not miss.
    evicted: u64,
    /// The number of the `rate` event kept, the newest.
    rate: Option<u64>,
    /// The open streams, by number.
    streams: HashMap<u64, Stream>,
    /// The next stream's number.
    next_stream: u64,
}

/// The SE's events.
#[derive(Debug)]
pub struct Events {
    /// The CPC's name, which every event carries.
    cpc: String,
    /// This SE process's instance.
    instance: String,
    log: Mutex<Log>,
    /// The host's directories, which no event names.
    paths: Arc<Paths>,
    /// Signalled when an event is published or a frame waits.
    changed: Condvar,
}

/// The topic that carries events of `kind`; `None` for a `gap`, which
/// every stream gets, and for a type this version does not know.
pub fn topic(kind: &EventType) -> Option<Topic> {
    Some(match kind {
        EventType::Status => Topic::Status,
        EventType::Rate => Topic::Rate,
        EventType::Message => Topic::Messages,
        EventType::HardwareMessage => Topic::HardwareMessages,
        EventType::Job => Topic::Jobs,
        EventType::Console | EventType::ConsoleRead => Topic::Console,
        EventType::Device => Topic::Devices,
        EventType::CompareHit => Topic::Compare,
        EventType::Gap | EventType::Unknown(_) => return None,
    })
}

/// A frame as the SE sends it.
pub fn json<T: serde::Serialize>(frame: &T) -> String {
    serde_json::to_string(frame).expect("the SE's frames serialize")
}

/// An event of `kind` with no member of its type yet.
fn bare(sequence: u64, kind: EventType, cpc: &str) -> Event {
    Event {
        sequence,
        time: crate::now(),
        kind,
        cpc: cpc.to_string(),
        image: None,
        status: None,
        rates: None,
        io_rate: None,
        message: None,
        hardware_message: None,
        job: None,
        console: None,
        console_read: None,
        device: None,
        compare_hit: None,
        gap: None,
    }
}

impl Events {
    /// The events of the CPC `cpc`, for the SE instance `instance`.
    pub fn new(cpc: &str, instance: &str) -> Self {
        Self {
            cpc: cpc.to_string(),
            instance: instance.to_string(),
            log: Mutex::new(Log {
                next_stream: 1,
                ..Log::default()
            }),
            paths: Arc::default(),
            changed: Condvar::new(),
        }
    }

    /// The same, without the host's directories `paths` in any of them.
    pub(crate) fn hiding(self, paths: Arc<Paths>) -> Self {
        Self { paths, ..self }
    }

    /// `job` as it is told, without the host's directories.
    pub(crate) fn told(&self, job: &mut Job) {
        self.paths.job(job);
    }

    fn lock(&self) -> MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This SE process's instance.
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// The last event's number (`Ferrite-Event-Sequence`); 0 before the
    /// first.
    pub fn last(&self) -> u64 {
        self.lock().last
    }

    /// Publishes an event of `kind`, its members set by `fill`, without a
    /// directory of the host's in its texts; its number.
    pub fn publish(&self, kind: EventType, fill: impl FnOnce(&mut Event)) -> u64 {
        let mut log = self.lock();
        log.last += 1;
        let mut event = bare(log.last, kind, &self.cpc);
        // Under the lock, as `fill` may keep the number, a console's line.
        fill(&mut event);
        self.paths.event(&mut event);
        // Only the newest rate is kept: a stream not yet past the one
        // before gets this one instead, so that rates, once a second,
        // never push the other events out (and a client that resumes
        // gets none, below).
        let number = log.last;
        if event.kind == EventType::Rate
            && let Some(before) = log.rate.replace(number)
        {
            let at = log.kept.partition_point(|e| e.sequence < before);
            if log.kept.get(at).is_some_and(|e| e.sequence == before) {
                log.kept.remove(at);
            }
        }
        log.kept.push_back(event);
        if log.kept.len() > KEPT
            && let Some(gone) = log.kept.pop_front()
        {
            log.evicted = gone.sequence;
        }
        let last = log.last;
        drop(log);
        self.changed.notify_all();
        last
    }

    /// Waits until an event after the event `since` that `seen` takes has
    /// been published, or until `deadline`, or until `ended` tells so, as
    /// it is asked each time an event is published (a script's `wait`,
    /// D229 step 3c). An event no longer kept is not seen.
    pub fn wait_for(
        &self,
        since: u64,
        seen: &dyn Fn(&Event) -> bool,
        deadline: Option<Instant>,
        ended: &dyn Fn() -> bool,
    ) -> Waited {
        let mut log = self.lock();
        loop {
            if ended() {
                return Waited::Ended;
            }
            if log
                .kept
                .iter()
                .rev()
                .take_while(|e| e.sequence > since)
                .any(seen)
            {
                return Waited::Seen;
            }
            log = match self.wait_until(log, deadline) {
                Some(log) => log,
                None => return Waited::TimedOut,
            };
        }
    }

    /// Waits for the next change, until `deadline` (none: for ever): the
    /// log again, or none once the deadline has passed.
    fn wait_until<'a>(
        &self,
        log: MutexGuard<'a, Log>,
        deadline: Option<Instant>,
    ) -> Option<MutexGuard<'a, Log>> {
        let Some(deadline) = deadline else {
            return Some(
                self.changed
                    .wait(log)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        };
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        Some(
            self.changed
                .wait_timeout(log, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0,
        )
    }

    /// Wakes the waits and pauses, so that they ask whether they are to
    /// end; under the log's lock, so that one that asked before is woken.
    pub fn wake(&self) {
        let _log = self.lock();
        self.changed.notify_all();
    }

    /// Opens a stream: it gets nothing until its first `subscribe`.
    pub fn open(&self) -> u64 {
        let mut log = self.lock();
        let id = log.next_stream;
        log.next_stream += 1;
        let cursor = log.last;
        log.streams.insert(
            id,
            Stream {
                cursor,
                ..Stream::default()
            },
        );
        id
    }

    /// Ends a stream: its writer writes what waits, then stops.
    pub fn close(&self, id: u64) {
        if let Some(s) = self.lock().streams.get_mut(&id) {
            s.ended = true;
        }
        self.changed.notify_all();
    }

    /// Forgets a stream once both its ends are done.
    pub fn remove(&self, id: u64) {
        self.lock().streams.remove(&id);
    }

    /// Queues a frame for a stream's writer.
    pub fn send(&self, id: u64, out: Out) {
        if let Some(s) = self.lock().streams.get_mut(&id) {
            s.out.push_back(out);
        }
        self.changed.notify_all();
    }

    /// Queues the `error` frame for a client frame the SE did not act on
    /// (draft.6).
    pub fn refuse(&self, id: u64, frame: Option<String>, mut problem: Problem) {
        self.paths.problem(&mut problem);
        let refused = ErrorFrame {
            kind: ErrorTag,
            frame,
            problem,
        };
        self.send(id, Out::Text(json(&refused)));
    }

    /// Whether an open stream subscribes to `topic`: the SE does the work
    /// of a topic that costs it some (`rate`) only for one.
    pub fn subscribed(&self, topic: &Topic) -> bool {
        self.lock()
            .streams
            .values()
            .any(|s| !s.ended && s.topics.contains(topic))
    }

    /// Takes a `subscribe` (checked): the topics change, `subscribed`
    /// is queued with the last event's number, then what the client
    /// missed since the event it names, or a `gap` where that cannot be
    /// given.
    pub fn subscribe(&self, id: u64, subscribe: &EventSubscribe) {
        let mut log = self.lock();
        let last = log.last;
        let oldest = log.evicted + 1;
        let mut topics: Vec<Topic> = Vec::new();
        for t in &subscribe.topics {
            if !topics.contains(t) {
                topics.push(t.clone());
            }
        }
        let mut frames = vec![Out::Text(json(&Subscribed {
            kind: SubscribedTag,
            sequence: last,
            instance: self.instance.clone(),
            topics: topics.clone(),
        }))];
        let gap = |reason, from, to| {
            let mut e = bare(last, EventType::Gap, &self.cpc);
            e.gap = Some(Gap { reason, from, to });
            Out::Text(json(&e))
        };
        match (subscribe.since, subscribe.instance.as_deref()) {
            (None, _) => {}
            (Some(_), i) if i != Some(self.instance.as_str()) => {
                frames.push(gap(GapReason::Instance, None, None));
            }
            (Some(since), _) if since >= last => {}
            // A rate missed is of no use: the next comes within a
            // second.
            (Some(since), _) if since + 1 >= oldest => {
                frames.extend(
                    log.kept
                        .iter()
                        .filter(|e| {
                            e.sequence > since
                                && e.kind != EventType::Rate
                                && wanted(&topics, &e.kind)
                        })
                        .map(|e| Out::Text(json(e))),
                );
            }
            (Some(since), _) => {
                frames.push(gap(GapReason::Expired, Some(since + 1), Some(last)));
            }
        }
        if let Some(s) = log.streams.get_mut(&id) {
            s.topics = topics;
            s.cursor = last;
            s.out.extend(frames);
        }
        drop(log);
        self.changed.notify_all();
    }

    /// The frames a stream is to write next, waiting up to `idle` for
    /// one: empty when `idle` passed without one, and
    /// `None` once the stream has ended. A stream that fell behind the
    /// events kept gets a `gap` and goes on from the oldest kept.
    pub fn next(&self, id: u64, idle: Duration) -> Option<Vec<Out>> {
        let mut log = self.lock();
        loop {
            let last = log.last;
            let oldest = log.evicted + 1;
            let Log { kept, streams, .. } = &mut *log;
            let s = streams.get_mut(&id)?;
            let mut frames: Vec<Out> = s.out.drain(..).collect();
            // An ended stream still writes what waits, its close among it.
            if s.ended {
                return (!frames.is_empty()).then_some(frames);
            }
            if !s.topics.is_empty() && s.cursor < last {
                if s.cursor + 1 < oldest {
                    let mut e = bare(oldest - 1, EventType::Gap, &self.cpc);
                    e.gap = Some(Gap {
                        reason: GapReason::Expired,
                        from: Some(s.cursor + 1),
                        to: Some(oldest - 1),
                    });
                    frames.push(Out::Text(json(&e)));
                    s.cursor = oldest - 1;
                }
                let from = kept.partition_point(|e| e.sequence <= s.cursor);
                frames.extend(
                    kept.iter()
                        .skip(from)
                        .filter(|e| wanted(&s.topics, &e.kind))
                        .map(|e| Out::Text(json(e))),
                );
            }
            if !s.topics.is_empty() {
                s.cursor = last;
            }
            if !frames.is_empty() {
                return Some(frames);
            }
            let (again, waited) = self
                .changed
                .wait_timeout(log, idle)
                .unwrap_or_else(PoisonError::into_inner);
            log = again;
            if waited.timed_out() {
                return Some(Vec::new());
            }
        }
    }
}

/// Whether a stream of `topics` gets an event of `kind`.
fn wanted(topics: &[Topic], kind: &EventType) -> bool {
    topic(kind).is_none_or(|t| topics.contains(&t))
}

/// How often the SE sends `rate` while a stream subscribes to it
/// (openapi.yaml, `/events`).
pub const RATE_EVERY: Duration = Duration::from_secs(1);

/// How long the sampler's measures stand without a newer interval: three
/// sample seconds. A CPC whose `Status` stops answering, a CPU that does
/// not reach its point of interruption, shows no utilization then, not
/// its last interval's for ever (D249 step 2).
pub const MEASURES_STAND: Duration = RATE_EVERY.saturating_mul(3);

/// The CPUs' counts as the SE read them in one `Status`, for the `rate`
/// events and the SE's measures (D249 Q3): when (midway through the
/// read), of which CPC held ([`Se`]'s generation), each counting CPU's
/// instructions since the power-on reset, and where the CPC counts them,
/// the host's time since the power-on reset, each CPU's busy time and
/// the image's device starts.
#[derive(Clone, Debug)]
pub struct Counted {
    /// When the counts came.
    pub at: Instant,
    /// The CPC held's generation.
    pub generation: u64,
    /// Each CPU that counts, with its count.
    pub counts: Vec<(CpuAddress, u64)>,
    /// Nanoseconds of the host's monotonic clock since the power-on reset,
    /// as the CPC read them for the same `Status` (D249 Q2); none from a
    /// CPC that does not count them.
    pub host_ns: Option<u64>,
    /// Each CPU that counts its busy time, with its nanoseconds executing
    /// (operating and not waiting) since the power-on reset (D249 Q2).
    pub busy: Vec<(CpuAddress, u64)>,
    /// The image's device starts since the power-on reset (D249 Q2).
    pub io_starts: Option<u64>,
}

/// What the SE measured over the interval between two reads of the same
/// CPC (D249 Q3, Q4): each CPU's utilization in percent and the image's
/// device starts a second, both to one decimal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measured {
    /// Each CPU counted in both reads, with its utilization.
    pub utilization: Vec<(CpuAddress, f64)>,
    /// The image's device starts a second.
    pub io_rate: Option<f64>,
}

/// The measures between two reads, over the host's time that the CPC
/// read with them, not the SE's own clock: none where the reads are of
/// different CPCs held, the CPC does not count the host's time, or that
/// time did not go on (a power-on reset between the reads, which begins
/// the counts anew; D249 Q3). A CPU's utilization is its busy time over
/// the host's time, at most 100, none for a CPU not counted in both or
/// whose busy time went back; the I/O rate is none where the starts went
/// back or are not counted.
pub fn measured(before: &Counted, after: &Counted) -> Option<Measured> {
    if before.generation != after.generation {
        return None;
    }
    let elapsed = after
        .host_ns?
        .checked_sub(before.host_ns?)
        .filter(|&ns| ns > 0)? as f64;
    let tenths = |v: f64| (v * 10.0).round() / 10.0;
    let utilization = after
        .busy
        .iter()
        .filter_map(|(cpu, now)| {
            let (_, then) = before.busy.iter().find(|(c, _)| c == cpu)?;
            let busy = now.checked_sub(*then)? as f64;
            Some((*cpu, tenths((busy / elapsed * 100.0).min(100.0))))
        })
        .collect();
    let io_rate = after
        .io_starts
        .zip(before.io_starts)
        .and_then(|(now, then)| now.checked_sub(then))
        .map(|starts| tenths(starts as f64 / (elapsed / 1e9)));
    Some(Measured {
        utilization,
        io_rate,
    })
}

/// The rates between two reads of the same CPC: per CPU counted in both,
/// millions of instructions a second, to three places. A CPU whose
/// count went back has none.
pub fn rates(before: &Counted, after: &Counted) -> Vec<CpuRate> {
    let seconds = after.at.saturating_duration_since(before.at).as_secs_f64();
    if seconds <= 0.0 {
        return Vec::new();
    }
    after
        .counts
        .iter()
        .filter_map(|(cpu, now)| {
            let (_, then) = before.counts.iter().find(|(c, _)| c == cpu)?;
            let done = now.checked_sub(*then)?;
            let mips = done as f64 / seconds / 1e6;
            Some(CpuRate {
                cpu: Some(*cpu),
                mips: Some((mips * 1000.0).round() / 1000.0),
                utilization: None,
            })
        })
        .collect()
}

/// Samples the host and the CPC of `se` while it lives (a thread of its
/// own; D249 Q3, Q5): every [`RATE_EVERY`] the host's processors and
/// memory ([`Se::sample_host`]), and while the SE holds a CPC that serves,
/// whether or not a stream subscribes, its counts are read
/// ([`Se::counted`]). The SE keeps the measures between a read and the
/// one before ([`measured`]) for what it answers ([`Se::keep_measured`]),
/// and while a stream subscribes to `rate`, publishes the rates with the
/// image's name, its CPUs' utilization and its I/O rate. A read that
/// fails is no sample, so the next spans the gap; the first read of a CPC
/// held anew only begins the count; a CPC that serves no counts sends
/// none.
pub(crate) fn sample(se: &Weak<Se>) {
    let mut last: Option<Counted> = None;
    loop {
        std::thread::sleep(RATE_EVERY);
        let Some(se) = se.upgrade() else {
            return;
        };
        se.sample_host();
        let Some(now) = se.counted() else {
            continue;
        };
        if let Some(before) = &last
            && before.generation == now.generation
        {
            let measures = measured(before, &now);
            se.keep_measured(now.generation, measures.clone());
            if se.events.subscribed(&Topic::Rate) {
                let mut rates = rates(before, &now);
                for r in &mut rates {
                    r.utilization = measures.as_ref().and_then(|m| {
                        m.utilization
                            .iter()
                            .find(|(c, _)| Some(*c) == r.cpu)
                            .map(|&(_, u)| u)
                    });
                }
                if !rates.is_empty() {
                    let image = se.image_name();
                    let io_rate = measures.and_then(|m| m.io_rate);
                    se.events.publish(EventType::Rate, |e| {
                        e.image = image;
                        e.rates = Some(rates);
                        e.io_rate = io_rate;
                    });
                }
            }
        }
        last = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_se_api::{Extra, ServerFrame};

    fn frames(out: Vec<Out>) -> Vec<ServerFrame> {
        out.into_iter()
            .map(|o| match o {
                Out::Text(t) => serde_json::from_str(&t).unwrap(),
                other => panic!("not a text: {other:?}"),
            })
            .collect()
    }

    fn sequence(f: &ServerFrame) -> (u64, &str) {
        match f {
            ServerFrame::Subscribed(s) => (s.sequence, "subscribed"),
            ServerFrame::Event(e) => (e.sequence, e.kind.name()),
            ServerFrame::Error(_) => (0, "error"),
        }
    }

    fn subscribe(topics: &[Topic], since: Option<u64>, instance: Option<&str>) -> EventSubscribe {
        EventSubscribe {
            topics: topics.to_vec(),
            since,
            instance: instance.map(Into::into),
            extra: Extra::default(),
        }
    }

    const NOW: Duration = Duration::from_millis(1);

    #[test]
    fn subscribed_then_the_events_of_its_topics_in_order() {
        let events = Events::new("C", "i1");
        events.publish(EventType::Status, |_| {});
        let id = events.open();
        assert_eq!(events.next(id, NOW), Some(Vec::new()));
        events.subscribe(id, &subscribe(&[Topic::Jobs], None, None));
        events.publish(EventType::Status, |_| {});
        events.publish(EventType::Job, |_| {});
        let got = frames(events.next(id, NOW).unwrap());
        let got: Vec<_> = got.iter().map(sequence).collect();
        assert_eq!(got, [(1, "subscribed"), (3, "job")]);
        assert_eq!(events.next(id, NOW), Some(Vec::new()));
        events.close(id);
        assert_eq!(events.next(id, NOW), None);
    }

    #[test]
    fn a_client_that_resumes_gets_what_it_missed_or_a_gap() {
        let events = Events::new("C", "i1");
        for _ in 0..3 {
            events.publish(EventType::Status, |_| {});
        }
        let id = events.open();
        events.subscribe(id, &subscribe(&[Topic::Status], Some(1), Some("i1")));
        let got = frames(events.next(id, NOW).unwrap());
        let got: Vec<_> = got.iter().map(sequence).collect();
        assert_eq!(got, [(3, "subscribed"), (2, "status"), (3, "status")]);
        events.subscribe(id, &subscribe(&[Topic::Status], Some(1), Some("i0")));
        let got = frames(events.next(id, NOW).unwrap());
        let ServerFrame::Event(gap) = &got[1] else {
            panic!("{got:?}")
        };
        assert_eq!(gap.gap.as_ref().unwrap().reason, GapReason::Instance);
        assert_eq!(gap.sequence, 3);
    }

    #[test]
    fn a_gap_where_the_events_are_no_longer_kept() {
        let events = Events::new("C", "i1");
        for _ in 0..KEPT + 5 {
            events.publish(EventType::Status, |_| {});
        }
        let id = events.open();
        events.subscribe(id, &subscribe(&[Topic::Status], Some(2), Some("i1")));
        let got = frames(events.next(id, NOW).unwrap());
        assert_eq!(got.len(), 2);
        let ServerFrame::Event(gap) = &got[1] else {
            panic!("{got:?}")
        };
        let g = gap.gap.as_ref().unwrap();
        assert_eq!(
            (g.reason.clone(), g.from, g.to),
            (GapReason::Expired, Some(3), Some(KEPT as u64 + 5))
        );
    }

    #[test]
    fn a_stream_that_falls_behind_gets_a_gap_and_goes_on() {
        let events = Events::new("C", "i1");
        let id = events.open();
        events.subscribe(id, &subscribe(&[Topic::Status], None, None));
        let _ = events.next(id, NOW);
        for _ in 0..KEPT + 2 {
            events.publish(EventType::Status, |_| {});
        }
        let got = frames(events.next(id, NOW).unwrap());
        assert_eq!(got.len(), KEPT + 1);
        let ServerFrame::Event(gap) = &got[0] else {
            panic!()
        };
        let g = gap.gap.as_ref().unwrap();
        assert_eq!((g.from, g.to), (Some(1), Some(2)));
        assert_eq!(sequence(&got[1]), (3, "status"));
    }

    #[test]
    fn every_known_type_but_gap_has_a_topic() {
        for name in EventType::NAMES {
            let kind = EventType::from_name(name);
            assert_eq!(topic(&kind).is_none(), kind == EventType::Gap, "{name}");
        }
    }

    /// A wait sees an event published after `since`, not one before it;
    /// it times out at its deadline, and ends when it is told to, as it
    /// asks each time an event is published, or it is woken.
    #[test]
    fn a_wait_for_an_event() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let events = Arc::new(Events::new("C", "i1"));
        let is_status = |e: &Event| e.kind == EventType::Status;
        let never = || false;
        events.publish(EventType::Status, |_| {});
        let since = events.last();
        assert!(matches!(
            events.wait_for(since, &is_status, Some(Instant::now()), &never),
            Waited::TimedOut
        ));
        assert!(matches!(
            events.wait_for(since - 1, &is_status, None, &never),
            Waited::Seen
        ));
        let publisher = Arc::clone(&events);
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            publisher.publish(EventType::Job, |_| {});
            publisher.publish(EventType::Status, |_| {});
        });
        assert!(matches!(
            events.wait_for(since, &is_status, None, &never),
            Waited::Seen
        ));
        later.join().unwrap();
        // Ended: by a flag that a wake makes it ask.
        let ended = Arc::new(AtomicBool::new(false));
        let (flag, waker) = (Arc::clone(&ended), Arc::clone(&events));
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            flag.store(true, Ordering::SeqCst);
            waker.wake();
        });
        let asked = || ended.load(Ordering::SeqCst);
        assert!(matches!(
            events.wait_for(events.last(), &is_status, None, &asked),
            Waited::Ended
        ));
        later.join().unwrap();
    }

    #[test]
    fn the_rate_wants_a_stream_of_its_topic() {
        let events = Events::new("C", "i1");
        assert!(!events.subscribed(&Topic::Rate));
        let id = events.open();
        assert!(!events.subscribed(&Topic::Rate));
        events.subscribe(id, &subscribe(&[Topic::Status], None, None));
        assert!(!events.subscribed(&Topic::Rate));
        events.subscribe(id, &subscribe(&[Topic::Status, Topic::Rate], None, None));
        assert!(events.subscribed(&Topic::Rate));
        events.close(id);
        assert!(!events.subscribed(&Topic::Rate));
    }

    #[test]
    fn only_the_newest_rate_is_kept_and_none_resumed() {
        let events = Events::new("C", "i1");
        let id = events.open();
        events.subscribe(id, &subscribe(&[Topic::Status, Topic::Rate], None, None));
        events.publish(EventType::Status, |_| {});
        for _ in 0..KEPT + 5 {
            events.publish(EventType::Rate, |_| {});
        }
        let last = events.publish(EventType::Status, |_| {});
        assert_eq!(events.lock().kept.len(), 3);
        // A stream not yet past them: the statuses and the newest rate,
        // no gap.
        let got = frames(events.next(id, NOW).unwrap());
        let got: Vec<_> = got.iter().map(sequence).collect();
        assert_eq!(
            got,
            [
                (0, "subscribed"),
                (1, "status"),
                (last - 1, "rate"),
                (last, "status")
            ]
        );
        // Past them, it gets what comes after them alone.
        events.publish(EventType::Rate, |_| {});
        let newest = events.publish(EventType::Status, |_| {});
        let got = frames(events.next(id, NOW).unwrap());
        let got: Vec<_> = got.iter().map(sequence).collect();
        assert_eq!(got, [(newest - 1, "rate"), (newest, "status")]);
        // A client that resumes after the first: the statuses, no rate.
        let again = events.open();
        events.subscribe(
            again,
            &subscribe(&[Topic::Status, Topic::Rate], Some(1), Some("i1")),
        );
        let got = frames(events.next(again, NOW).unwrap());
        let got: Vec<_> = got.iter().map(sequence).collect();
        assert_eq!(
            got,
            [(newest, "subscribed"), (last, "status"), (newest, "status")]
        );
    }

    #[test]
    fn the_rates_between_two_counts() {
        let at = Instant::now();
        let counted = |seconds, generation, counts: &[(u8, u64)]| Counted {
            at: at + Duration::from_secs(seconds),
            generation,
            counts: counts.iter().map(|&(c, n)| (CpuAddress(c), n)).collect(),
            host_ns: None,
            busy: Vec::new(),
            io_starts: None,
        };
        let before = counted(0, 1, &[(0, 1_000_000), (1, 5), (3, 9_000_000)]);
        // CPU 0 did 4 million in 2 s, CPU 1 nothing; CPU 2 was not
        // counted before, CPU 3 went back.
        let after = counted(2, 1, &[(0, 5_000_000), (1, 5), (2, 7), (3, 1)]);
        let got: Vec<(Option<CpuAddress>, Option<f64>)> = rates(&before, &after)
            .iter()
            .map(|r| (r.cpu, r.mips))
            .collect();
        assert_eq!(
            got,
            [
                (Some(CpuAddress(0)), Some(2.0)),
                (Some(CpuAddress(1)), Some(0.0))
            ]
        );
        // Three places; none for no time between.
        let after = counted(3, 1, &[(0, 1_000_000 + 1_234_567)]);
        assert_eq!(rates(&before, &after)[0].mips, Some(0.412));
        assert!(rates(&before, &before).is_empty());
    }

    /// Utilization and the I/O rate over the host's time the CPC read,
    /// whatever the SE's clock says (D249 Q3, Q4).
    #[test]
    fn the_measures_between_two_counts() {
        let at = Instant::now();
        let counted =
            |generation, host_ns: Option<u64>, busy: &[(u8, u64)], io: Option<u64>| Counted {
                at,
                generation,
                counts: Vec::new(),
                host_ns,
                busy: busy.iter().map(|&(c, n)| (CpuAddress(c), n)).collect(),
                io_starts: io,
            };
        const S: u64 = 1_000_000_000;
        let before = counted(
            1,
            Some(S),
            &[(0, S / 10), (1, 7), (3, 500), (4, 0), (5, 0)],
            Some(10),
        );
        // 2 s of the host: CPU 0 busy 1 s, CPU 1 not at all; CPU 2 not
        // counted before, CPU 3 went back; CPU 4 counted more than the
        // host's time, CPU 5 a third of it.
        let after = counted(
            1,
            Some(3 * S),
            &[
                (0, S + S / 10),
                (1, 7),
                (2, 1),
                (3, 1),
                (4, 5 * S / 2),
                (5, 2 * S / 3),
            ],
            Some(35),
        );
        assert_eq!(
            measured(&before, &after),
            Some(Measured {
                utilization: vec![
                    (CpuAddress(0), 50.0),
                    (CpuAddress(1), 0.0),
                    (CpuAddress(4), 100.0),
                    (CpuAddress(5), 33.3),
                ],
                io_rate: Some(12.5),
            })
        );
        // Starts not counted, or gone back: no rate.
        let none = counted(1, Some(3 * S), &[], None);
        assert_eq!(measured(&before, &none).unwrap().io_rate, None);
        let back = counted(1, Some(3 * S), &[], Some(9));
        assert_eq!(measured(&before, &back).unwrap().io_rate, None);
        // No interval: another CPC held, a power-on reset between (the
        // host's time went back), no time, or a CPC that does not count.
        assert_eq!(measured(&before, &counted(2, Some(3 * S), &[], None)), None);
        assert_eq!(measured(&before, &counted(1, Some(S / 2), &[], None)), None);
        assert_eq!(measured(&before, &before), None);
        assert_eq!(measured(&before, &counted(1, None, &[], None)), None);
    }
}
