//! A bound on how far a CPU goes on while another CPU of its
//! configuration is running and makes no progress (D96).
//!
//! The CPUs of a configuration may each be on a host thread of its own
//! (`ferrite-cpc` runs them so). A host can leave one of these threads
//! unrun for milliseconds while the others go on. To the program that is
//! one CPU standing still between two of its instructions while another
//! executes tens of thousands, which no machine does, and programs for
//! several CPUs count on it. MVS does at NIP: the last three instructions
//! of an SRB routine, after it has posted NIP's task, lie in storage that
//! the posted task gives away some 10,000 instructions later; with the
//! routine's CPU held up before them, the other CPU writes the next
//! module over them, and the system ends in the disabled wait 064 with
//! reason 09.
//!
//! So, where a configuration asks for it
//! ([`crate::mp::Configuration::bound_leads`]):
//!
//! - Each CPU makes known whether it is running and its progress, a
//!   number that changes whenever it has executed something: at every
//!   step, at a run's end, every [`LOOK`] instructions of a run, at
//!   every STORE CLOCK of a run (it reads the host's clock, and MVS
//!   waits for the clock's next second in a loop of it), and for every
//!   [`UNIT`] bytes of a long move or compare, which is one instruction
//!   of many milliseconds.
//! - At a look, every [`LOOK`] instructions of its own, a CPU takes a
//!   note of each other CPU that is running: that CPU's progress, and
//!   its own. A look that finds the progress its note has, with more
//!   than [`BOUND`] instructions of its own since the note and [`STILL`]
//!   after the second look in a row that found it so, makes the CPU
//!   wait: until that progress changes or the CPU runs no more, and at
//!   most the configuration's limit. After a wait that reached the limit
//!   it waits no more for that CPU while its progress stays the same.
//! - A CPU waits only where it is enabled for I/O and for external
//!   interruptions ([`crate::Psw::enabled`]). Where it is disabled, the
//!   wait is owed: it looks again after every step and every run, and
//!   waits when it is enabled and the other CPU has still not moved. A
//!   program keeps its disabled stretches short, and it is disabled
//!   where it loops for a lock or for another CPU's answer: the
//!   instructions of such a loop are no lead, and a CPU held up in it
//!   takes the lock long after the other CPU gave it up. (MVS, before
//!   this was the rule: 194 of the 248 waits of a session came in
//!   IEAVELK's loop for a lock and in the signal routines' loops for
//!   the other CPU.)
//!
//! A CPU is running while it is operating and not in the wait state,
//! but for the time it is in an instruction that calls the host (an I/O
//! instruction with its channel program, X'75' with the host's sockets),
//! while it waits for another CPU by this rule, and while its thread
//! rests ([`Cpu::rests`]).
//!
//! What that bounds. A CPU whose thread the host stops has made its last
//! progress known; the note another CPU has of it may be one look old, so
//! that CPU takes its last note at most [`LOOK`] instructions after the
//! stop, finds itself more than [`BOUND`] instructions on at a look at
//! most `BOUND + LOOK` after the note, and so executes at most
//! `LOOK + BOUND + LOOK` (6,144) instructions after the stop, or what it
//! executes in [`STILL`] after its second look, whichever is more: in
//! MVS's own paths, at 50 to 60 ns an instruction, [`STILL`] is some 700
//! instructions, in a loop of register instructions up to 16,000. Where
//! it is disabled then, it goes on to the instruction that enables it.
//! Then it stands still with the stopped CPU, for at most the limit. (The
//! least a CPU executed between the SRB routine's last call and the
//! write over it, in 905 IPLs: 10,250 instructions.)
//!
//! What it does not see: a thread that the host stops within an I/O
//! instruction or X'75', or while its CPU rests, as the CPU is not
//! running then for the others; a stop longer than the limit, after
//! which the others go on; and what a CPU does while it stays disabled.
//!
//! Nothing the program can tell depends on the rule but the pace of one
//! CPU against another, which no program may rely on. A configuration
//! whose CPUs are stepped in turn on one thread does not ask for it: a
//! CPU that is not being stepped would be one that stands still.

use std::time::{Duration, Instant};

use crate::cpu::{Cpu, LOOK, RunState};
use crate::mp::{Configuration, MAX_CPUS};
use crate::stats::{Counter, count};

/// The instructions a CPU executes after its note of another CPU's
/// progress before it waits for a CPU that has not moved since.
pub(crate) const BOUND: u64 = 4096;

/// The time another CPU's progress must have stood still, from the
/// second look in a row that found it the same: a CPU that the host runs
/// makes its progress known every [`LOOK`] instructions, some 20 µs at
/// most, and at every step.
pub(crate) const STILL: Duration = Duration::from_micros(40);

/// A waiting CPU looks this often whether the other has moved.
const PAUSE: Duration = Duration::from_micros(50);

/// The bytes of a long move or compare that count as one more of its
/// CPU's progress.
pub(crate) const UNIT: u32 = 64 * 1024;

/// What a CPU noted of another CPU that is running.
#[derive(Clone, Copy, Debug)]
struct Note {
    /// That CPU's progress, and this CPU's own when it noted it.
    theirs: u64,
    mine: u64,
    /// The second look in a row that found that progress.
    since: Option<Instant>,
    /// A wait for this progress reached the limit: none more.
    pardoned: bool,
}

/// The waits a CPU made for CPUs that the host held up
/// ([`Cpu::lead_waits`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waits {
    /// The waits.
    pub waits: u64,
    /// Their time in all.
    pub waited: Duration,
    /// Those that reached the configuration's limit.
    pub limits: u64,
}

/// What a CPU keeps for the rule.
#[derive(Clone, Debug)]
pub(crate) struct Lead {
    /// The longest wait.
    limit: Duration,
    /// The CPU's progress: the instructions it executed and the units of
    /// its long moves and compares, and the progress at its last look.
    count: u64,
    looked: u64,
    /// By CPU address.
    notes: [Option<Note>; MAX_CPUS as usize],
    /// A look found a wait due while the CPU was disabled.
    owed: bool,
    waits: Waits,
}

/// Not part of what two CPUs are compared by.
impl PartialEq for Lead {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Lead {}

impl Lead {
    pub(crate) fn new(limit: Duration) -> Self {
        Self {
            limit,
            count: 0,
            looked: 0,
            notes: [None; MAX_CPUS as usize],
            owed: false,
            waits: Waits::default(),
        }
    }

    /// A look, with `mine` as the CPU's progress, at the CPU `other`,
    /// whose progress is `theirs` if it is running: whether to wait for
    /// it. `now` is asked only where a CPU has not moved since the look
    /// before.
    fn look(
        &mut self,
        other: u16,
        theirs: Option<u64>,
        mine: u64,
        now: impl FnOnce() -> Instant,
    ) -> bool {
        let Some(slot) = self.notes.get_mut(usize::from(other)) else {
            return false;
        };
        let Some(theirs) = theirs else {
            *slot = None;
            return false;
        };
        match slot {
            Some(note) if note.theirs == theirs => {
                if note.pardoned {
                    return false;
                }
                match note.since {
                    None => {
                        note.since = Some(now());
                        false
                    }
                    Some(since) => mine - note.mine > BOUND && now().duration_since(since) >= STILL,
                }
            }
            _ => {
                *slot = Some(Note {
                    theirs,
                    mine,
                    since: None,
                    pardoned: false,
                });
                false
            }
        }
    }

    /// The CPU waited `time` for the CPU `other`, to the limit or not.
    fn waited(&mut self, other: u16, time: Duration, limit: bool) {
        self.waits.waits += 1;
        self.waits.waited += time;
        count(Counter::LeadWaits, 1);
        count(Counter::LeadMicros, time.as_micros() as u64);
        if limit {
            self.waits.limits += 1;
            count(Counter::LeadLimits, 1);
            if let Some(Some(note)) = self.notes.get_mut(usize::from(other)) {
                note.pardoned = true;
            }
        }
    }
}

impl Cpu {
    /// Whether the CPU is running, made known to the other CPUs: where
    /// a run begins, also after an instruction for whose length it was
    /// not, and where it ends.
    #[inline]
    pub(crate) fn lead_state(&self) {
        if self.lead.is_some() {
            self.config.tell_running(self.cpu_address, self.runs());
        }
    }

    /// Operating and not in the wait state.
    #[inline]
    fn runs(&self) -> bool {
        self.state == RunState::Operating && !self.psw.wait
    }

    /// The CPU is in an instruction that calls the host, which may take
    /// long by the host's clock: no CPU waits for it meanwhile.
    #[inline]
    pub(crate) fn lead_off(&self) {
        if self.lead.is_some() {
            self.config.tell_running(self.cpu_address, false);
        }
    }

    /// The CPU's thread does something else than run the CPU, or
    /// nothing (it carries out a request, sleeps, ends): no CPU waits
    /// for this one, until it runs again ([`Self::run`]). For the caller
    /// that has the CPUs of a configuration on threads
    /// ([`Configuration::bound_leads`]); nothing otherwise.
    pub fn rests(&self) {
        self.lead_off();
    }

    /// IPTE completes when the other CPUs have cleared their TLBs of the
    /// page (GA22-7000-10 p. 10-12): with the CPUs on threads of their
    /// own ([`Configuration::bound_leads`]), the CPU waits for each other
    /// CPU that is running until it has performed the purge IPTE left for
    /// it (at its next look, D53), at most the limit of a lead. It is not
    /// running meanwhile, so that no CPU waits for it in turn, and it
    /// performs a purge another CPU's IPTE leaves for it, so that two
    /// IPTEs at once do not wait for each other. A CPU that is not
    /// running uses no TLB entry: it performs the purge before its next
    /// instruction. Without the bound, as where one thread runs the CPUs
    /// in turn, nothing waits.
    pub(crate) fn tlbs_purged(&mut self) {
        use crate::mp::order::PURGE_TLB;
        let Some(limit) = self.lead.as_ref().map(|lead| lead.limit) else {
            return;
        };
        self.lead_off();
        let began = Instant::now();
        let me = self.cpu_address;
        for other in (0..self.config.cpus()).filter(|&c| c != me) {
            while self.config.orders(other) & PURGE_TLB != 0
                && self.config.is_running(other)
                && began.elapsed() < limit
            {
                if self.config.orders(me) & PURGE_TLB != 0 {
                    self.tlb.clear();
                    self.config.performed(me, PURGE_TLB);
                }
                std::thread::yield_now();
            }
        }
        self.lead_state();
    }

    /// The waits the CPU has made for other CPUs that the host held up
    /// ([`Configuration::bound_leads`]).
    pub fn lead_waits(&self) -> Waits {
        self.lead.as_ref().map(|l| l.waits).unwrap_or_default()
    }

    /// The CPU has executed `n` instructions more, a run's or a step's:
    /// its progress, made known, and a look at the other CPUs where
    /// [`LOOK`] instructions have passed since the last, or where a wait
    /// is owed: the instruction may have enabled the CPU.
    #[inline]
    pub(crate) fn lead_count(&mut self, n: u64) {
        let Some(lead) = &mut self.lead else {
            return;
        };
        lead.count += n;
        let mine = lead.count;
        self.config.tell_progress(self.cpu_address, mine);
        if mine - lead.looked >= LOOK || lead.owed {
            self.lead_looks(mine);
        }
    }

    /// The CPU has executed `n` instructions of a run that goes on, at
    /// one of the run's looks: its progress, made known, and a look at
    /// the other CPUs.
    #[inline]
    pub(crate) fn lead_look(&mut self, n: u64) {
        let Some(lead) = &self.lead else {
            return;
        };
        let mine = lead.count + n;
        self.config.tell_progress(self.cpu_address, mine);
        self.lead_looks(mine);
    }

    /// The CPU has executed `n` instructions of a run that goes on:
    /// its progress, made known between two looks, after an instruction
    /// that takes long.
    #[inline]
    pub(crate) fn lead_told(&self, n: u64) {
        if let Some(lead) = &self.lead {
            self.config.tell_progress(self.cpu_address, lead.count + n);
        }
    }

    /// The CPU has moved or compared [`UNIT`] bytes more within one
    /// instruction: one more of its progress, so that it is seen to
    /// move.
    #[inline]
    pub(crate) fn lead_unit(&mut self) {
        if let Some(lead) = &mut self.lead {
            lead.count += 1;
            self.config.tell_progress(self.cpu_address, lead.count);
        }
    }

    /// The look at the other CPUs, with `mine` as the CPU's progress,
    /// and the wait for one that is held up, where the CPU is enabled;
    /// where it is not, the wait is owed.
    fn lead_looks(&mut self, mine: u64) {
        // A CPU that runs no more (a step put it into the wait state)
        // is ahead of none.
        if !self.runs() {
            return;
        }
        let enabled = self.psw.enabled();
        let (Some(lead), config, me) = (self.lead.as_deref_mut(), &self.config, self.cpu_address)
        else {
            return;
        };
        lead.looked = mine;
        lead.owed = false;
        for other in (0..config.cpus()).filter(|&other| other != me) {
            let theirs = config.told(other);
            if lead.look(other, theirs, mine, Instant::now)
                && let Some(theirs) = theirs
            {
                if enabled {
                    wait(lead, config, me, other, theirs);
                } else {
                    lead.owed = true;
                }
            }
        }
    }
}

/// The CPU `me` waits for the CPU `other` while that is running with the
/// progress `theirs`, at most the limit, by the host's clock. It is not
/// running meanwhile: a CPU that waits is not one that the host holds
/// up, and none waits for it in turn.
#[cold]
fn wait(lead: &mut Lead, config: &Configuration, me: u16, other: u16, theirs: u64) {
    config.tell_running(me, false);
    let began = Instant::now();
    let mut limit = false;
    while config.told(other) == Some(theirs) {
        if began.elapsed() >= lead.limit {
            limit = true;
            break;
        }
        std::thread::sleep(PAUSE);
    }
    lead.waited(other, began.elapsed(), limit);
    config.tell_running(me, true);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use ferrite_ccw::{DataTransfer, Device, unit};
    use ferrite_mem::MainStorage;

    use super::*;
    use crate::{ChannelType, HostClock, Psw, SocketCalls, Step, Tcpip};

    const LIMIT: Duration = Duration::from_millis(20);

    /// A clock that must not be asked.
    fn no_clock() -> Instant {
        panic!("the clock is asked where a CPU has moved")
    }

    /// A look every [`LOOK`] instructions at a CPU whose progress is
    /// `theirs`, from `mine` on; the clock gives `at` and then moves on
    /// by `pace` a look. Returns the progress at which the look says to
    /// wait, if one of `looks` does.
    fn looks(
        lead: &mut Lead,
        theirs: u64,
        mut mine: u64,
        at: &mut Instant,
        pace: Duration,
        looks: u32,
    ) -> Option<u64> {
        for _ in 0..looks {
            let now = *at;
            if lead.look(1, Some(theirs), mine, || now) {
                return Some(mine);
            }
            mine += LOOK;
            *at += pace;
        }
        None
    }

    /// A CPU that moves between the looks is never waited for, and the
    /// clock is not asked.
    #[test]
    fn a_cpu_that_moves_is_not_waited_for() {
        let mut lead = Lead::new(LIMIT);
        for k in 0..100 {
            assert!(!lead.look(1, Some(k), k * LOOK, no_clock));
        }
    }

    /// A CPU that stands still is waited for when the looking CPU is
    /// more than [`BOUND`] instructions past its note and [`STILL`] has
    /// passed since its second look: at the later of the two.
    #[test]
    fn a_cpu_that_stands_still_is_waited_for_after_the_bound_and_the_time() {
        // Slow instructions: the bound decides. The note at 10,000, the
        // first look more than BOUND past it at 10,000 + 5 looks.
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        let waits = looks(&mut lead, 7, 10_000, &mut at, STILL, 20);
        assert_eq!(waits, Some(10_000 + 5 * LOOK));
        // Fast instructions, 10 µs a look: the time decides, STILL after
        // the second look, which is the fifth look after it.
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        let waits = looks(&mut lead, 7, 10_000, &mut at, STILL / 4, 20);
        assert_eq!(waits, Some(10_000 + 5 * LOOK));
        // Faster still, 2 µs a look: twenty looks after the second.
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        let waits = looks(&mut lead, 7, 10_000, &mut at, STILL / 20, 40);
        assert_eq!(waits, Some(10_000 + 21 * LOOK));
    }

    /// Exactly [`BOUND`] instructions past the note is not yet beyond
    /// it, and a moment short of [`STILL`] is not yet the time.
    #[test]
    fn the_bound_and_the_time_are_both_needed() {
        let mut lead = Lead::new(LIMIT);
        let t = Instant::now();
        assert!(!lead.look(1, Some(7), 0, || t));
        assert!(!lead.look(1, Some(7), 1, || t));
        let long = t + STILL * 100;
        assert!(!lead.look(1, Some(7), BOUND, || long));
        assert!(lead.look(1, Some(7), BOUND + 1, || long));
        let mut lead = Lead::new(LIMIT);
        assert!(!lead.look(1, Some(7), 0, || t));
        assert!(!lead.look(1, Some(7), 1, || t));
        let short = t + STILL - Duration::from_nanos(1);
        assert!(!lead.look(1, Some(7), 1_000_000, || short));
        assert!(lead.look(1, Some(7), 1_000_000, || t + STILL));
    }

    /// The instructions count from the note of the progress that stands
    /// still, not from an earlier one: a CPU that was far ahead before
    /// is no nearer to a wait.
    #[test]
    fn a_new_progress_is_a_new_note() {
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        assert_eq!(looks(&mut lead, 7, 0, &mut at, STILL, 4), None);
        // It moved: the count and the time begin again.
        let waits = looks(&mut lead, 8, 4 * LOOK, &mut at, STILL, 20);
        assert_eq!(waits, Some(4 * LOOK + 5 * LOOK));
    }

    /// A CPU that is not running is not waited for, and what was noted
    /// of it is forgotten: when it runs again with the same progress,
    /// the note is a new one.
    #[test]
    fn a_cpu_that_does_not_run_is_not_waited_for() {
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        assert_eq!(looks(&mut lead, 7, 0, &mut at, STILL, 5), None);
        assert!(!lead.look(1, None, 5 * LOOK, no_clock));
        // Without the look that found it not running, this one would
        // say to wait.
        assert!(!lead.look(1, Some(7), 6 * LOOK, no_clock));
        let waits = looks(&mut lead, 7, 7 * LOOK, &mut at, STILL, 20);
        assert_eq!(waits, Some(6 * LOOK + 5 * LOOK));
    }

    /// After a wait that reached the limit there is none more while the
    /// CPU's progress is the same; when it has moved and stands still
    /// again, there is.
    #[test]
    fn a_wait_at_the_limit_is_not_repeated_for_the_same_standstill() {
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        let mine = looks(&mut lead, 7, 0, &mut at, STILL, 20).unwrap();
        lead.waited(1, LIMIT, true);
        assert_eq!(looks(&mut lead, 7, mine, &mut at, STILL, 50), None);
        assert!(looks(&mut lead, 8, mine + 50 * LOOK, &mut at, STILL, 20).is_some());
        // A wait that ended because the CPU moved leaves no pardon.
        let mut lead = Lead::new(LIMIT);
        let mut at = Instant::now();
        let mine = looks(&mut lead, 7, 0, &mut at, STILL, 20).unwrap();
        lead.waited(1, LIMIT / 2, false);
        assert!(lead.look(1, Some(7), mine + LOOK, || at));
        assert_eq!(
            lead.waits,
            Waits {
                waits: 1,
                waited: LIMIT / 2,
                limits: 0
            }
        );
    }

    /// Each other CPU has its own note.
    #[test]
    fn the_notes_are_by_cpu() {
        let mut lead = Lead::new(LIMIT);
        let t = Instant::now();
        assert!(!lead.look(1, Some(7), 0, || t));
        assert!(!lead.look(1, Some(7), 1, || t));
        // CPU 2 moves all the while.
        for k in 0..10 {
            assert!(!lead.look(2, Some(k), k * LOOK, no_clock));
        }
        assert!(lead.look(1, Some(7), 10 * LOOK, || t + STILL));
        assert!(!lead.look(2, Some(10), 10 * LOOK, no_clock));
        // An address beyond the configuration's is no CPU.
        assert!(!lead.look(MAX_CPUS, Some(7), 0, no_clock));
    }

    /// Storage with a loop at X'1200' (LR 3,2 and a branch back by
    /// register 1), in which a CPU executes as long as it is run.
    fn storage(bytes: u64) -> MainStorage {
        let mem = MainStorage::new(bytes);
        mem.write(0x1200, &[0x18, 0x32, 0x47, 0xF0, 0x12, 0x00])
            .unwrap();
        mem
    }

    /// The CPU at `address` of `config`, at the loop, enabled (with no
    /// interruption that could come: no subclass mask is one), with a
    /// host clock as a CPU on a thread has it: it looks every [`LOOK`]
    /// instructions.
    fn at_loop(config: &Configuration, address: u16) -> Cpu {
        let mut cpu = config.cpu(address);
        cpu.psw = Psw::from_bytes([0xFF, 0, 0, 0, 0, 0, 0x12, 0x00]);
        cpu.cr[0] = 0;
        cpu.gpr[1] = 0x1000;
        let epoch = Instant::now();
        cpu.host_clock = Some(HostClock::new(move || {
            (epoch.elapsed().as_nanos() * 512 / 125) as u64
        }));
        cpu.virtual_wait = false;
        cpu
    }

    /// Two CPUs with the bound, `limit` its longest wait.
    fn bounded(limit: Duration) -> Configuration {
        let config = Configuration::new(2);
        config.bound_leads(limit);
        config
    }

    /// Far more instructions than a CPU executes before it waits.
    const MANY: u64 = 2_000_000;

    /// The CPUs of this test are stepped in turn on one thread, so a CPU
    /// that is running and not being stepped is one whose thread the
    /// host does not run: the other goes on, finds its progress the same
    /// and waits for it, once and to the limit, and goes on. When the
    /// CPU has moved and stands still again, the same again.
    #[test]
    fn a_running_cpu_that_makes_no_progress_is_waited_for_once_to_the_limit() {
        let mem = storage(64 * 1024);
        let limit = Duration::from_millis(5);
        let config = bounded(limit);
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        assert_eq!(config.told(0), None);
        assert_eq!(cpu1.run(&mem, 20_000), (20_000, Step::Executed));
        assert_eq!(config.told(1), Some(20_000));
        let began = Instant::now();
        assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
        let waits = cpu0.lead_waits();
        assert_eq!((waits.waits, waits.limits), (1, 1), "{waits:?}");
        assert!(waits.waited >= limit && began.elapsed() >= limit);
        // The limit by the host's clock, not by a count of sleeps.
        assert!(waits.waited < limit * 200, "{waits:?}");
        assert_eq!(config.told(0), Some(MANY));
        // CPU 0 rests while CPU 1 is stepped, or CPU 1 would wait for it.
        cpu0.rests();
        assert_eq!(config.told(0), None);
        assert_eq!(cpu1.run(&mem, 20_000), (20_000, Step::Executed));
        assert_eq!(cpu1.lead_waits(), Waits::default());
        assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
        let waits = cpu0.lead_waits();
        assert_eq!((waits.waits, waits.limits), (2, 2), "{waits:?}");
    }

    /// A CPU that waits for another executes nothing meanwhile, so what
    /// is left of a hold of I/O interruptions after a START I/O (D97,
    /// [`Cpu::io_hold`]) stays: the hold is counted in instructions, not
    /// in the host's time, and a CPU that is held up keeps it.
    #[test]
    fn a_wait_leaves_a_hold_of_io_interruptions_as_it_is() {
        let mem = storage(64 * 1024);
        let config = bounded(Duration::from_millis(5));
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        assert_eq!(cpu1.run(&mem, 20_000), (20_000, Step::Executed));
        cpu0.io_hold = MANY + 1_000;
        assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
        assert_eq!(cpu0.lead_waits().waits, 1);
        assert_eq!(cpu0.io_hold, 1_000);
    }

    /// A CPU in the wait state, a stopped one and one whose thread rests
    /// are not running: none waits for them, whatever their progress.
    #[test]
    fn a_cpu_that_waits_is_stopped_or_rests_is_not_waited_for() {
        for case in 0..3 {
            let mem = storage(64 * 1024);
            let config = bounded(Duration::from_secs(2));
            let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
            cpu1.run(&mem, 20_000);
            assert_eq!(config.told(1), Some(20_000));
            match case {
                0 => {
                    // A disabled wait.
                    cpu1.psw = Psw::from_bytes([0, 0x02, 0, 0, 0, 0, 0x12, 0x00]);
                    assert_eq!(cpu1.run(&mem, 10).1, Step::Wait);
                }
                1 => {
                    cpu1.state = RunState::Stopped;
                    assert_eq!(cpu1.run(&mem, 10).1, Step::Stopped);
                }
                _ => cpu1.rests(),
            }
            assert_eq!(config.told(1), None, "case {case}");
            assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
            assert_eq!(cpu0.lead_waits(), Waits::default(), "case {case}");
        }
    }

    /// Without the call no CPU of a configuration makes anything known
    /// or waits; with one CPU there is none to wait for; and the call is
    /// for the CPUs made after it.
    #[test]
    fn a_configuration_that_does_not_ask_has_no_bound() {
        let mem = storage(64 * 1024);
        let config = Configuration::new(2);
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        assert!(cpu0.lead.is_none() && cpu1.lead.is_none());
        cpu1.run(&mem, 20_000);
        assert_eq!((config.told(1), config.progress(1)), (None, 0));
        assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
        assert_eq!(cpu0.lead_waits(), Waits::default());
        cpu0.rests();
        config.bound_leads(LIMIT);
        assert!(cpu0.lead.is_none());
        assert_eq!(config.cpu(0).lead.as_ref().map(|l| l.limit), Some(LIMIT));
        let one = Configuration::new(1);
        one.bound_leads(LIMIT);
        assert!(one.cpu(0).lead.is_none());
    }

    /// CPU 1 as CPU 0 found it ([`Configuration::told`]), and CPU 0's
    /// waits.
    type Found = (Option<u64>, Waits);

    /// What CPU 0 finds while CPU 1 is in an instruction that calls the
    /// host: it is made and run here, on CPU 1's thread, from within the
    /// call.
    #[derive(Clone)]
    struct Within {
        config: Configuration,
        mem: Arc<MainStorage>,
        found: Arc<Mutex<Option<Found>>>,
    }

    impl Within {
        fn run_cpu_0(&self) {
            let mut cpu0 = at_loop(&self.config, 0);
            assert_eq!(cpu0.run(&self.mem, MANY), (MANY, Step::Executed));
            *self.found.lock().unwrap() = Some((self.config.told(1), cpu0.lead_waits()));
            cpu0.rests();
        }
    }

    impl Device for Within {
        fn execute(&mut self, _: u8, _: &mut dyn DataTransfer) -> u8 {
            self.run_cpu_0();
            unit::CHANNEL_END | unit::DEVICE_END
        }
    }

    impl SocketCalls for Within {
        fn call(&self, _: u32, _: u32, _: u32, _: &[u8]) -> (u32, Vec<u8>) {
            self.run_cpu_0();
            (0, Vec::new())
        }

        fn reset(&self) {}
    }

    /// A CPU in an I/O instruction, whose channel program is executed by
    /// the device within it, and one in X'75', which calls the host's
    /// sockets, are not running for the others while the instruction
    /// lasts, and running again with the instruction after it: a STORE
    /// CLOCK, whose reading of the host's clock notes what the CPU has
    /// made known by then.
    #[test]
    fn a_cpu_in_an_instruction_that_calls_the_host_is_not_waited_for() {
        for socket in [false, true] {
            let mem = Arc::new(storage(64 * 1024));
            let config = bounded(Duration::from_secs(2));
            let within = Within {
                config: config.clone(),
                mem: Arc::clone(&mem),
                found: Arc::default(),
            };
            let mut cpu1 = config.cpu(1);
            cpu1.prefix = 0x4000;
            cpu1.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
            cpu1.virtual_wait = false;
            let at_clock = Arc::new(Mutex::new(Vec::new()));
            let epoch = Instant::now();
            cpu1.host_clock = Some(HostClock::new({
                let (config, at_clock) = (config.clone(), Arc::clone(&at_clock));
                move || {
                    at_clock.lock().unwrap().push(config.told(1));
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }
            }));
            // LR 1,1, then the instruction, then STCK X'900'.
            mem.write(0x1100, &[0x18, 0x11]).unwrap();
            mem.write(0x1106, &[0xB2, 0x05, 0x09, 0x00]).unwrap();
            if socket {
                // TCPIP 0,0(0,5): the request of five bytes at X'3000'.
                mem.write(0x1102, &[0x75, 0x00, 0x50, 0x00]).unwrap();
                let tcpip = ferrite_isa::S370_FACILITIES
                    .iter()
                    .find(|f| f.id == "tcpip")
                    .unwrap();
                cpu1.facilities.insert(tcpip.index);
                config.set_tcpip(Arc::new(Tcpip::new(Box::new(within.clone()))));
                cpu1.gpr[1] = 5;
                cpu1.gpr[5] = 0x3000;
                cpu1.gpr[7] = 3 << 16 | 10;
                cpu1.gpr[8] = 3;
            } else {
                // SIO X'00E': a read of 80 bytes to X'3000'.
                mem.write(0x1102, &[0x9C, 0x00, 0x00, 0x0E]).unwrap();
                mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
                    .unwrap();
                mem.write(0x4000 + 72, &0x0000_0800u32.to_be_bytes())
                    .unwrap();
                cpu1.io.attach_in(
                    1,
                    0x00E,
                    ChannelType::ByteMultiplexer,
                    Box::new(within.clone()),
                );
            }
            assert_eq!(cpu1.run(&mem, 3), (3, Step::Executed), "{socket}");
            let found = within.found.lock().unwrap().take();
            assert_eq!(found, Some((None, Waits::default())), "{socket}");
            let at_clock = at_clock.lock().unwrap().last().copied();
            assert_eq!(at_clock, Some(Some(2)), "{socket}");
            assert_eq!(config.told(1), Some(3), "{socket}");
        }
    }

    /// A run that ends with its CPU in the wait state says so where it
    /// ends: here by a supervisor call whose new PSW is a wait, after
    /// which no instruction of the run follows.
    #[test]
    fn a_run_that_ends_in_the_wait_state_says_so() {
        let mem = storage(64 * 1024);
        // SVC 0; the supervisor-call new PSW a disabled wait.
        mem.write(0x1300, &[0x0A, 0x00]).unwrap();
        mem.write(96, &[0, 0x02, 0, 0, 0, 0, 0x12, 0x00]).unwrap();
        let config = bounded(Duration::from_secs(2));
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        cpu1.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x13, 0x00]);
        let (n, step) = cpu1.run(&mem, 10);
        assert!(matches!(step, Step::SupervisorCall(_)), "{step:?}");
        assert_eq!((n, cpu1.psw.wait), (1, true));
        assert_eq!((config.told(1), config.progress(1)), (None, 1));
        assert_eq!(cpu0.run(&mem, MANY), (MANY, Step::Executed));
        assert_eq!(cpu0.lead_waits(), Waits::default());
    }

    /// A long move and a long compare are one instruction each, and one
    /// more of progress for every [`UNIT`] bytes: 16 in a mebibyte and
    /// three bytes.
    #[test]
    fn a_long_move_or_compare_is_seen_to_move() {
        const LENGTH: u32 = (1 << 20) + 3;
        let mem = storage(5 << 20);
        // MVCL 2,4 and CLCL 2,4.
        mem.write(0x1000, &[0x0E, 0x24, 0x0F, 0x24]).unwrap();
        mem.write(0x30_0000, &[0xC1; 4096]).unwrap();
        let config = bounded(LIMIT);
        let mut cpu = config.cpu(1);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        for (k, told) in [(0u64, 17u64), (1, 34)] {
            cpu.gpr[2] = 0x10_0000;
            cpu.gpr[3] = LENGTH;
            cpu.gpr[4] = 0x30_0000;
            cpu.gpr[5] = LENGTH;
            assert_eq!(cpu.run(&mem, 1), (1, Step::Executed), "{k}");
            assert_eq!((cpu.gpr[3], cpu.gpr[5], cpu.psw.cc), (0, 0, 0), "{k}");
            assert_eq!(config.told(1), Some(told), "{k}");
        }
        assert_eq!(mem.read_u32(0x10_0000 + 4096).unwrap(), 0);
        assert_eq!(mem.read_u32(0x10_0000).unwrap(), 0xC1C1_C1C1);
        // COMPARE UNTIL SUBSTRING EQUAL of the instructions beyond S/370
        // likewise: CUSE 2,4 with nothing equal.
        let cuse = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "hercules-cuse")
            .unwrap();
        cpu.facilities.insert(cuse.index);
        mem.write(0x1004, &[0xB2, 0x57, 0x00, 0x24]).unwrap();
        mem.write(0x1F_0000, &vec![0xFF; LENGTH as usize]).unwrap();
        cpu.gpr[0] = 2;
        cpu.gpr[2] = 0x1F_0000;
        cpu.gpr[3] = LENGTH;
        cpu.gpr[4] = 0x30_0000;
        cpu.gpr[5] = LENGTH;
        assert_eq!(cpu.run(&mem, 1), (1, Step::Executed));
        assert_eq!((cpu.gpr[3], cpu.gpr[5], cpu.psw.cc), (0, 0, 2));
        assert_eq!(config.told(1), Some(51));
    }

    /// A run's STORE CLOCK makes the CPU's progress known each time: a
    /// loop of it (MVS waits so for the clock's next second) takes many
    /// times a look's 1,024 instructions of the common kind, and would
    /// be taken to stand still between two looks. The host's clock,
    /// which each STORE CLOCK reads, notes here the progress it finds.
    #[test]
    fn a_run_of_store_clock_is_seen_to_move() {
        let mem = storage(64 * 1024);
        // STCK X'800' and a branch back.
        mem.write(0x1300, &[0xB2, 0x05, 0x08, 0x00, 0x47, 0xF0, 0x13, 0x00])
            .unwrap();
        let config = bounded(LIMIT);
        let mut cpu = config.cpu(1);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x13, 0x00]);
        cpu.gpr[1] = 0x1000;
        cpu.virtual_wait = false;
        let found = Arc::new(Mutex::new(Vec::new()));
        let epoch = Instant::now();
        cpu.host_clock = Some(HostClock::new({
            let (config, found) = (config.clone(), Arc::clone(&found));
            move || {
                found.lock().unwrap().push(config.told(1));
                (epoch.elapsed().as_nanos() * 512 / 125) as u64
            }
        }));
        // Fewer instructions than a look's: nothing but STORE CLOCK
        // tells within the run.
        assert_eq!(cpu.run(&mem, 64), (64, Step::Executed));
        // The CPU is running from the run's begin, and its progress
        // goes on with each.
        let found: Option<Vec<u64>> = found.lock().unwrap().iter().copied().collect();
        let mut found = found.expect("running");
        found.dedup();
        assert!(found.len() >= 32, "{found:?}");
        assert!(found.is_sorted(), "{found:?}");
        assert_eq!(config.told(1), Some(64));
    }

    /// A CPU that a step put into the wait state looks at no other CPU
    /// and waits for none, though the look is due with that step and
    /// would say so: CPU 0 is running and has stood still since CPU 1's
    /// note, more than the bound and the time ago. (CPU 1's looks are at
    /// its instructions 1,024 and 2,048, within its first run, and at
    /// 3,100 and 5,100, at the ends of runs: none of them is more than
    /// the bound after the note at 1,024. Its LOAD PSW is the 6,124th.)
    #[test]
    fn a_cpu_that_enters_the_wait_state_waits_for_none() {
        let mem = storage(64 * 1024);
        // BCT 2,* and LPSW of an enabled wait: it is not for being
        // disabled that the CPU does not wait.
        mem.write(0x1300, &[0x46, 0x20, 0x13, 0x00, 0x82, 0x00, 0x13, 0x10])
            .unwrap();
        mem.write(0x1310, &[0xFF, 0x02, 0, 0, 0, 0, 0x12, 0x00])
            .unwrap();
        let config = bounded(Duration::from_secs(2));
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        cpu1.psw = Psw::from_bytes([0xFF, 0, 0, 0, 0, 0, 0x13, 0x00]);
        cpu1.gpr[2] = 6_123;
        assert_eq!(cpu0.run(&mem, 20_000), (20_000, Step::Executed));
        assert_eq!(cpu1.run(&mem, 2_100), (2_100, Step::Executed));
        std::thread::sleep(STILL * 25);
        for _ in 0..3 {
            assert_eq!(cpu1.run(&mem, 1_000), (1_000, Step::Executed));
        }
        assert_eq!(cpu1.run(&mem, 2_000), (1_025, Step::Wait));
        assert_eq!(config.told(1), None);
        assert_eq!(config.progress(1), 6_125);
        assert_eq!(cpu1.lead_waits(), Waits::default());
        assert_eq!(config.told(0), Some(20_000));
    }

    /// Storage with a loop that a disabled CPU 0 leaves after 30,000
    /// instructions (BCT 2,*) for SET SYSTEM MASK with all ones and the
    /// common loop; the two CPUs, CPU 1 having run and standing still;
    /// and CPU 0 run 20,000 instructions, with a pause, so that it is
    /// beyond the bound and the time: no wait, but one owed.
    fn disabled_and_beyond(limit: Duration) -> (MainStorage, Cpu, Cpu) {
        let mem = storage(64 * 1024);
        mem.write(
            0x1300,
            &[
                0x46, 0x20, 0x13, 0x00, 0x80, 0x00, 0x13, 0x10, 0x47, 0xF0, 0x12, 0x00,
            ],
        )
        .unwrap();
        mem.write(0x1310, &[0xFF]).unwrap();
        let config = bounded(limit);
        let (mut cpu0, mut cpu1) = (at_loop(&config, 0), at_loop(&config, 1));
        cpu0.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x13, 0x00]);
        cpu0.gpr[2] = 30_000;
        cpu1.run(&mem, 20_000);
        assert_eq!(config.told(1), Some(20_000));
        assert_eq!(cpu0.run(&mem, 10_000), (10_000, Step::Executed));
        std::thread::sleep(STILL * 25);
        assert_eq!(cpu0.run(&mem, 10_000), (10_000, Step::Executed));
        assert_eq!(cpu0.lead_waits(), Waits::default());
        assert!(cpu0.lead.as_ref().unwrap().owed);
        (mem, cpu0, cpu1)
    }

    /// A CPU that is disabled does not wait, however far it is beyond
    /// the bound and the time. The wait is owed, and it comes with the
    /// instruction that enables the CPU, not with the next look, which
    /// here would be some 240 instructions later.
    #[test]
    fn a_disabled_cpu_waits_when_it_is_enabled() {
        let limit = Duration::from_millis(5);
        let (mem, mut cpu0, _cpu1) = disabled_and_beyond(limit);
        // The rest of its loop: disabled still.
        assert_eq!(cpu0.run(&mem, 10_000), (10_000, Step::Executed));
        assert!(!cpu0.psw.enabled());
        assert_eq!(cpu0.lead_waits(), Waits::default());
        // SET SYSTEM MASK: the wait, to the limit, as CPU 1 does not
        // move.
        assert_eq!(cpu0.run(&mem, 1), (1, Step::Executed));
        assert!(cpu0.psw.enabled());
        let waits = cpu0.lead_waits();
        assert_eq!((waits.waits, waits.limits), (1, 1), "{waits:?}");
        assert!(waits.waited >= limit);
        assert!(!cpu0.lead.as_ref().unwrap().owed);
    }

    /// What is owed is a wait for a CPU that still stands still: when it
    /// runs no more by the time this CPU is enabled, nothing is owed and
    /// there is no wait.
    #[test]
    fn nothing_is_owed_for_a_cpu_that_runs_no_more() {
        let (mem, mut cpu0, cpu1) = disabled_and_beyond(Duration::from_secs(2));
        cpu1.rests();
        assert_eq!(cpu0.run(&mem, 10_000), (10_000, Step::Executed));
        assert!(!cpu0.lead.as_ref().unwrap().owed);
        assert_eq!(cpu0.run(&mem, 1), (1, Step::Executed));
        assert!(cpu0.psw.enabled());
        assert_eq!(cpu0.lead_waits(), Waits::default());
    }

    /// A CPU that waits for another is not running meanwhile: it is not
    /// one that the host holds up, and the CPU it waits for does not
    /// wait for it in turn when it comes back. CPU 0 is on a thread; CPU
    /// 1, stepped here, runs and then makes no progress. The wait ends
    /// when CPU 1 runs no more, with its progress as it was (its thread
    /// rests, or ends with the machine), and when it moves.
    #[test]
    fn a_cpu_that_waits_is_not_running_for_the_others() {
        let mem = Arc::new(storage(64 * 1024));
        let config = bounded(Duration::from_secs(20));
        let mut cpu1 = at_loop(&config, 1);
        cpu1.run(&mem, 20_000);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (config, mem, stop) = (config.clone(), Arc::clone(&mem), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut cpu0 = at_loop(&config, 0);
                while !stop.load(Ordering::Relaxed) {
                    cpu0.run(&mem, 10_000);
                }
                cpu0.rests();
                cpu0.lead_waits()
            })
        };
        // CPU 0 goes on beyond the bound, past `after`, and then runs no
        // more: it waits. Its progress then.
        let waits_past = |after: u64| {
            let began = Instant::now();
            while config.told(0).is_some() || config.progress(0) <= after {
                assert!(
                    began.elapsed() < Duration::from_secs(10),
                    "CPU 0 does not wait"
                );
                std::thread::sleep(Duration::from_micros(100));
            }
            config.progress(0)
        };
        let first = waits_past(BOUND);
        assert!(config.is_running(1) && !config.is_running(0));
        // CPU 1's thread rests: CPU 0 goes on, though CPU 1 has not
        // moved.
        cpu1.rests();
        let began = Instant::now();
        while config.progress(0) == first {
            assert!(began.elapsed() < Duration::from_secs(10), "CPU 0 waits on");
            std::thread::sleep(Duration::from_micros(100));
        }
        // CPU 1 runs again and stands still: CPU 0 waits once more.
        cpu1.run(&mem, 20_000);
        waits_past(config.progress(0) + BOUND);
        // CPU 1 moves, and is not held up by the CPU that waited for it;
        // CPU 0 goes on, to the end of its thread.
        stop.store(true, Ordering::Relaxed);
        while !thread.is_finished() {
            cpu1.run(&mem, 10_000);
        }
        let waits = thread.join().unwrap();
        assert!(waits.waits >= 2 && waits.limits == 0, "{waits:?}");
        assert_eq!(cpu1.lead_waits().limits, 0);
    }
}
