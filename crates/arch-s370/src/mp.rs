//! The CPUs of a multiprocessing configuration (GA22-7000-10 pp. 4-38 to
//! 4-44, D51). The CPUs share main storage, which the caller passes to
//! each, and one I/O configuration ([`crate::Io`]), whose channel sets
//! are connected to the CPUs. What a CPU must know of the others is here:
//! the state each last made known (for SIGNAL PROCESSOR, and for
//! DISCONNECT CHANNEL SET, which may take a set from a stopped or
//! check-stopped CPU), and for each CPU what the others left for it: the
//! external call, the emergency signals and the malfunction alerts
//! pending, and the orders it has accepted and not yet performed.
//!
//! The CPU addresses are 0 to n-1, and channel set k has CPU k as its
//! home CPU (D51, as Hercules connects them; which CPU is home to which
//! set is model dependent, p. 4-43). A device is in the channel set of its
//! paths (D55): after a system reset only the home CPU of its set starts
//! I/O at it and takes its interruptions, until the program moves the set
//! with CONNECT and DISCONNECT CHANNEL SET.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use crate::cpu::{Cpu, RunState};

/// The most CPUs a configuration may have (CPU addresses 0 to 15).
pub const MAX_CPUS: u16 = 16;

/// No CPU: no external call pending.
const NONE: u32 = u32::MAX;

/// The orders a CPU has accepted by SIGNAL PROCESSOR and not yet
/// performed (p. 4-39): it performs them at its next interruption point,
/// in the stopped state as well. Each stays in the CPU's mailbox until it
/// is performed, and until then the CPU is busy to every order but the
/// resets (p. 4-40, conditions 3 and 4): a start or reset at once, a stop
/// when the CPU has entered the stopped state, a stop and store status
/// when the status is stored, a restart when its interruption is taken
/// ([`Configuration::performed`]).
pub(crate) mod order {
    pub const START: u32 = 1 << 0;
    pub const STOP: u32 = 1 << 1;
    pub const RESTART: u32 = 1 << 2;
    /// Stop and store status.
    pub const STORE_STATUS: u32 = 1 << 3;
    pub const CPU_RESET: u32 = 1 << 4;
    pub const INITIAL_CPU_RESET: u32 = 1 << 5;
    /// Store extended status at address (ESA/390's, with the basic
    /// floating-point extensions): the areas are in the mailbox
    /// ([`super::Configuration::store_extended`]).
    pub const STORE_EXTENDED: u32 = 1 << 7;
    /// Another CPU executed INVALIDATE PAGE TABLE ENTRY, which clears the
    /// TLB entries of the page in all CPUs of the configuration
    /// (GA22-7000-10 p. 10-12): not an order of SIGNAL PROCESSOR, and the
    /// CPU is not busy for it.
    pub const PURGE_TLB: u32 = 1 << 8;
    /// The operator changed the address compares or the rate control
    /// (D218): the CPU takes what applies to it now
    /// ([`crate::compare`]). Not an order of SIGNAL PROCESSOR, and the
    /// CPU is not busy for it.
    pub const TESTS: u32 = 1 << 9;
    /// What other CPUs leave for a CPU besides the orders of SIGNAL
    /// PROCESSOR.
    pub const NOT_SIGP: u32 = PURGE_TLB | TESTS;
}

/// What the CPUs of a configuration know of each other.
#[derive(Clone)]
pub struct Configuration(Arc<Shared>);

struct Shared {
    /// The channels and devices, shared by the CPUs.
    io: crate::Io,
    /// The facilities installed, the same on every CPU (D56).
    facilities: crate::FacilitySet,
    /// By CPU address.
    cpus: Box<[Mailbox]>,
    /// The signaling facility: one SIGNAL PROCESSOR at a time uses it;
    /// another CPU that finds it in use gets cc 2 (p. 4-40, condition 1).
    signaling: Mutex<()>,
    /// The TOD clocks, one per CPU (D124, amending D51; pp. 4-23, 4-24),
    /// by CPU address: what each CPU made known of its clock when it last
    /// set, started or stopped it. A CPU keeps its clock's value itself.
    clocks: Mutex<Box<[ClockRecord]>>,
    /// Two running clocks differ in bits 32-63: the TOD-clock sync check
    /// (p. 6-12), for every CPU whose clock runs.
    sync_check: AtomicBool,
    /// The running clocks have one offset: STORE CLOCK's values are unique
    /// across the CPUs (p. 4-25).
    in_step: AtomicBool,
    /// The least value the next STORE CLOCK may store while the clocks are
    /// in step: two never store the same value, on any CPU (p. 4-25).
    next_stck: AtomicU64,
    /// X'75' and the host's sockets, when the facility `tcpip` is
    /// installed.
    tcpip: std::sync::OnceLock<Arc<crate::Tcpip>>,
    /// The longest wait of a CPU for one that the host holds up, in
    /// microseconds, where the CPUs are on threads of their own
    /// ([`Configuration::bound_leads`]); zero where no CPU waits.
    lead_limit: AtomicU64,
    /// The wrapping keys of the message-security-assist extension 3 and
    /// their verification patterns, "for each configuration"
    /// (SA22-7832-12, p. 7-431).
    wrapping: Mutex<Wrapping>,
    /// The address compares, the CPUs' rate controls and the trace of
    /// the matches (D218).
    tests: crate::compare::Tests,
}

/// The wrapping keys' source and the keys of its current generation;
/// the blocks drawn from the same source for PRNO-TRNG.
struct Wrapping {
    seed: [u8; 32],
    generation: u64,
    keys: ferrite_arch::msa::wrap::Keys,
    entropy: u64,
}

/// The seed of the wrapping keys of a configuration that is given none:
/// the tests, the lockstep and fuzz runs, which are to be repeatable.
const FIXED_SEED: [u8; 32] = *b"ferrite wrapping keys, fixed....";

/// What a CPU makes known of its TOD clock (D124).
#[derive(Clone, Copy, Debug, Default)]
struct ClockRecord {
    /// The clock's value less the CPU's time base, while it runs.
    offset: u64,
    /// Whether it runs (the set or not-set state).
    running: bool,
    /// The time base at which it last started running.
    since: u64,
}

/// What a CPU makes known to the others, and what they leave for it.
///
/// Each CPU's mailbox has cache lines of its own: 128 bytes, the line and
/// the one x86-64's prefetcher fetches with it. A CPU stores its progress
/// after each run and loads its `running` at each run's start
/// ([`crate::lead`]); with two CPUs' mailboxes in one line, these accesses
/// took the line from the other CPU at every run. Whether they shared a
/// line depended on where the allocator put the mailboxes: in a musl build
/// it cost an IPL of MVS/CE on two CPUs a third of its instructions per
/// second of the host.
#[repr(align(128))]
struct Mailbox {
    /// The state the CPU last made known.
    state: AtomicU8,
    /// The address of the CPU whose external call is pending, or
    /// [`NONE`]: one at a time (p. 6-12).
    external_call: AtomicU32,
    /// The emergency signals pending, a bit per sending CPU (bit k for
    /// CPU k, p. 6-11).
    emergency: AtomicU32,
    /// The malfunction alerts pending, a bit per CPU that entered the
    /// check-stop state (bit k for CPU k, pp. 6-12, 6-13; D118 Q3).
    malfunction: AtomicU32,
    /// The orders accepted and not yet performed ([`order`]); the CPU
    /// removes each when it has performed it.
    orders: AtomicU32,
    /// The save area's and the extended save area's absolute addresses
    /// of an accepted store extended status at address, in the left and
    /// the right word.
    extended: AtomicU64,
    /// Whether the CPU is running, and its progress, as it last made
    /// them known for the bound on a CPU's lead ([`crate::lead`]).
    running: AtomicBool,
    progress: AtomicU64,
    /// The base of the CPU's access cache, which the other CPUs clear
    /// when they set a key ([`Configuration::keys_set`]).
    acache: Arc<crate::acache::Base>,
}

// The mailboxes of two CPUs never share a cache line.
const _: () = assert!(core::mem::align_of::<Mailbox>() == 128);

impl Mailbox {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            external_call: AtomicU32::new(NONE),
            emergency: AtomicU32::new(0),
            malfunction: AtomicU32::new(0),
            orders: AtomicU32::new(0),
            extended: AtomicU64::new(0),
            running: AtomicBool::new(false),
            progress: AtomicU64::new(0),
            acache: Arc::default(),
        }
    }
}

fn encode(state: RunState) -> u8 {
    match state {
        RunState::Operating => 0,
        RunState::Stopped => 1,
        RunState::Load => 2,
        RunState::CheckStop => 3,
    }
}

fn decode(state: u8) -> RunState {
    match state {
        1 => RunState::Stopped,
        2 => RunState::Load,
        3 => RunState::CheckStop,
        _ => RunState::Operating,
    }
}

impl Configuration {
    /// A configuration of `cpus` CPUs with the CPU addresses 0 to n-1,
    /// all operating, and an I/O configuration without channels yet, in
    /// which channel set k is connected to CPU k (D51). Each CPU is made
    /// by [`Self::cpu`], on the thread it runs on, with the standard
    /// facilities installed (D56).
    pub fn new(cpus: u16) -> Self {
        Self::with_facilities(cpus, ferrite_isa::S370_STANDARD_FACILITIES)
    }

    /// A configuration of `cpus` CPUs, each with the facilities
    /// `facilities` installed (D56; [`crate::facilities`] makes them from
    /// `cpc.toml`).
    pub fn with_facilities(cpus: u16, facilities: crate::FacilitySet) -> Self {
        assert!((1..=MAX_CPUS).contains(&cpus), "1 to {MAX_CPUS} CPUs");
        let io = crate::Io::default();
        io.set_cpus(cpus);
        io.set_idaws(crate::io::idaws_of(&facilities));
        let mailboxes = (0..cpus).map(|_| Mailbox::new()).collect();
        Self(Arc::new(Shared {
            io,
            facilities,
            cpus: mailboxes,
            signaling: Mutex::new(()),
            clocks: Mutex::new(
                vec![
                    ClockRecord {
                        running: true,
                        ..ClockRecord::default()
                    };
                    usize::from(cpus)
                ]
                .into_boxed_slice(),
            ),
            sync_check: AtomicBool::new(false),
            in_step: AtomicBool::new(true),
            next_stck: AtomicU64::new(0),
            tcpip: std::sync::OnceLock::new(),
            lead_limit: AtomicU64::new(0),
            wrapping: Mutex::new(Wrapping {
                seed: FIXED_SEED,
                generation: 0,
                keys: ferrite_arch::msa::wrap::Keys::derive(&FIXED_SEED, 0),
                entropy: 0,
            }),
            tests: crate::compare::Tests::new(cpus),
        }))
    }

    /// The wrapping keys of the message-security-assist extension 3 and
    /// their verification patterns, as they are now.
    pub fn wrapping_keys(&self) -> ferrite_arch::msa::wrap::Keys {
        self.0.wrapping.lock().unwrap().keys
    }

    /// The power-on reset's wrapping keys from `seed`, the first
    /// generation of keys (a model choice: the manual has new keys at
    /// each clear reset and says nothing of the power-on reset; the
    /// registers need keys before the first). `ferrite run` gives the
    /// host's randomness; a configuration that is given none has a fixed
    /// seed, so that its runs repeat.
    pub fn seed_wrapping_keys(&self, seed: [u8; 32]) {
        *self.0.wrapping.lock().unwrap() = Wrapping {
            seed,
            generation: 0,
            keys: ferrite_arch::msa::wrap::Keys::derive(&seed, 0),
            entropy: 0,
        };
    }

    /// The bytes of PRNO-TRNG, the message-security-assist extension 7's
    /// "random numbers in the form of raw entropy, produced directly by a
    /// hardware source" and the conditioned ones (SA22-7832-12, p.
    /// 7-362): a host has no such source, so both are the next blocks of
    /// SHA-512 in counter mode over the configuration's seed, SHA-512(
    /// "entropy" || seed || n), each call from a block of its own (the
    /// host's randomness, a generator from a fixed value where the run is
    /// to repeat). They are as random as the seed: the host's in `ferrite
    /// run`, fixed in the tests.
    pub fn entropy(&self, out: &mut [u8]) {
        let mut w = self.0.wrapping.lock().unwrap();
        for chunk in out.chunks_mut(64) {
            let mut message = b"entropy".to_vec();
            message.extend_from_slice(&w.seed);
            message.extend_from_slice(&w.entropy.to_be_bytes());
            let block = ferrite_arch::msa::drng::digest(&message);
            chunk.copy_from_slice(&block[..chunk.len()]);
            w.entropy = w.entropy.wrapping_add(1);
        }
    }

    /// A clear reset's new set of wrapping keys and verification patterns
    /// (SA22-7832-12, pp. 4-80, 7-431): the next generation from the
    /// seed. Other resets leave them.
    pub fn new_wrapping_keys(&self) {
        let mut w = self.0.wrapping.lock().unwrap();
        w.generation += 1;
        w.keys = ferrite_arch::msa::wrap::Keys::derive(&w.seed, w.generation);
    }

    /// X'75' for the facility `tcpip`: its host sockets. Set once; later
    /// calls are ignored.
    pub fn set_tcpip(&self, tcpip: Arc<crate::Tcpip>) {
        let _ = self.0.tcpip.set(tcpip);
    }

    /// X'75' of the configuration, if set.
    pub fn tcpip(&self) -> Option<Arc<crate::Tcpip>> {
        self.0.tcpip.get().cloned()
    }

    /// A system reset of X'75': its conversations and sockets are
    /// gone.
    pub fn reset_tcpip(&self) {
        if let Some(t) = self.0.tcpip.get() {
            t.reset();
        }
    }

    /// The I/O configuration the CPUs share.
    pub fn io(&self) -> &crate::Io {
        &self.0.io
    }

    /// The CPU at `address` of the configuration, as [`Cpu::new`] makes
    /// one otherwise, with the address compares and the rate control that
    /// apply to it ([`crate::compare`]). Its caches are its own and stay
    /// on the thread that makes it.
    pub fn cpu(&self, address: u16) -> Cpu {
        assert!(address < self.cpus(), "a CPU address of the configuration");
        let mut cpu = Cpu::new();
        cpu.cpu_address = address;
        cpu.facilities = self.0.facilities;
        cpu.io = self.0.io.clone();
        cpu.config = self.clone();
        cpu.tests = self.tests_of(address);
        cpu.acache =
            crate::acache::ACache::of(Arc::clone(&self.mailbox(address).acache), self.cpus() > 1);
        let limit = self.0.lead_limit.load(Ordering::Relaxed);
        if limit != 0 && self.cpus() > 1 {
            cpu.lead = Some(Box::new(crate::lead::Lead::new(Duration::from_micros(
                limit,
            ))));
        }
        cpu
    }

    /// The CPUs of the configuration are each on a host thread of its
    /// own: a CPU that goes on while another is running and makes no
    /// progress, because the host does not run its thread, waits for it,
    /// at most `limit` (D96; the rule and what it bounds: `lead.rs`).
    /// For the CPUs made after the call ([`Self::cpu`]); in a
    /// configuration of one CPU it is nothing. The caller tells when a
    /// CPU's thread rests ([`Cpu::rests`]). Not for CPUs that are
    /// stepped in turn on one thread: each would wait for those that
    /// are not being stepped.
    pub fn bound_leads(&self, limit: Duration) {
        let micros = u64::try_from(limit.as_micros()).unwrap_or(u64::MAX);
        self.0.lead_limit.store(micros.max(1), Ordering::Relaxed);
    }

    /// The CPU at `cpu` is running, or not ([`crate::lead`]). What the
    /// CPUs make known for the bound on a lead is looked at again and
    /// again and ordered with nothing else: relaxed.
    #[inline]
    pub(crate) fn tell_running(&self, cpu: u16, running: bool) {
        let m = self.mailbox(cpu);
        if m.running.load(Ordering::Relaxed) != running {
            m.running.store(running, Ordering::Relaxed);
        }
    }

    /// The progress of the CPU at `cpu`.
    #[inline]
    pub(crate) fn tell_progress(&self, cpu: u16, progress: u64) {
        self.mailbox(cpu)
            .progress
            .store(progress, Ordering::Relaxed);
    }

    /// Whether the CPU at `cpu` last made known that it is running, in
    /// a configuration that bounds its CPUs' leads
    /// ([`Self::bound_leads`]): operating and not in the wait state, not
    /// in an instruction that calls the host, and its thread not at
    /// rest. Another CPU waits only for one that is. Never in a
    /// configuration without the bound.
    pub fn is_running(&self, cpu: u16) -> bool {
        self.0
            .cpus
            .get(usize::from(cpu))
            .is_some_and(|m| m.running.load(Ordering::Relaxed))
    }

    /// The progress the CPU at `cpu` last made known, if it is running.
    #[inline]
    pub(crate) fn told(&self, cpu: u16) -> Option<u64> {
        let m = self.mailbox(cpu);
        m.running
            .load(Ordering::Relaxed)
            .then(|| m.progress.load(Ordering::Relaxed))
    }

    /// The progress the CPU at `cpu` last made known, running or not.
    #[cfg(test)]
    pub(crate) fn progress(&self, cpu: u16) -> u64 {
        self.mailbox(cpu).progress.load(Ordering::Relaxed)
    }

    /// The number of CPUs, with the addresses 0 to n-1.
    pub fn cpus(&self) -> u16 {
        self.0.cpus.len() as u16
    }

    /// The address compares, the rate controls and the trace.
    pub(crate) fn tests(&self) -> &crate::compare::Tests {
        &self.0.tests
    }

    fn mailbox(&self, cpu: u16) -> &Mailbox {
        &self.0.cpus[usize::from(cpu)]
    }

    /// The CPU at `cpu` makes its state known to the others.
    #[inline]
    pub(crate) fn publish(&self, cpu: u16, state: RunState) {
        if let Some(m) = self.0.cpus.get(usize::from(cpu)) {
            let state = encode(state);
            if m.state.load(Ordering::Relaxed) != state {
                m.state.store(state, Ordering::Release);
            }
        }
    }

    /// The state the CPU at `cpu` last made known, if it is in the
    /// configuration.
    pub(crate) fn state(&self, cpu: u16) -> Option<RunState> {
        self.0
            .cpus
            .get(usize::from(cpu))
            .map(|m| decode(m.state.load(Ordering::Acquire)))
    }

    /// Whether every CPU is in the stopped state, for a thread beside the
    /// CPUs to ask: it keeps nothing of the configuration, which holds the
    /// devices. Yes once the configuration is gone.
    pub fn all_stopped(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let shared = Arc::downgrade(&self.0);
        move || {
            shared.upgrade().is_none_or(|s| {
                let mut states = s.cpus.iter().map(|m| m.state.load(Ordering::Acquire));
                states.all(|state| decode(state) == RunState::Stopped)
            })
        }
    }

    /// The signaling facility for one SIGNAL PROCESSOR, unless another CPU
    /// uses it now (busy).
    pub(crate) fn signaling(&self) -> Option<MutexGuard<'_, ()>> {
        match self.0.signaling.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Makes an external call from the CPU at `from` pending in the CPU
    /// at `cpu`, unless one is pending there already (false).
    pub(crate) fn call(&self, cpu: u16, from: u16) -> bool {
        let made = self
            .mailbox(cpu)
            .external_call
            .compare_exchange(NONE, u32::from(from), Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        self.0.io.wake(cpu);
        made
    }

    /// The CPU whose external call is pending in the CPU at `cpu`.
    #[inline]
    pub(crate) fn external_call(&self, cpu: u16) -> Option<u16> {
        match self.mailbox(cpu).external_call.load(Ordering::Acquire) {
            NONE => None,
            from => Some(from as u16),
        }
    }

    /// Makes an emergency signal from the CPU at `from` pending in the CPU
    /// at `cpu`.
    pub(crate) fn signal_emergency(&self, cpu: u16, from: u16) {
        self.mailbox(cpu)
            .emergency
            .fetch_or(1 << from, Ordering::AcqRel);
        self.0.io.wake(cpu);
    }

    /// The emergency signals pending in the CPU at `cpu`, a bit per sending
    /// CPU.
    #[inline]
    pub(crate) fn emergency_signals(&self, cpu: u16) -> u32 {
        self.mailbox(cpu).emergency.load(Ordering::Acquire)
    }

    /// The external call or the emergency signal from `from` is presented
    /// to the CPU at `cpu`: it is no longer pending.
    pub(crate) fn clear_external_call(&self, cpu: u16) {
        self.mailbox(cpu)
            .external_call
            .store(NONE, Ordering::Release);
    }

    pub(crate) fn clear_emergency(&self, cpu: u16, from: u16) {
        self.mailbox(cpu)
            .emergency
            .fetch_and(!(1 << from), Ordering::AcqRel);
    }

    /// The malfunction alerts pending in the CPU at `cpu`, a bit per CPU
    /// that sent one.
    #[inline]
    pub(crate) fn malfunction_alerts(&self, cpu: u16) -> u32 {
        self.mailbox(cpu).malfunction.load(Ordering::Acquire)
    }

    /// The malfunction alert from `from` is presented to the CPU at
    /// `cpu`: it is no longer pending (p. 6-13).
    pub(crate) fn clear_malfunction(&self, cpu: u16, from: u16) {
        self.mailbox(cpu)
            .malfunction
            .fetch_and(!(1 << from), Ordering::AcqRel);
    }

    /// The CPU at `cpu` enters the check-stop state (D118): under the
    /// signaling facility, so that no SIGNAL PROCESSOR finds it in its
    /// former state and leaves an order after this, it makes the state
    /// known and drops the orders it had accepted and not yet performed
    /// but those of `keep`; then each other CPU of the configuration gets
    /// a malfunction alert from it (p. 6-12).
    pub(crate) fn enter_check_stop(&self, cpu: u16, keep: u32) {
        {
            let _facility = self
                .0
                .signaling
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.publish(cpu, RunState::CheckStop);
            self.mailbox(cpu).orders.fetch_and(keep, Ordering::AcqRel);
        }
        for other in (0..self.cpus()).filter(|&c| c != cpu) {
            self.mailbox(other)
                .malfunction
                .fetch_or(1 << cpu, Ordering::AcqRel);
            self.0.io.wake(other);
        }
    }

    /// A CPU reset of the CPU at `cpu` clears its external call, its
    /// emergency signals and its malfunction alerts (pp. 6-11 to 6-13).
    pub(crate) fn clear_signals(&self, cpu: u16) {
        let m = self.mailbox(cpu);
        m.external_call.store(NONE, Ordering::Release);
        m.emergency.store(0, Ordering::Release);
        m.malfunction.store(0, Ordering::Release);
    }

    /// Leaves orders for the CPU at `cpu`.
    pub(crate) fn post(&self, cpu: u16, orders: u32) {
        self.mailbox(cpu).orders.fetch_or(orders, Ordering::AcqRel);
        self.0.io.wake(cpu);
    }

    /// Store extended status at address for the CPU at `cpu`, with the
    /// save area at `save` and the extended save area at `extended`
    /// (absolute addresses, both available).
    pub(crate) fn post_store_extended(&self, cpu: u16, save: u32, extended: u32) {
        self.mailbox(cpu).extended.store(
            u64::from(save) << 32 | u64::from(extended),
            Ordering::Release,
        );
        self.post(cpu, order::STORE_EXTENDED);
    }

    /// The save area and the extended save area of the CPU's accepted
    /// store extended status at address.
    pub(crate) fn store_extended(&self, cpu: u16) -> (u32, u32) {
        let both = self.mailbox(cpu).extended.load(Ordering::Acquire);
        ((both >> 32) as u32, both as u32)
    }

    /// The orders the CPU at `cpu` has accepted and not yet performed.
    #[inline]
    pub(crate) fn orders(&self, cpu: u16) -> u32 {
        self.mailbox(cpu).orders.load(Ordering::Acquire)
    }

    /// The CPU at `cpu` set, started or stopped its TOD clock (D124): from
    /// the time base `base` on it runs, or not, with `offset`. `set` for a
    /// SET CLOCK, after which STORE CLOCK's values so far bound no other.
    pub(crate) fn publish_clock(&self, cpu: u16, offset: u64, running: bool, base: u64, set: bool) {
        let mut clocks = self.0.clocks.lock().unwrap();
        clocks[usize::from(cpu)] = ClockRecord {
            offset,
            running,
            since: base,
        };
        let mut running = clocks.iter().filter(|c| c.running).map(|c| c.offset);
        let first = running.next();
        let (mut low, mut all) = (false, true);
        for offset in running {
            let first = first.unwrap_or(offset);
            low |= offset as u32 != first as u32;
            all &= offset == first;
        }
        if set {
            self.0.next_stck.store(0, Ordering::Release);
        }
        self.0.sync_check.store(low, Ordering::Release);
        self.0.in_step.store(all, Ordering::Release);
    }

    /// The first carry into zeros in bits 32-63 of a running clock of
    /// another CPU than `cpu` after the time base `after`: its time base,
    /// and that CPU (pp. 4-24, 10-39). A clock counts from where it last
    /// started; it is seen as it is now.
    pub(crate) fn first_carry(&self, cpu: u16, after: u64) -> Option<(u64, u16)> {
        let clocks = self.0.clocks.lock().unwrap();
        (0..clocks.len())
            .filter(|&c| c != usize::from(cpu) && clocks[c].running)
            .map(|c| {
                let clock = clocks[c];
                // From the later of the two, the next time base at which
                // the clock's bits 32-63 become zero.
                let from = if clock.since.wrapping_sub(after) as i64 > 0 {
                    clock.since
                } else {
                    after
                }
                .wrapping_add(1);
                let to_zero = u64::from(from.wrapping_add(clock.offset).wrapping_neg() as u32);
                (from.wrapping_add(to_zero), c as u16)
            })
            .min_by_key(|&(at, _)| at.wrapping_sub(after))
    }

    /// Two running clocks differ in bits 32-63 (p. 6-12).
    #[inline]
    pub(crate) fn sync_check(&self) -> bool {
        self.0.sync_check.load(Ordering::Acquire)
    }

    /// IPTE on the CPU at `cpu`: the other CPUs clear their TLBs at their
    /// next interruption point, where a run looks for a signal (D53).
    pub(crate) fn purge_tlbs(&self, cpu: u16) {
        for other in (0..self.cpus()).filter(|&c| c != cpu) {
            self.post(other, order::PURGE_TLB);
        }
    }

    /// SET STORAGE KEY (EXTENDED) on the CPU at `cpu`, after the key was
    /// set: the other CPUs' access caches out of use, so that each finds
    /// the key at its next access (GA22-7000-10 p. 5-28, D127). The fence
    /// pairs with the one of [`crate::acache::ACache::enable`].
    ///
    /// The key's store, the count of the keys' generation and the clear
    /// are each relaxed: the fence alone orders the first two before the
    /// clear, for the compiler and for a host that does not keep stores in
    /// order (aarch64). With the fence of `enable` it rules out that
    /// another CPU stores its base over the clear and still reads the
    /// generation from before, which would leave that CPU's cache in use
    /// with the old keys and no clear to find. The tests hardly reach it:
    /// this CPU fences again before its next store, where it puts its own
    /// cache in use (a handler's step, a run's start), so that a program
    /// sees the order without it; what is left is another CPU putting its
    /// cache in use between the clear and the count becoming visible
    /// (D127 Q4).
    pub(crate) fn keys_set(&self, cpu: u16) {
        if self.cpus() < 2 {
            return;
        }
        fence(Ordering::SeqCst);
        for other in (0..self.cpus()).filter(|&c| c != cpu) {
            self.mailbox(other).acache.clear();
        }
    }

    /// The value STORE CLOCK stores when the clock reads `value` (made
    /// unique on its CPU already): the value, or while the running clocks
    /// are in step, if a STORE CLOCK on any CPU stored as much or more
    /// since a clock was set, one more than that (p. 4-25: bits to the
    /// right of the position incremented may be set to make it unique).
    pub(crate) fn unique_clock(&self, value: u64) -> u64 {
        if !self.0.in_step.load(Ordering::Acquire) {
            return value;
        }
        let mut next = self.0.next_stck.load(Ordering::Acquire);
        loop {
            let v = value.max(next);
            match self.0.next_stck.compare_exchange_weak(
                next,
                v.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return v,
                Err(now) => next = now,
            }
        }
    }

    /// The CPU at `cpu` has performed `orders`: it is no longer busy for
    /// them (p. 4-40).
    pub(crate) fn performed(&self, cpu: u16, orders: u32) {
        if orders != 0 {
            self.mailbox(cpu)
                .orders
                .fetch_and(!orders, Ordering::AcqRel);
        }
    }

    /// The orders of the CPU at `cpu` not yet performed are lost, by a
    /// reset from outside SIGNAL PROCESSOR (p. 4-41). A change of the
    /// address compares or the rate control (D218) is no order of SIGNAL
    /// PROCESSOR's: it stays, to be taken, as the change itself does.
    pub(crate) fn drop_orders(&self, cpu: u16) {
        self.mailbox(cpu)
            .orders
            .fetch_and(order::TESTS, Ordering::AcqRel);
    }
}

/// A uniprocessor: one CPU, with the address 0.
impl Default for Configuration {
    fn default() -> Self {
        Self::new(1)
    }
}

/// Configurations are equal when they are the same configuration.
impl PartialEq for Configuration {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Configuration {}

impl fmt::Debug for Configuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let states: Vec<RunState> = (0..self.cpus()).filter_map(|c| self.state(c)).collect();
        f.debug_struct("Configuration")
            .field("states", &states)
            .finish()
    }
}

/// The configuration is shared by the CPUs, each on its thread.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<Configuration>();
};

/// The CPUs of a configuration of `cpus` CPUs ([`Configuration::new`]),
/// all made on this thread.
pub fn configuration(cpus: u16) -> Vec<Cpu> {
    let config = Configuration::new(cpus);
    (0..cpus).map(|address| config.cpu(address)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChannelType, Psw, Reset, Step};
    use ferrite_ccw::loopback::Loopback;
    use ferrite_mem::MainStorage;

    /// The prefix of CPU 1; CPU 0 has prefix 0.
    const PREFIX_1: u64 = 0x4000;

    /// Two CPUs of one configuration, CPU 0 at X'1000' and CPU 1 at
    /// X'1100' (EC mode, disabled), each with its prefix area: the I/O new
    /// PSW (disabled, X'2000') and the CAW designating a read of 80 bytes
    /// to X'3000' at X'800'. A loopback device at I/O address X'00E'.
    fn two_cpus(code0: &[u8], code1: &[u8]) -> (Vec<Cpu>, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        let mut cpus = configuration(2);
        mem.write(0x1000, code0).unwrap();
        mem.write(0x1100, code1).unwrap();
        mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        for (cpu, prefix, at) in [(0, 0, 0x10u8), (1, PREFIX_1, 0x11)] {
            mem.write(prefix + 120, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            mem.write(prefix + 72, &0x0000_0800u32.to_be_bytes())
                .unwrap();
            cpus[cpu].prefix = prefix as u32;
            cpus[cpu].psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, at, 0x00]);
        }
        cpus[0].io.attach(
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(80)),
        );
        (cpus, mem)
    }

    #[test]
    fn the_wrapping_keys_by_generation() {
        // A fixed seed without one; the power-on reset's from a seed; each
        // clear reset the next generation; every CPU sees the same keys.
        use ferrite_arch::msa::wrap::Keys;
        let cpus = configuration(2);
        let config = &cpus[0].config;
        assert_eq!(config.wrapping_keys(), Keys::derive(&FIXED_SEED, 0));
        config.seed_wrapping_keys([9; 32]);
        assert_eq!(config.wrapping_keys(), Keys::derive(&[9; 32], 0));
        config.new_wrapping_keys();
        config.new_wrapping_keys();
        assert_eq!(config.wrapping_keys(), Keys::derive(&[9; 32], 2));
        assert_eq!(cpus[1].config.wrapping_keys(), Keys::derive(&[9; 32], 2));
        config.seed_wrapping_keys([9; 32]);
        assert_eq!(cpus[1].config.wrapping_keys(), Keys::derive(&[9; 32], 0));
    }

    #[test]
    fn the_entropy_in_counter_mode() {
        // SHA-512("entropy" || seed || n) for n = 0, 1, ..., 64 bytes of
        // each, every call from a block of its own; every CPU from the
        // same counter; a new seed from n = 0 again.
        use ferrite_arch::msa::drng::digest;
        let block =
            |seed: &[u8; 32], n: u64| digest(&[&b"entropy"[..], seed, &n.to_be_bytes()].concat());
        let cpus = configuration(2);
        let config = &cpus[0].config;
        let mut out = [0u8; 100];
        config.entropy(&mut out);
        assert_eq!(out[..64], block(&FIXED_SEED, 0));
        assert_eq!(out[64..], block(&FIXED_SEED, 1)[..36]);
        let mut out = [0u8; 10];
        cpus[1].config.entropy(&mut out);
        assert_eq!(out[..], block(&FIXED_SEED, 2)[..10]);
        config.seed_wrapping_keys([9; 32]);
        config.entropy(&mut out);
        assert_eq!(out[..], block(&[9; 32], 0)[..10]);
    }

    /// Enabled for I/O interruptions from channel 0 (EC mode).
    fn enable(cpu: &mut Cpu) {
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
    }

    fn executed(cpu: &mut Cpu, mem: &MainStorage) -> u8 {
        assert_eq!(cpu.step(mem), Step::Executed);
        cpu.psw.cc
    }

    /// While the CPU that started a program holds its I/O interruptions
    /// (D97), no other CPU takes the one that is pending: a channel set
    /// interrupts the CPU it is connected to and no other.
    #[test]
    fn what_a_cpu_holds_no_other_cpu_takes() {
        let sio_lr = [0x9C, 0x00, 0x00, 0x0E, 0x18, 0x11]; // SIO X'00E'; LR 1,1
        let (mut cpus, mem) = two_cpus(&sio_lr, &[0x18, 0x11, 0x18, 0x11]);
        cpus[0].io.untimed();
        enable(&mut cpus[0]);
        enable(&mut cpus[1]);
        cpus[1].cr[2] = 0xFFFF_FFFF;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_ne!(cpus[0].io_hold, 0);
        assert!(cpus[0].io_condition().is_none());
        assert!(cpus[1].io_condition().is_none());
        assert_eq!(cpus[1].step(&mem), Step::Executed);
        assert_eq!(cpus[1].step(&mem), Step::Executed);
        // CPU 0 takes it where it holds no more.
        assert_eq!(cpus[0].step(&mem), Step::Executed);
        cpus[0].io_hold = 0;
        assert_eq!(cpus[0].step(&mem), Step::IoInterruption(0x00E));
    }

    #[test]
    fn only_the_cpu_connected_to_the_channels_starts_io_and_takes_it() {
        let (mut cpus, mem) = two_cpus(
            &[0x9C, 0x00, 0x00, 0x0E], //                  SIO   X'00E'
            &[
                0x9C, 0x00, 0x00, 0x0E, //                 SIO   X'00E'  cc 3
                0x18, 0x11, //                             LR    1,1
                0xB2, 0x12, 0x03, 0x00, //                 STAP  X'300'
            ],
        );
        assert_eq!(cpus[0].channel_set(), Some(0));
        assert_eq!(cpus[1].channel_set(), Some(1));
        // CPU 1's channel set has no channels: not operational.
        assert_eq!(executed(&mut cpus[1], &mem), 3);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        // The ending of the program is directed to CPU 0 alone (p. 4-38).
        enable(&mut cpus[0]);
        enable(&mut cpus[1]);
        executed(&mut cpus[1], &mem);
        assert_eq!(cpus[0].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        // STORE CPU ADDRESS, at CPU 1's real X'300': absolute X'4300'.
        executed(&mut cpus[1], &mem);
        assert_eq!(mem.read_u16(PREFIX_1 + 0x300).unwrap(), 1);
    }

    #[test]
    fn a_cpu_without_channels_is_not_held_back_by_their_events() {
        // CPU 1 has no channels: no I/O interruption can come to it, so no
        // I/O event bounds its runs of instructions (the summary it never
        // makes said "due at once", and every instruction went alone).
        let (mut cpus, mem) = two_cpus(&[], &[0x18, 0x11]);
        enable(&mut cpus[1]);
        assert!(cpus[1].io_condition().is_none());
        assert_eq!(cpus[1].io_summary_next(), u64::MAX);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
    }

    /// [`two_cpus`] with a second loopback device at X'00E' in channel set
    /// 1, which reads 40 bytes, and a channel program for it at X'808' (a
    /// read of 40 bytes to X'3100'): channel 0 of set 0 and channel 0 of
    /// set 1 are different channels (D55). The CSW tells which device ended.
    fn a_device_in_each_set(code0: &[u8], code1: &[u8]) -> (Vec<Cpu>, MainStorage) {
        let (cpus, mem) = two_cpus(code0, code1);
        mem.write(0x808, &[0x02, 0x00, 0x31, 0x00, 0x00, 0x00, 0x00, 0x28])
            .unwrap();
        cpus[1].io.attach_in(
            1,
            0x00E,
            ChannelType::ByteMultiplexer,
            Box::new(Loopback::new(40)),
        );
        (cpus, mem)
    }

    /// The CSW of the device in set 0 (80 bytes from the CCW at X'800'),
    /// and of the one in set 1 (40 bytes from the CCW at X'808').
    const CSW_SET_0: u64 = 0x0000_0808_0C00_0000;
    const CSW_SET_1: u64 = 0x0000_0810_0C00_0000;

    #[test]
    fn each_cpu_starts_io_and_takes_interruptions_in_its_own_channel_set() {
        let sio_lr = [0x9C, 0x00, 0x00, 0x0E, 0x18, 0x11]; // SIO X'00E'; LR 1,1
        let (mut cpus, mem) = a_device_in_each_set(&sio_lr, &sio_lr);
        // CPU 1's CAW designates the program for the device of its set.
        mem.write(PREFIX_1 + 72, &0x0000_0808u32.to_be_bytes())
            .unwrap();
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        enable(&mut cpus[0]);
        enable(&mut cpus[1]);
        // Nothing is pending in set 0: CPU 0 starts its own device.
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(PREFIX_1 + 64).unwrap(), CSW_SET_1);
        assert_eq!(cpus[0].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), CSW_SET_0);
        // Neither takes the other's: CPU 1 goes on with its instruction.
        cpus[1].psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x11, 0x04]);
        enable(&mut cpus[1]);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
    }

    #[test]
    fn a_channel_set_moves_with_its_devices() {
        // CPU 1 stopped: CPU 0 disconnects set 1 from it and connects it,
        // which disconnects set 0 from CPU 0 (p. 10-5); then CPU 0's SIO
        // and the interruption are of the device in set 1.
        let (mut cpus, mem) = a_device_in_each_set(
            &[
                0xB2, 0x01, 0x00, 0x01, //                 DISCS X'001'  cc 0
                0xB2, 0x00, 0x00, 0x01, //                 CONCS X'001'  cc 0
                0x9C, 0x00, 0x00, 0x0E, //                 SIO   X'00E'  cc 0
            ],
            &[],
        );
        mem.write(72, &0x0000_0808u32.to_be_bytes()).unwrap();
        cpus[1].reset(Reset::Cpu);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].io.connected(1), None);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].channel_set(), Some(1));
        assert_eq!(cpus[0].io.connected(0), None);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        enable(&mut cpus[0]);
        assert_eq!(cpus[0].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), CSW_SET_1);
    }

    #[test]
    fn a_channel_set_moves_to_another_cpu_only_from_a_stopped_one() {
        let (mut cpus, mem) = two_cpus(
            &[0x9D, 0x00, 0x00, 0x0E], //                  TIO   X'00E'
            &[
                0xB2, 0x00, 0x00, 0x00, //                 CONCS X'000'  cc 1
                0xB2, 0x01, 0x00, 0x00, //                 DISCS X'000'  cc 1
                0xB2, 0x01, 0x00, 0x00, //                 DISCS X'000'  cc 0
                0xB2, 0x00, 0x00, 0x00, //                 CONCS X'000'  cc 0
                0x9C, 0x00, 0x00, 0x0E, //                 SIO   X'00E'  cc 0
            ],
        );
        // CONNECT CHANNEL SET disconnects CPU 1's own set at once, whether
        // or not it can connect the one addressed (p. 10-5).
        assert_eq!(executed(&mut cpus[1], &mem), 1);
        assert_eq!(cpus[1].channel_set(), None);
        assert_eq!(cpus[0].io.connected(1), None);
        // CPU 0 is operating: its set stays (p. 10-6).
        assert_eq!(executed(&mut cpus[1], &mem), 1);
        assert_eq!(cpus[0].channel_set(), Some(0));
        // Stopped, it gives it up.
        cpus[0].reset(Reset::Cpu);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[0].channel_set(), None);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].channel_set(), Some(0));
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        // The ending comes to CPU 1, in its prefix area; CPU 0, started
        // again, has no channels.
        enable(&mut cpus[1]);
        assert_eq!(cpus[1].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(PREFIX_1 + 64).unwrap(), 0x0000_0808_0C00_0000);
        cpus[0].start();
        assert_eq!(executed(&mut cpus[0], &mem), 3);
    }

    #[test]
    fn a_program_reset_resets_the_channels_of_its_cpu_only() {
        let (mut cpus, mem) = two_cpus(
            &[
                0x9C, 0x00, 0x00, 0x0E, //                 SIO   X'00E'
                0xAE, 0x23, 0x00, 0x08, //                 SIGP  2,3,X'08'
            ],
            &[0xAE, 0x23, 0x00, 0x08], //                  SIGP  2,3,X'08'
        );
        cpus[1].gpr[3] = 1;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        // CPU 1 resets itself: the channels of CPU 0 go on (p. 4-43).
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        enable(&mut cpus[0]);
        assert!(cpus[0].io_condition().is_some());
        cpus[0].psw.system_mask = 0;
        // CPU 0 resets itself: its channels are reset.
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        enable(&mut cpus[0]);
        assert!(cpus[0].io_condition().is_none());
    }

    #[test]
    fn a_system_reset_connects_each_set_to_its_home_cpu() {
        let (mut cpus, mem) = two_cpus(&[], &[0xB2, 0x00, 0x00, 0x02]); // CONCS X'002'
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].channel_set(), Some(2));
        cpus[0].io.reset();
        let io = &cpus[0].io;
        let sets: Vec<Option<u16>> = (0..4).map(|s| io.connected(s)).collect();
        assert_eq!(sets, [Some(0), Some(1), None, None]);
        // A uniprocessor: set 0 to CPU 0, the others without a home CPU.
        let one = Cpu::new();
        let sets: Vec<Option<u16>> = (0..4).map(|s| one.io.connected(s)).collect();
        assert_eq!(sets, [Some(0), None, None, None]);
    }
    /// SIGNAL PROCESSOR 2,3,order: the CPU address in R3, status into R2.
    fn sigp(order: u8) -> [u8; 4] {
        [0xAE, 0x23, 0x00, order]
    }

    /// Enabled for the external interruptions of SIGP, with the external
    /// new PSW (EC mode, disabled, X'2000') in the CPU's prefix area.
    fn enable_external(cpu: &mut Cpu, mem: &MainStorage) {
        let prefix = u64::from(cpu.prefix);
        mem.write(prefix + 88, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        cpu.psw.system_mask = 0x01;
        cpu.cr[0] |= 0x6000;
    }

    #[test]
    fn external_calls_and_emergency_signals_between_cpus() {
        let code0: Vec<u8> = [
            sigp(0x01),               // sense CPU 1: cc 0
            sigp(0x02),               // external call: cc 0
            sigp(0x02),               // another: cc 1, external call pending
            sigp(0x01),               // sense: cc 1, external call pending
            sigp(0x03),               // emergency signal to CPU 1
            sigp(0x0D),               // unassigned: cc 1, invalid order
            [0xAE, 0x24, 0x00, 0x01], // sense CPU 2 (R4): not operational
        ]
        .concat();
        let (mut cpus, mem) = two_cpus(&code0, &[0x18, 0x11, 0x18, 0x11]);
        cpus[0].gpr[3] = 1;
        cpus[0].gpr[4] = 2;
        let mut status = vec![];
        for _ in 0..7 {
            let cc = executed(&mut cpus[0], &mem);
            status.push((cc, cpus[0].gpr[2]));
            cpus[0].gpr[2] = 0;
        }
        assert_eq!(
            status,
            [
                (0, 0),
                (0, 0),
                (1, 0x80),
                (1, 0x80),
                (0, 0),
                (1, 0x02),
                (3, 0)
            ]
        );
        // CPU 1 takes the emergency signal first, then the external call,
        // each with CPU 0's address at its real 132-133 (pp. 6-10, 6-11).
        enable_external(&mut cpus[1], &mem);
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1201));
        mem.write(PREFIX_1 + 132, &[0xFF, 0xFF]).unwrap();
        cpus[1].psw.system_mask = 0x01;
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1202));
        assert_eq!(mem.read_u16(PREFIX_1 + 132).unwrap(), 0);
        assert_eq!(cpus[1].external_call(), None);
    }

    #[test]
    fn emergency_signals_are_taken_by_the_smallest_cpu_address() {
        let (mut cpus, mem) = two_cpus(&sigp(0x03), &sigp(0x03));
        cpus[0].gpr[3] = 0;
        cpus[1].gpr[3] = 0;
        // CPU 1 signals CPU 0 first, then CPU 0 signals itself.
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].emergency_signals(), 0b11);
        enable_external(&mut cpus[0], &mem);
        assert_eq!(cpus[0].step(&mem), Step::ExternalInterruption(0x1201));
        assert_eq!(mem.read_u16(132).unwrap(), 0);
        cpus[0].psw.system_mask = 0x01;
        assert_eq!(cpus[0].step(&mem), Step::ExternalInterruption(0x1201));
        assert_eq!(mem.read_u16(132).unwrap(), 1);
        assert_eq!(cpus[0].emergency_signals(), 0);
    }

    #[test]
    fn stop_restart_start_and_reset_of_another_cpu() {
        let code0: Vec<u8> = [
            sigp(0x05), // stop CPU 1: cc 0
            sigp(0x01), // sense before CPU 1 stopped: busy, cc 2
            sigp(0x01), // sense: cc 1, stopped
            sigp(0x06), // restart: cc 0
            sigp(0x05), // stop
            sigp(0x04), // start
            sigp(0x02), // external call
            sigp(0x0C), // CPU reset
            sigp(0x01), // sense: cc 1, stopped, no external call
        ]
        .concat();
        let (mut cpus, mem) = two_cpus(&code0, &[0x18, 0x11].repeat(8));
        cpus[0].gpr[3] = 1;
        // CPU 1's restart new PSW: EC mode, disabled, at its code.
        mem.write(PREFIX_1, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00])
            .unwrap();
        let sigp = |cpus: &mut Vec<Cpu>| {
            let cc = executed(&mut cpus[0], &mem);
            (cc, std::mem::take(&mut cpus[0].gpr[2]))
        };
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(sigp(&mut cpus), (2, 0));
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(sigp(&mut cpus), (1, 0x40));
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(cpus[1].step(&mem), Step::RestartInterruption);
        assert_eq!(cpus[1].psw.address, 0x1100);
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(sigp(&mut cpus), (1, 0x40));
        assert_eq!(cpus[1].external_call(), None);
    }

    /// Two CPUs as [`two_cpus`], CPU 0 running `code0` with CPU 1's
    /// address in R3; CPU 1 enabled for SIGP's external interruptions,
    /// its external new PSW at X'2000', where it finds instructions.
    fn signalling_cpu_1(code0: &[u8]) -> (Vec<Cpu>, MainStorage) {
        let (mut cpus, mem) = two_cpus(code0, &[0x18, 0x11].repeat(4));
        cpus[0].gpr[3] = 1;
        enable_external(&mut cpus[1], &mem);
        mem.write(0x2000, &[0x18, 0x11].repeat(4)).unwrap();
        (cpus, mem)
    }

    #[test]
    fn a_cpu_is_busy_until_it_has_stopped() {
        // CPU 1 takes the stop order with an emergency signal pending,
        // takes that interruption first and stops after it (p. 4-43,
        // programming note 1). Until it has stopped, it has not performed
        // the order, and a start gives cc 2 (p. 4-40); after it, the
        // start lets it run.
        let code0: Vec<u8> = [sigp(0x03), sigp(0x05), sigp(0x04), sigp(0x04)].concat();
        let (mut cpus, mem) = signalling_cpu_1(&code0);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1201));
        assert_eq!(executed(&mut cpus[0], &mem), 2);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].psw.address, 0x2002);
    }

    #[test]
    fn a_cpu_is_busy_until_it_has_taken_the_restart_interruption() {
        // The restart waits behind the emergency signal (p. 6-36): a stop
        // sent meanwhile gives cc 2, and does not stop the CPU after its
        // restart.
        let code0: Vec<u8> = [sigp(0x03), sigp(0x06), sigp(0x05), sigp(0x05)].concat();
        let (mut cpus, mem) = signalling_cpu_1(&code0);
        // CPU 1's restart new PSW: EC mode, disabled, at its code.
        mem.write(PREFIX_1, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00])
            .unwrap();
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1201));
        assert_eq!(executed(&mut cpus[0], &mem), 2);
        assert_eq!(cpus[1].step(&mem), Step::RestartInterruption);
        assert_eq!(cpus[1].psw.address, 0x1100);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
    }

    #[test]
    fn a_stop_to_a_stopped_cpu_is_performed_at_once() {
        // Stopped already, CPU 1 performs the stop at its next
        // interruption point: it is not busy after it, and a start then
        // lets it run (the stop does not wait for it in the operating
        // state).
        let code0: Vec<u8> = [sigp(0x05), sigp(0x01), sigp(0x04)].concat();
        let (mut cpus, mem) = signalling_cpu_1(&code0);
        cpus[1].state = RunState::Stopped;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(executed(&mut cpus[0], &mem), 1);
        assert_eq!(cpus[0].gpr[2], 0x40);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].psw.address, 0x1102);
    }

    #[test]
    fn a_restart_after_an_initial_program_reset() {
        // How MVS starts a CPU: initial program reset, sense until it is
        // stopped (busy while the reset is not yet performed), restart.
        let code0: Vec<u8> = [sigp(0x07), sigp(0x01), sigp(0x01), sigp(0x06)].concat();
        let (mut cpus, mem) = signalling_cpu_1(&code0);
        // The restart new PSW at absolute 0: the reset sets CPU 1's prefix
        // to zero.
        mem.write(0, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00]).unwrap();
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 2);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(cpus[1].prefix, 0);
        assert_eq!(executed(&mut cpus[0], &mem), 1);
        assert_eq!(cpus[0].gpr[2], 0x40);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[1].step(&mem), Step::RestartInterruption);
        assert_eq!(cpus[1].psw.address, 0x1100);
        assert_eq!(cpus[1].config.orders(1), 0);
    }

    /// Enabled for the malfunction alert and the emergency signal (CR0
    /// bits 16 and 17), with the external new PSW as [`enable_external`].
    fn enable_alerts(cpu: &mut Cpu, mem: &MainStorage) {
        enable_external(cpu, mem);
        cpu.cr[0] |= 0xC000;
    }

    #[test]
    fn a_check_stopped_cpu_executes_nothing_and_takes_nothing() {
        // In the check-stop state (D118 Q1; p. 11-11) the CPU executes no
        // instruction and takes no interruption: the interrupt key's and a
        // restart stay pending. A CPU reset leaves it for the stopped
        // state and clears them; a start then lets the CPU run.
        let (mut cpus, mem) = two_cpus(&[], &[0x18, 0x11].repeat(4));
        enable_external(&mut cpus[1], &mem);
        mem.write(PREFIX_1, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00])
            .unwrap();
        cpus[1].cr[0] |= 0x40;
        cpus[1].check_stop(&mem);
        assert_eq!(cpus[1].state, RunState::CheckStop);
        assert_eq!(cpus[0].config.state(1), Some(RunState::CheckStop));
        cpus[1].press_interrupt_key();
        cpus[1].restart();
        cpus[1].start();
        for _ in 0..3 {
            assert_eq!(cpus[1].step(&mem), Step::Stopped);
        }
        assert_eq!(cpus[1].psw.address, 0x1100);
        assert_eq!(cpus[1].state, RunState::CheckStop);
        assert!(cpus[1].external_condition().is_some());
        cpus[1].reset(Reset::Cpu);
        assert_eq!(cpus[1].state, RunState::Stopped);
        assert_eq!(cpus[0].config.state(1), Some(RunState::Stopped));
        enable_external(&mut cpus[1], &mem);
        assert!(cpus[1].external_condition().is_none());
        cpus[1].start();
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].psw.address, 0x1102);
    }

    #[test]
    fn signal_processor_to_a_check_stopped_cpu() {
        // The chart of p. 4-42 (D118 Q2): sense, external call, emergency
        // signal, start, stop, restart and stop and store status are
        // rejected with the check stop (sense with the external call
        // pending as well), an unassigned order with invalid order alone;
        // the CPU reset is accepted and leaves the state.
        let code0: Vec<u8> = [
            sigp(0x02), // external call: cc 0, before the check stop
            sigp(0x01), // sense: check stop, external call pending
            sigp(0x02), // external call: check stop
            sigp(0x03), // emergency signal: check stop
            sigp(0x04), // start
            sigp(0x05), // stop
            sigp(0x06), // restart
            sigp(0x09), // stop and store status
            sigp(0x0D), // unassigned: invalid order
            sigp(0x0C), // CPU reset: cc 0
            sigp(0x01), // sense: stopped, the external call cleared
        ]
        .concat();
        let (mut cpus, mem) = two_cpus(&code0, &[0x18, 0x11]);
        cpus[0].gpr[3] = 1;
        let sigp = |cpus: &mut Vec<Cpu>| {
            let cc = executed(&mut cpus[0], &mem);
            (cc, std::mem::take(&mut cpus[0].gpr[2]))
        };
        assert_eq!(sigp(&mut cpus), (0, 0));
        cpus[1].check_stop(&mem);
        let mut answers = vec![];
        for _ in 0..9 {
            answers.push(sigp(&mut cpus));
        }
        assert_eq!(
            answers,
            [
                (1, 0x90),
                (1, 0x10),
                (1, 0x10),
                (1, 0x10),
                (1, 0x10),
                (1, 0x10),
                (1, 0x10),
                (1, 0x02),
                (0, 0)
            ]
        );
        assert_eq!(cpus[1].emergency_signals(), 0);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(cpus[1].state, RunState::Stopped);
        assert_eq!(sigp(&mut cpus), (1, 0x40));
    }

    #[test]
    fn signal_processor_to_a_cpu_in_the_load_state() {
        // A failed load leaves the CPU in the load state (p. 4-36). Stop,
        // stop and store status, restart, start, external call and
        // emergency signal are not effective there (p. 4-39): accepted,
        // nothing pending, and the CPU not busy after them (a stop made
        // it busy to every order until a reset). A CPU reset ends the
        // state.
        let code0: Vec<u8> = [
            sigp(0x05), // stop
            sigp(0x01), // sense
            sigp(0x09), // stop and store status
            sigp(0x06), // restart
            sigp(0x04), // start
            sigp(0x02), // external call
            sigp(0x03), // emergency signal
            sigp(0x01), // sense
            sigp(0x0C), // CPU reset
            sigp(0x01), // sense: stopped
        ]
        .concat();
        let (mut cpus, mem) = two_cpus(&code0, &[0x18, 0x11]);
        cpus[0].gpr[3] = 1;
        cpus[1].state = RunState::Load;
        cpus[1].publish();
        let sigp = |cpus: &mut Vec<Cpu>| {
            let cc = executed(&mut cpus[0], &mem);
            (cc, std::mem::take(&mut cpus[0].gpr[2]))
        };
        let mut answers = vec![];
        for _ in 0..8 {
            answers.push(sigp(&mut cpus));
            // CPU 1 comes to its interruption point between the orders.
            assert_eq!(cpus[1].step(&mem), Step::Stopped);
        }
        assert_eq!(answers, [(0, 0); 8]);
        assert_eq!(cpus[1].state, RunState::Load);
        assert!(!cpus[1].stop_or_restart_pending());
        assert_eq!(cpus[1].external_call(), None);
        assert_eq!(cpus[1].emergency_signals(), 0);
        assert_eq!(sigp(&mut cpus), (0, 0));
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(cpus[1].state, RunState::Stopped);
        assert_eq!(sigp(&mut cpus), (1, 0x40));
    }

    #[test]
    fn a_stop_posted_to_a_cpu_in_the_load_state_is_performed_without_effect() {
        // An address compare's `stop all` posts the stop order to every
        // CPU (D218). A CPU in the load state performs it, and start,
        // restart and stop and store status, without effect at its
        // interruption point (p. 4-39): it is not busy then, and nothing
        // stops it when the state ends.
        let (mut cpus, mem) = two_cpus(&sigp(0x01), &[0x18, 0x11]);
        cpus[0].gpr[3] = 1;
        cpus[1].state = RunState::Load;
        cpus[1].publish();
        let all = order::START | order::STOP | order::RESTART | order::STORE_STATUS;
        cpus[1].config.post(1, all);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(cpus[1].config.orders(1), 0);
        assert!(!cpus[1].stop_or_restart_pending());
        // Sense: not busy, neither stopped nor anything pending.
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        // The load state ends (as the load's own end would end it).
        cpus[1].state = RunState::Operating;
        assert_eq!(cpus[1].step(&mem), Step::Executed);
    }

    #[test]
    fn a_check_stop_drops_the_orders_but_a_reset() {
        // Orders accepted and not yet performed are dropped on entry, so
        // the CPU is not busy (p. 4-40: never busy in the check-stop
        // state); a reset order stays and is performed (N29).
        let code0: Vec<u8> = [sigp(0x05), sigp(0x01), sigp(0x0B)].concat();
        let (mut cpus, mem) = two_cpus(&code0, &[0x18, 0x11]);
        cpus[0].gpr[3] = 1;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_ne!(cpus[0].config.orders(1), 0);
        cpus[1].check_stop(&mem);
        assert_eq!(cpus[0].config.orders(1), 0);
        assert_eq!(executed(&mut cpus[0], &mem), 1);
        assert_eq!(cpus[0].gpr[2], 0x10);
        // An initial CPU reset accepted, then a check stop before the CPU
        // came to an interruption point: the reset is performed.
        cpus[1].reset(Reset::Cpu);
        cpus[1].start();
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        cpus[1].check_stop(&mem);
        assert_ne!(cpus[0].config.orders(1), 0);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        assert_eq!(cpus[1].state, RunState::Stopped);
        assert_eq!(cpus[0].config.orders(1), 0);
    }

    #[test]
    fn the_malfunction_alert() {
        // When a CPU enters the check-stop state, each other CPU gets a
        // malfunction alert from it: external interruption X'1200' under
        // CR0 bit 16, the sender's address at real 132-133, after the
        // interrupt key and before the emergency signal, the smallest CPU
        // address first; cleared by the interruption and by CPU reset; sent
        // again when the CPU enters the state again, not while it stays in
        // it (pp. 6-10 to 6-13; D118 Q3).
        let mut cpus = configuration(3);
        let mem = MainStorage::new(64 * 1024);
        cpus[2].check_stop(&mem);
        cpus[1].check_stop(&mem);
        cpus[1].check_stop(&mem);
        assert_eq!(cpus[0].config.malfunction_alerts(0), 0b110);
        assert_eq!(cpus[0].config.malfunction_alerts(1), 0b100);
        assert_eq!(cpus[0].config.malfunction_alerts(2), 0b010);
        cpus[0].config.signal_emergency(0, 2);
        enable_alerts(&mut cpus[0], &mem);
        // CR0 bit 16 off: the emergency signal comes first.
        cpus[0].cr[0] &= !0x8000;
        assert_eq!(cpus[0].external_condition().map(|e| e.code), Some(0x1201));
        cpus[0].cr[0] |= 0x8040;
        cpus[0].press_interrupt_key();
        let mut taken = vec![];
        for _ in 0..4 {
            cpus[0].psw.system_mask = 0x01;
            mem.write(132, &[0xFF, 0xFF]).unwrap();
            let step = cpus[0].step(&mem);
            let Step::ExternalInterruption(code) = step else {
                panic!("an external interruption, not {step:?}, after {taken:?}");
            };
            taken.push((code, mem.read_u16(132).unwrap()));
        }
        // The interrupt key's in the BC mode stores no CPU address.
        assert_eq!(
            taken,
            [(0x0040, 0xFFFF), (0x1200, 1), (0x1200, 2), (0x1201, 2)]
        );
        // A CPU reset clears the alerts pending in the CPU; CPU 1 leaves
        // the state and enters it again: a new alert.
        cpus[2].reset(Reset::Cpu);
        assert_eq!(cpus[0].config.malfunction_alerts(2), 0);
        cpus[1].reset(Reset::Cpu);
        cpus[1].check_stop(&mem);
        assert_eq!(cpus[0].config.malfunction_alerts(0), 0b010);
        assert_eq!(cpus[0].config.malfunction_alerts(2), 0b010);
    }

    #[test]
    fn a_channel_set_moves_from_a_check_stopped_cpu() {
        // D118's case with two CPUs (p. 10-5): CPU 1 is check-stopped with
        // an I/O interruption pending in its set; CPU 0 takes the
        // malfunction alert with CPU 1's address, disconnects set 1 from
        // it and connects it, and takes the interruption.
        let (mut cpus, mem) = a_device_in_each_set(
            &[
                0xB2, 0x01, 0x00, 0x01, //                 DISCS X'001'  cc 0
                0xB2, 0x00, 0x00, 0x01, //                 CONCS X'001'  cc 0
            ],
            &[0x9C, 0x00, 0x00, 0x0E], //                  SIO   X'00E'
        );
        mem.write(PREFIX_1 + 72, &0x0000_0808u32.to_be_bytes())
            .unwrap();
        cpus[1].io.untimed();
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        cpus[1].check_stop(&mem);
        // It takes nothing.
        enable(&mut cpus[1]);
        assert_eq!(cpus[1].step(&mem), Step::Stopped);
        enable_alerts(&mut cpus[0], &mem);
        assert_eq!(cpus[0].step(&mem), Step::ExternalInterruption(0x1200));
        assert_eq!(mem.read_u16(132).unwrap(), 1);
        cpus[0].psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].io.connected(1), None);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].channel_set(), Some(1));
        enable(&mut cpus[0]);
        assert_eq!(cpus[0].step(&mem), Step::IoInterruption(0x00E));
        assert_eq!(mem.read_u64(64).unwrap(), CSW_SET_1);
    }

    #[test]
    fn the_signaling_facility_in_use_by_another_cpu_gives_busy() {
        let (mut cpus, mem) = two_cpus(&sigp(0x01), &[]);
        cpus[0].gpr[3] = 1;
        let config = cpus[1].config.clone();
        let facility = config.signaling().unwrap();
        assert_eq!(executed(&mut cpus[0], &mem), 2);
        drop(facility);
    }
    const SCK: [u8; 4] = [0xB2, 0x04, 0x02, 0x00]; //  SCK   X'200'
    const STCK: [u8; 4] = [0xB2, 0x05, 0x03, 0x00]; // STCK  X'300'
    /// CR0 bit 2, the TOD-clock sync control.
    const SYNC_CONTROL: u32 = 0x2000_0000;
    /// The time base of the clocks in the tests below: CPU 1's clock
    /// carries into zeros in bits 32-63 at time base `CARRY`, 64 steps on.
    const START: u64 = 0x0000_0005_FFFF_0000;
    const CARRY: u64 = 0x0000_0006_0000_0000;

    /// Two CPUs whose clocks are in step at [`START`], each with its code.
    fn clocked(code0: &[u8], code1: &[u8]) -> (Vec<Cpu>, MainStorage) {
        let (mut cpus, mem) = two_cpus(code0, code1);
        for cpu in &mut cpus {
            cpu.tod.power_on(START);
        }
        (cpus, mem)
    }

    #[test]
    fn set_clock_sets_the_clock_of_its_cpu_alone() {
        // CPU 0 sets its clock to V; CPU 1's clock runs on as it was (a
        // clock per CPU, D124; p. 10-39).
        const V: u64 = 0x0123_4567_89AB_C000;
        let (mut cpus, mem) = clocked(&SCK, &STCK);
        mem.write_u64(0x200, V).unwrap();
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(mem.read_u64(PREFIX_1 + 0x300).unwrap(), START);
        assert_eq!(cpus[0].tod.value, V + cpus[0].instruction_time());
        assert_eq!(cpus[0].tod.state, crate::TodState::Set);
    }

    #[test]
    fn a_clock_stopped_with_the_sync_control_starts_at_another_clocks_carry() {
        // CPU 0 sets its clock with the sync control on to the value CPU
        // 1's clock has at its next carry into zeros in bits 32-63: it
        // stays stopped (STCK cc 3, the value set) until that carry, and
        // runs from there in step with CPU 1's (pp. 4-24, 10-39).
        let code0 = [&SCK[..], &STCK.repeat(80)].concat();
        let (mut cpus, mem) = clocked(&code0, &[]);
        mem.write_u64(0x200, CARRY).unwrap();
        cpus[0].cr[0] |= SYNC_CONTROL;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(cpus[0].tod.state, crate::TodState::Stopped);
        let units = cpus[0].instruction_time();
        let mut base = START + units;
        while base < CARRY {
            assert_eq!(executed(&mut cpus[0], &mem), 3, "at {base:X}");
            assert_eq!(mem.read_u64(0x300).unwrap(), CARRY);
            assert!(!cpus[0].config.sync_check());
            base += units;
        }
        // The STCK at the carry's time base and after it: the clock runs,
        // in step with CPU 1's, which reads its time base.
        for _ in 0..4 {
            assert_eq!(cpus[0].tod.base, base);
            assert_eq!(executed(&mut cpus[0], &mem), 0);
            assert_eq!(mem.read_u64(0x300).unwrap(), base);
            base += units;
        }
        assert!(!cpus[0].config.sync_check());
    }

    #[test]
    fn a_stopped_clock_that_is_looked_at_late_starts_at_the_carry() {
        // The carry's time comes from the other clock's offset, not from
        // when the stopped CPU looks: held up past the carry, CPU 0's
        // first STORE CLOCK stores the value its clock has had from the
        // carry on, the other clock's less the difference set (D124 Q2).
        const V: u64 = 0x0123_4567_0000_0000;
        let (mut cpus, mem) = clocked(&[SCK, STCK].concat(), &STCK);
        mem.write_u64(0x200, V).unwrap();
        cpus[0].cr[0] |= SYNC_CONTROL;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        // Held up, its thread not run, for three carries' time: then the
        // time passes for it at once, as a host clock's does.
        let late = CARRY + 3 * (1 << 32) + 0x1234;
        cpus[1].tod.power_on(late);
        let held = late - cpus[0].tod.base;
        cpus[0].elapse(&mem, held);
        assert_eq!(cpus[0].tod.state, crate::TodState::Set);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(mem.read_u64(0x300).unwrap(), V + (late - CARRY));
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        let other = mem.read_u64(PREFIX_1 + 0x300).unwrap();
        assert_eq!(other, late);
        assert_eq!(
            mem.read_u64(0x300).unwrap() as u32,
            other as u32,
            "bits 32-63 in synchronism"
        );
    }

    #[test]
    fn of_several_running_clocks_the_first_carry_starts_a_stopped_one() {
        // Three CPUs: CPU 2's clock runs 0x8000 units ahead of CPU 1's and
        // carries first. CPU 0's clock, stopped by SET CLOCK with the
        // sync control on, starts at that carry, in step with CPU 2's in
        // bits 32-63 (p. 4-24: any other clock in the configuration).
        const V: u64 = 0x0123_4567_0000_0000;
        const AHEAD: u64 = 0x8000;
        let mem = MainStorage::new(64 * 1024);
        mem.write_u64(0x200, V).unwrap();
        let mut cpus = configuration(3);
        for cpu in &mut cpus {
            cpu.tod.power_on(START);
        }
        cpus[2].tod.value += AHEAD;
        cpus[2].config.publish_clock(2, AHEAD, true, START, false);
        assert!(cpus[0].config.sync_check());
        cpus[0].cr[0] |= SYNC_CONTROL;
        assert!(cpus[0].clock_instruction(&mem, 0xB204, 0x200).is_ok());
        assert_eq!(cpus[0].tod.state, crate::TodState::Stopped);
        assert_eq!(
            cpus[0].config.first_carry(0, START),
            Some((CARRY - AHEAD, 2))
        );
        // CPU 1's and CPU 2's clocks differ: the sync check is theirs,
        // not that of CPU 0, whose clock does not run (p. 6-12).
        for cpu in &mut cpus {
            cpu.psw.system_mask = 0x01;
            cpu.cr[0] |= 0x0000_1000;
        }
        assert_eq!(cpus[0].external_condition(), None);
        assert_eq!(cpus[1].external_condition().map(|e| e.code), Some(0x1003));
        cpus[0].elapse(&mem, CARRY - AHEAD - START - 1);
        assert_eq!(cpus[0].tod.state, crate::TodState::Stopped);
        cpus[0].elapse(&mem, 0x101);
        assert_eq!(cpus[0].tod.state, crate::TodState::Set);
        assert_eq!(cpus[0].tod.value, V + 0x100);
        let other = cpus[2].tod.value + (cpus[0].tod.base - cpus[2].tod.base);
        assert_eq!(cpus[0].tod.value as u32, other as u32);
    }

    #[test]
    fn a_wait_with_a_stopped_clock_lasts_to_the_carry() {
        // CPU 0 waits, enabled for its clock comparator, with its clock
        // stopped by SET CLOCK and the sync control on: the next event
        // is CPU 1's carry, which starts the clock (D124), and the wait
        // in virtual time goes there.
        const V: u64 = 0x0123_4567_0000_0000;
        let (mut cpus, mem) = clocked(&SCK, &[]);
        mem.write_u64(0x200, V).unwrap();
        cpus[0].cr[0] |= SYNC_CONTROL;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        enable_external(&mut cpus[0], &mem);
        cpus[0].cr[0] |= 0x0800;
        cpus[0].clock_comparator = V + (1 << 20);
        let to_carry = CARRY - cpus[0].tod.base;
        assert_eq!(cpus[0].next_event(&mem), Some(to_carry));
        cpus[0].psw.wait = true;
        assert_eq!(cpus[0].step(&mem), Step::Wait);
        assert_eq!(cpus[0].tod.state, crate::TodState::Set);
        assert_eq!(cpus[0].tod.base, CARRY);
        assert_eq!(cpus[0].tod.value, V);
        // Without the comparator's mask nothing is to come.
        cpus[0].cr[0] &= !0x0800;
        cpus[0].tod.state = crate::TodState::Stopped;
        assert_eq!(cpus[0].next_event(&mem), None);
    }

    #[test]
    fn a_clock_stopped_with_the_sync_control_starts_when_it_is_off() {
        // Without another clock's carry the clock stays stopped until the
        // sync control is off on its CPU; it then runs from the value set.
        const V: u64 = 0x0123_4567_89AB_C000;
        const LCTL: [u8; 4] = [0xB7, 0x00, 0x02, 0x08]; // LCTL 0,0,X'208'
        let (mut cpus, mem) = clocked(&[SCK, STCK, LCTL, STCK].concat(), &[]);
        mem.write_u64(0x200, V).unwrap();
        mem.write_u32(0x208, cpus[0].cr[0]).unwrap();
        cpus[0].cr[0] |= SYNC_CONTROL;
        // CPU 1's clock is stopped too: no carry comes.
        cpus[1].tod.state = crate::TodState::Stopped;
        cpus[1].config.publish_clock(1, 0, false, START, false);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        cpus[0].tod.base = CARRY + (1 << 32);
        assert_eq!(executed(&mut cpus[0], &mem), 3);
        assert_eq!(mem.read_u64(0x300).unwrap(), V);
        // LCTL turns the control off: the clock starts with it.
        executed(&mut cpus[0], &mem);
        assert_eq!(cpus[0].tod.state, crate::TodState::Set);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(mem.read_u64(0x300).unwrap(), V + cpus[0].instruction_time());
    }

    #[test]
    fn running_clocks_that_differ_in_bits_32_to_63_are_the_sync_check() {
        // CPU 0 sets its clock a microsecond on, sync control off: both
        // clocks run and differ in bits 32-63, X'1003' for each CPU that
        // is enabled for it (CR0 bit 19; pp. 6-11, 6-12), after an
        // external call and before the clock comparator.
        const SYNC_CHECK: u32 = 0x0000_1000;
        let (mut cpus, mem) = clocked(&SCK, &[0x18, 0x11].repeat(4));
        mem.write_u64(0x200, START + (1 << 12)).unwrap();
        assert!(!cpus[0].config.sync_check());
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert!(cpus[0].config.sync_check());
        enable_external(&mut cpus[1], &mem);
        // Masked: nothing.
        assert_eq!(cpus[1].step(&mem), Step::Executed);
        cpus[1].cr[0] |= SYNC_CHECK | 0x0800;
        cpus[1].clock_comparator = 0;
        assert!(cpus[1].config.call(1, 0));
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1202));
        cpus[1].psw.system_mask = 0x01;
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1003));
        // Directly requested: it comes again while the clocks differ.
        cpus[1].psw.system_mask = 0x01;
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1003));
        // A clock that is stopped takes no part.
        cpus[0].tod.state = crate::TodState::Stopped;
        cpus[0].config.publish_clock(0, 0, false, START, false);
        cpus[1].psw.system_mask = 0x01;
        assert_eq!(cpus[1].step(&mem), Step::ExternalInterruption(0x1004));
        // Clocks that differ in bits 0-31 alone agree.
        cpus[0].config.publish_clock(0, 1 << 32, true, START, false);
        assert!(!cpus[0].config.sync_check());
    }

    #[test]
    fn store_clock_values_are_unique_across_cpus_only_while_the_clocks_are_in_step() {
        // CPU 1 stores its clock; CPU 0, its clock set back, stores its
        // own clock's value, not one more than CPU 1's (p. 4-25: unique
        // across CPUs while the clocks are synchronized; D124 Q4). Each
        // CPU's own values still increase.
        let (mut cpus, mem) = clocked(&[SCK, STCK, STCK].concat(), &STCK);
        mem.write_u64(0x200, 0x1000).unwrap();
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(mem.read_u64(PREFIX_1 + 0x300).unwrap(), START);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        let first = mem.read_u64(0x300).unwrap();
        assert_eq!(first, 0x1000 + cpus[0].instruction_time());
        let next = first + 4 * cpus[0].instruction_time();
        cpus[0].next_stck = next;
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(mem.read_u64(0x300).unwrap(), next);
    }

    #[test]
    fn two_cpus_never_store_the_same_clock_value() {
        let (mut cpus, mem) = two_cpus(
            &[0xB2, 0x05, 0x03, 0x00], //                  STCK  X'300'
            &[0xB2, 0x05, 0x03, 0x00], //                  STCK  X'300'
        );
        // Both clocks read the same (p. 4-25: the values differ).
        assert_eq!(cpus[0].tod.value, cpus[1].tod.value);
        executed(&mut cpus[0], &mem);
        executed(&mut cpus[1], &mem);
        let first = mem.read_u64(0x300).unwrap();
        let second = mem.read_u64(PREFIX_1 + 0x300).unwrap();
        assert!(second > first, "{first:X} {second:X}");
    }

    /// IPTE on one CPU clears the page's entries from the TLBs of all
    /// (GA22-7000-10 p. 10-12): CPU 1 translates its page 5 (DAT on: 4K
    /// pages, 64K segments, the segment table at X'6000', the page table
    /// at X'7000', page 1 its code, page 5 in frame X'8000'), CPU 0
    /// invalidates the page's entry, and CPU 1's next access to the page
    /// has the page-translation exception, not its TLB's entry.
    #[test]
    fn ipte_clears_the_tlbs_of_the_other_cpus() {
        use crate::cpu::ProgramException;
        let (mut cpus, mem) = two_cpus(
            &[0xB2, 0x21, 0x00, 0x12], //                  IPTE  1,2
            &[0x58, 0x20, 0x30, 0x00, 0x58, 0x20, 0x30, 0x00], // L 2,0(3) twice
        );
        mem.write(0x6000, &0xF000_7000u32.to_be_bytes()).unwrap();
        // Pages 0 to 15: the invalid bit, but page 1 (frame X'1000') and
        // page 5 (frame X'8000').
        for page in 0..16u64 {
            let entry: u16 = match page {
                1 => 0x0010,
                5 => 0x0080,
                _ => 0x0008,
            };
            mem.write(0x7000 + 2 * page, &entry.to_be_bytes()).unwrap();
        }
        mem.write(0x8000, &0x1234_5678u32.to_be_bytes()).unwrap();
        for cpu in cpus.iter_mut() {
            cpu.cr[0] = 0x0080_0000;
        }
        cpus[1].cr[1] = 0x0000_6000;
        cpus[1].psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
        cpus[1].gpr[3] = 0x5000;
        cpus[0].gpr[1] = 0x7000;
        cpus[0].gpr[2] = 0x5000;
        assert_eq!(executed(&mut cpus[1], &mem), 0);
        assert_eq!(cpus[1].gpr[2], 0x1234_5678);
        assert_eq!(executed(&mut cpus[0], &mem), 0);
        assert_eq!(mem.read_u16(0x700A).unwrap(), 0x0088);
        assert_eq!(
            cpus[1].step(&mem),
            Step::ProgramInterruption(ProgramException::PageTranslation)
        );
    }
}
