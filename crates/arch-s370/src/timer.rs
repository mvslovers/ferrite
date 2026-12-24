//! Time-of-day clock, CPU timer, clock comparator and interval timer, and
//! the external interruptions (GA22-7000-10, "Timing", pp. 4-23 to 4-30;
//! "External Interruption", pp. 6-10 to 6-13).
//!
//! Time has one of two bases:
//!
//! - **Virtual** (the deterministic mode, the tests, the oracle): time
//!   advances by [`Cpu::time_per_instruction`] with each step, and jumps
//!   to the next deadline in an enabled wait.
//! - **The host clock** (the real-time mode, a [`HostClock`]): no time
//!   passes with an instruction. The CPU reads the host clock where the
//!   program can observe time (STORE CLOCK, SET CLOCK, SET and STORE CPU
//!   TIMER, store status) and before each run of instructions the machine
//!   gives it; the time that passed since it last read it passes then for
//!   the clock and the timers. So the clock advances at the rate of real
//!   time (p. 4-24) whatever the speed of the instructions.
//!
//! The TOD clock is incremented in bit 63, a resolution the architecture
//! permits (p. 4-24). Each CPU has a clock of its own (D124, amending
//! D51's one clock; p. 4-23 leaves it to the model): its value is the
//! CPU's time base plus an offset while it runs. In the real-time mode
//! the CPUs' time bases are the one host time, so clocks with the same
//! offset are in step exactly. SET CLOCK sets the executing CPU's clock
//! alone; with the TOD-clock sync control on, the clock stays stopped
//! until the control is off or another CPU's running clock carries into
//! zeros in bits 32-63 (p. 4-24). Two running clocks that differ in bits
//! 32-63 are the TOD-clock sync check (p. 6-12). STORE CLOCK stores
//! unique, increasing values across the configuration while the running
//! clocks are in step, and on each CPU always (p. 4-25,
//! `crate::mp::Configuration::unique_clock`).

use std::fmt;
use std::rc::Rc;

use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec, ProgramException as P, exc};

/// TOD-clock states (p. 4-24).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TodState {
    /// Running, set by the program or the operator.
    #[default]
    Set,
    /// Running, not set since power-on.
    NotSet,
    /// Stopped by SET CLOCK, waiting to be started.
    Stopped,
    /// Malfunction.
    Error,
    /// Power off or disabled.
    NotOperational,
}

/// The time-of-day clock (p. 4-23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TodClock {
    /// The clock value; bit 51 is one microsecond.
    pub value: u64,
    /// The clock state.
    pub state: TodState,
    /// The manual TOD-clock control is in the enable-set position, so
    /// that SET CLOCK can set the clock (p. 10-39).
    pub settable: bool,
    /// The CPU's time base (D124): the time that passed for the CPU, in
    /// TOD units, in every state of its clock. While the clock runs its
    /// value is the time base plus an offset that only SET CLOCK and a
    /// start change. Ferrite's own times (the devices', the hold of I/O
    /// interruptions) are on it, so that a clock that is set or stopped
    /// moves none of them.
    pub base: u64,
    /// The time base at the SET CLOCK that stopped the clock: a carry of
    /// another clock after it starts the clock (p. 4-24).
    stopped_at: u64,
}

impl Default for TodClock {
    /// A running clock at zero that may be set, at time base zero. The
    /// support element sets the clock at power-on reset.
    fn default() -> Self {
        Self {
            value: 0,
            state: TodState::Set,
            settable: true,
            base: 0,
            stopped_at: 0,
        }
    }
}

impl TodClock {
    /// Whether the clock is running (set or not-set state).
    pub fn running(&self) -> bool {
        matches!(self.state, TodState::Set | TodState::NotSet)
    }

    /// The clock's offset from the CPU's time base, which stays while the
    /// clock runs.
    pub(crate) fn offset(&self) -> u64 {
        self.value.wrapping_sub(self.base)
    }

    /// Sets the clock and its time base to `value`, running in the set
    /// state: the support element at power-on reset, the same for every
    /// CPU of the machine, so that their clocks are in step (offset zero,
    /// as the configuration has them at first).
    pub fn power_on(&mut self, value: u64) {
        self.value = value;
        self.base = value;
        self.state = TodState::Set;
    }
}

/// TOD units (bit 63) per microsecond.
pub const TOD_MICROSECOND: u64 = 1 << 12;

/// The time base of the real-time mode: the host's time, in TOD units,
/// from a source the machine gives. The source counts from the instant
/// the CPU's clock had the value it was given, so that the CPUs of a
/// configuration that share a source and that value keep their clocks in
/// step (D124).
#[derive(Clone)]
pub struct HostClock {
    now: Rc<dyn Fn() -> u64>,
    /// The source's time up to which the CPU's clock and timers have
    /// advanced.
    passed: u64,
}

impl HostClock {
    /// A host clock read from `now`, which gives the host's time in TOD
    /// units since the CPU's clock had its value.
    pub fn new(now: impl Fn() -> u64 + 'static) -> Self {
        Self {
            now: Rc::new(now),
            passed: 0,
        }
    }

    /// The time that passed since the clock was last read, in TOD units.
    fn take(&mut self) -> u64 {
        let now = (self.now)();
        let units = now.saturating_sub(self.passed);
        self.passed = self.passed.max(now);
        units
    }

    /// The time that has passed since the clock was last read, in TOD
    /// units, left to pass at the next read: the clock is read, not taken
    /// (the signal log's, [`crate::signal_log::timer`]).
    pub(crate) fn unread(&self) -> u64 {
        (self.now)().saturating_sub(self.passed)
    }
}

impl fmt::Debug for HostClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostClock")
            .field("passed", &self.passed)
            .finish_non_exhaustive()
    }
}

/// The source is not part of the CPU's state.
impl PartialEq for HostClock {
    fn eq(&self, other: &Self) -> bool {
        self.passed == other.passed
    }
}

impl Eq for HostClock {}

/// The clock comparator implements bits 0-55: SET CLOCK COMPARATOR ignores
/// the rightmost eight bits, which are not compared and are stored as zeros
/// (pp. 4-27, 10-39, 10-47; model choice, as on the oracle).
const COMPARATOR_SHIFT: u32 = 8;
const COMPARATOR_UNIMPLEMENTED: u64 = (1 << COMPARATOR_SHIFT) - 1;

/// The CPU timer shows bits 0-55: SET CPU TIMER ignores, and STORE CPU
/// TIMER stores zeros for, the rightmost eight bits (pp. 10-40, 10-49;
/// model choice, as on the oracle). The timer counts time in bit 63
/// internally, so that it goes negative exactly when its time has passed.
const CPU_TIMER_UNIMPLEMENTED: u64 = 0xFF;

/// CR0 external-interruption subclass masks (p. 4-10).
const CR0_SYNC_CONTROL: u32 = 0x2000_0000;
const CR0_MALFUNCTION_ALERT: u32 = 0x0000_8000;
const CR0_EMERGENCY_SIGNAL: u32 = 0x0000_4000;
const CR0_EXTERNAL_CALL: u32 = 0x0000_2000;
const CR0_SYNC_CHECK: u32 = 0x0000_1000;
pub(crate) const CR0_CLOCK_COMPARATOR: u32 = 0x0000_0800;
pub(crate) const CR0_CPU_TIMER: u32 = 0x0000_0400;
const CR0_INTERVAL_TIMER: u32 = 0x0000_0080;
const CR0_INTERRUPT_KEY: u32 = 0x0000_0040;

/// PSW bit 7: external mask.
const EXTERNAL_MASK: u8 = 0x01;

/// The interval timer at real location 80 is decremented in bit 31 at
/// 76800 per second (as if bit 23 were decremented at 300 per second,
/// p. 4-29): one decrement per 160000/3 TOD units. The remainder is kept
/// in thirds of a unit.
const INTERVAL_THIRDS: u64 = 160_000;
const INTERVAL_TIMER: u32 = 80;

/// An external-interruption condition: the code, and the CPU address to
/// store at locations 132-133 for an emergency signal or external call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct External {
    pub(crate) code: u16,
    pub(crate) cpu: Option<u16>,
}

impl Cpu {
    /// Makes the CPU's clock known to the other CPUs (D124): its offset
    /// and whether it runs, from now on (its time base). `set` for a
    /// SET CLOCK, which ends the uniqueness of STORE CLOCK's values so far.
    fn publish_clock(&self, set: bool) {
        self.config.publish_clock(
            self.cpu_address,
            self.tod.offset(),
            self.tod.running(),
            self.tod.base,
            set,
        );
    }

    /// Lets `units` pass for the clock of a CPU whose clock is not running
    /// (D124): its time base advances. A clock that SET CLOCK stopped
    /// starts when the TOD-clock sync control is off, where it stands, or
    /// at the first carry of another CPU's running clock into zeros in
    /// bits 32-63 after the SET CLOCK, from its value at that carry
    /// (pp. 4-24, 10-39). The carry's time comes from the other clock's
    /// offset, so the clock has the value it would have had from it on,
    /// whenever the CPU looks.
    #[inline(never)]
    fn elapse_clock(&mut self, units: u64) {
        if self.tod.state != TodState::Stopped {
            self.tod.base = self.tod.base.wrapping_add(units);
            return;
        }
        if self.cr[0] & CR0_SYNC_CONTROL == 0 {
            self.tod.state = TodState::Set;
            self.publish_clock(false);
            crate::signal_log::clock_started(self, None);
            self.tod.base = self.tod.base.wrapping_add(units);
            self.tod.value = self.tod.value.wrapping_add(units);
            return;
        }
        let now = self.tod.base.wrapping_add(units);
        let carry = self
            .config
            .first_carry(self.cpu_address, self.tod.stopped_at)
            .filter(|&(at, _)| {
                at.wrapping_sub(self.tod.stopped_at) <= now.wrapping_sub(self.tod.stopped_at)
            });
        match carry {
            Some((at, cpu)) => {
                self.tod.base = at;
                self.tod.state = TodState::Set;
                self.publish_clock(false);
                crate::signal_log::clock_started(self, Some(cpu));
                self.tod.base = now;
                self.tod.value = self.tod.value.wrapping_add(now.wrapping_sub(at));
            }
            None => self.tod.base = now,
        }
    }

    /// The TOD time that passes with an instruction: none with a host
    /// clock, else [`Self::time_per_instruction`], at least one unit so
    /// that time advances between any two instructions.
    #[inline]
    pub(crate) fn instruction_time(&self) -> u64 {
        if self.host_clock.is_some() {
            0
        } else {
            self.time_per_instruction.max(1)
        }
    }

    /// With a host clock: lets the host time that passed since the CPU
    /// last read it pass for its clock and timers (the clock advances as
    /// if bit 51 were incremented every microsecond, p. 4-24). Without
    /// one, nothing: virtual time passes by steps. A CPU not in the
    /// operating state lets the time pass for its clock alone, and in the
    /// load state for its CPU timer too (`Self::elapse_not_operating`).
    #[inline]
    pub fn sync_time(&mut self, mem: &MainStorage) {
        let Some(clock) = &mut self.host_clock else {
            return;
        };
        let units = clock.take();
        if units == 0 {
            return;
        }
        if self.state == crate::RunState::Operating {
            self.elapse(mem, units);
        } else {
            self.elapse_not_operating(units);
        }
    }

    /// Lets `units` of TOD time pass while the CPU is stopped or in the
    /// load state: the clock runs; the CPU timer "is decremented when the
    /// CPU is in the operating state or the load state" (p. 4-28); the
    /// interval timer "is also not decremented when the CPU is not in the
    /// operating state" (p. 4-29). The wait state is part of the
    /// operating state.
    #[inline(never)]
    fn elapse_not_operating(&mut self, units: u64) {
        if self.tod.running() {
            self.tod.value = self.tod.value.wrapping_add(units);
            self.tod.base = self.tod.base.wrapping_add(units);
        } else {
            self.elapse_clock(units);
        }
        if self.state == crate::RunState::Load {
            self.cpu_timer = self.cpu_timer.wrapping_sub(units);
        }
    }

    /// How many instructions of `units` each pass before the next
    /// decrement of the interval timer is due after one of them; `u64::MAX`
    /// without the interval timer.
    #[inline]
    pub(crate) fn instructions_to_interval_decrement(&self, units: u64) -> u64 {
        if !self.interval_timer || units == 0 {
            return u64::MAX;
        }
        (INTERVAL_THIRDS - self.interval_remainder.min(INTERVAL_THIRDS - 1)).div_ceil(3 * units)
    }

    /// Lets `units` of TOD time pass: the clock, the CPU timer and the
    /// interval timer advance. The interval timer is updated in storage
    /// only between instructions; a change from positive or zero to
    /// negative makes its interruption condition pending (p. 4-29).
    #[inline]
    pub(crate) fn elapse(&mut self, mem: &MainStorage, units: u64) {
        // Between most instructions: the clock runs, the CPU timer
        // counts, and the interval timer has no decrement due.
        if self.tod.running() {
            let thirds = self.interval_remainder + 3 * units;
            if !self.interval_timer || thirds < INTERVAL_THIRDS {
                self.tod.value = self.tod.value.wrapping_add(units);
                self.tod.base = self.tod.base.wrapping_add(units);
                self.cpu_timer = self.cpu_timer.wrapping_sub(units);
                if self.interval_timer {
                    self.interval_remainder = thirds;
                }
                return;
            }
        }
        self.elapse_all(mem, units);
    }

    /// [`Self::elapse`] in every case.
    #[inline(never)]
    fn elapse_all(&mut self, mem: &MainStorage, units: u64) {
        if self.tod.running() {
            self.tod.value = self.tod.value.wrapping_add(units);
            self.tod.base = self.tod.base.wrapping_add(units);
        } else {
            self.elapse_clock(units);
        }
        self.cpu_timer = self.cpu_timer.wrapping_sub(units);
        if !self.interval_timer {
            return;
        }
        let thirds = self.interval_remainder + 3 * units;
        // Most instructions bring no decrement: no division for them.
        if thirds < INTERVAL_THIRDS {
            self.interval_remainder = thirds;
            return;
        }
        let decrements = thirds / INTERVAL_THIRDS;
        self.interval_remainder = thirds % INTERVAL_THIRDS;
        // A virtual machine's interval timer, where the timer assist
        // updates it with the real one.
        self.vm_timer_assist(mem, decrements);
        let abs = self.absolute(INTERVAL_TIMER);
        let Ok(old) = mem.read_u32(abs) else {
            return;
        };
        let new = i64::from(old as i32) - decrements as i64;
        if old as i32 >= 0 && new < 0 {
            self.interval_timer_pending = true;
        }
        let _ = mem.write_u32(abs, new as u32);
        let _ = mem.mark(abs, true);
        self.timer_referenced(abs);
    }

    /// The clock-comparator condition: the comparator is less than the
    /// running clock, or the clock is in the error or not-operational
    /// state (p. 4-27). Only the implemented bits 0-55 are compared.
    pub(crate) fn clock_comparator_condition(&self) -> bool {
        match self.tod.state {
            TodState::Set | TodState::NotSet => {
                self.clock_comparator >> COMPARATOR_SHIFT < self.tod.value >> COMPARATOR_SHIFT
            }
            TodState::Error | TodState::NotOperational => true,
            TodState::Stopped => false,
        }
    }

    /// The external-interruption condition of highest priority for which
    /// the CPU is enabled: PSW bit 7 and the CR0 subclass mask
    /// (pp. 6-10, 6-11). The interval timer and the interrupt key are
    /// presented together, and with them the virtual-interval-timer
    /// assist's X'0100', under the interval timer's mask (SY20-0886-1, p.
    /// 1-421: bit 7 of the code, bits 8-15 for the conditions presented
    /// with it).
    pub(crate) fn external_condition(&self) -> Option<External> {
        if self.psw.system_mask & EXTERNAL_MASK == 0 {
            return None;
        }
        let cr0 = self.cr[0];
        let mut code = 0;
        if self.interval_timer_pending && cr0 & CR0_INTERVAL_TIMER != 0 {
            code |= 0x0080;
        }
        if self.vm_timer_pending && cr0 & CR0_INTERVAL_TIMER != 0 {
            code |= 0x0100;
        }
        if self.interrupt_key_pending && cr0 & CR0_INTERRUPT_KEY != 0 {
            code |= 0x0040;
        }
        if code != 0 {
            return Some(External { code, cpu: None });
        }
        // The malfunction alert, after the external signals (which Ferrite
        // does not have) and before the emergency signal; of several, the
        // smallest CPU address first (pp. 6-10, 6-11; D118 Q3).
        let malfunction = self.config.malfunction_alerts(self.cpu_address);
        if malfunction != 0 && cr0 & CR0_MALFUNCTION_ALERT != 0 {
            return Some(External {
                code: 0x1200,
                cpu: Some(malfunction.trailing_zeros() as u16),
            });
        }
        // The emergency signal of the smallest CPU address first (p. 6-11).
        let emergency = self.config.emergency_signals(self.cpu_address);
        if emergency != 0 && cr0 & CR0_EMERGENCY_SIGNAL != 0 {
            return Some(External {
                code: 0x1201,
                cpu: Some(emergency.trailing_zeros() as u16),
            });
        }
        if cr0 & CR0_EXTERNAL_CALL != 0
            && let Some(from) = self.config.external_call(self.cpu_address)
        {
            return Some(External {
                code: 0x1202,
                cpu: Some(from),
            });
        }
        // The TOD-clock sync check: this CPU's clock runs and another
        // CPU's running clock differs from it in bits 32-63 (p. 6-12;
        // D124: recognized at once, never with a clock that is not
        // running). Then every running clock differs from one other.
        if cr0 & CR0_SYNC_CHECK != 0 && self.tod.running() && self.config.sync_check() {
            return Some(External {
                code: 0x1003,
                cpu: None,
            });
        }
        if cr0 & CR0_CLOCK_COMPARATOR != 0 && self.clock_comparator_condition() {
            return Some(External {
                code: 0x1004,
                cpu: None,
            });
        }
        if cr0 & CR0_CPU_TIMER != 0 && (self.cpu_timer as i64) < 0 {
            return Some(External {
                code: 0x1005,
                cpu: None,
            });
        }
        None
    }

    /// Clears the conditions that are held pending until presented: the
    /// interval timer and interrupt key, a malfunction alert, an emergency
    /// signal, an external call. The clock comparator and CPU timer
    /// request directly (p. 6-11).
    pub(crate) fn clear_external(&mut self, e: External) {
        match e.code {
            0x1200 => self
                .config
                .clear_malfunction(self.cpu_address, e.cpu.unwrap_or(0)),
            0x1201 => self
                .config
                .clear_emergency(self.cpu_address, e.cpu.unwrap_or(0)),
            0x1202 => self.config.clear_external_call(self.cpu_address),
            0x1004 | 0x1005 => {}
            code => {
                if code & 0x0100 != 0 {
                    self.vm_timer_pending = false;
                }
                if code & 0x0080 != 0 {
                    self.interval_timer_pending = false;
                }
                if code & 0x0040 != 0 {
                    self.interrupt_key_pending = false;
                }
            }
        }
    }

    /// TOD units until the next enabled timer condition arises, if any: the
    /// clock passes the comparator, the CPU timer goes negative, or the
    /// interval timer goes negative.
    pub(crate) fn next_timer_event(&self, mem: &MainStorage) -> Option<u64> {
        if self.psw.system_mask & EXTERNAL_MASK == 0 {
            return None;
        }
        let cr0 = self.cr[0];
        let mut next: Option<u64> = None;
        let mut at = |units: u64| next = Some(next.map_or(units, |n| n.min(units)));
        if cr0 & CR0_CLOCK_COMPARATOR != 0 && self.tod.running() {
            if let Some(units) = self.units_to_comparator() {
                at(units);
            }
        } else if cr0 & CR0_CLOCK_COMPARATOR != 0
            && self.tod.state == TodState::Stopped
            && cr0 & CR0_SYNC_CONTROL != 0
            && let Some((carry, _)) = self
                .config
                .first_carry(self.cpu_address, self.tod.stopped_at)
        {
            // The clock starts at another clock's carry (D124), and the
            // comparator counts from there.
            at(carry.wrapping_sub(self.tod.base).clamp(1, u64::MAX >> 1));
        }
        if cr0 & CR0_CPU_TIMER != 0 && (self.cpu_timer as i64) >= 0 {
            at(self.cpu_timer.saturating_add(1));
        }
        if self.interval_timer
            && cr0 & CR0_INTERVAL_TIMER != 0
            && let Ok(v) = mem.read_u32(self.absolute(INTERVAL_TIMER))
            && v as i32 >= 0
        {
            let thirds = (u64::from(v) + 1) * INTERVAL_THIRDS - self.interval_remainder;
            at(thirds.div_ceil(3));
        }
        next
    }

    /// TOD units from the running clock to its first value whose bits
    /// 0-55 exceed the comparator: none when the clock does not run or
    /// the comparator condition holds already.
    pub(crate) fn units_to_comparator(&self) -> Option<u64> {
        if !self.tod.running() {
            return None;
        }
        ((self.clock_comparator >> COMPARATOR_SHIFT) + 1)
            .checked_mul(1 << COMPARATOR_SHIFT)
            .filter(|&t| t > self.tod.value)
            .map(|t| t - self.tod.value)
    }

    /// The CPU timer as stored by STORE CPU TIMER and store status.
    pub(crate) fn cpu_timer_value(&self) -> u64 {
        self.cpu_timer & !CPU_TIMER_UNIMPLEMENTED
    }

    /// What STORE CPU TIMER stores right after SET CPU TIMER set `value`.
    pub(crate) const fn cpu_timer_as_set(value: u64) -> u64 {
        value & !CPU_TIMER_UNIMPLEMENTED
    }

    /// The CPU timer set as by SET CPU TIMER.
    pub(crate) fn set_cpu_timer(&mut self, value: u64) {
        self.cpu_timer = value & !CPU_TIMER_UNIMPLEMENTED;
    }

    /// The clock comparator set as by SET CLOCK COMPARATOR.
    pub(crate) fn set_clock_comparator(&mut self, value: u64) {
        self.clock_comparator = value & !COMPARATOR_UNIMPLEMENTED;
    }

    /// The value STORE CLOCK stores, and its condition code (p. 7-35): cc
    /// 0 set, 1 not set, 2 error, 3 stopped or not operational (zeros). A
    /// running clock gives a value no STORE CLOCK on this CPU stored
    /// before, nor on any CPU while the running clocks are in step (p.
    /// 4-25; D124). The host clock is read before ([`Self::sync_time`]).
    pub(crate) fn store_clock_value(&mut self) -> (u64, u8) {
        match self.tod.state {
            TodState::Set => (self.unique_clock(), 0),
            TodState::NotSet => (self.unique_clock(), 1),
            TodState::Error => (self.tod.value, 2),
            TodState::Stopped => (self.tod.value, 3),
            TodState::NotOperational => (0, 3),
        }
    }

    /// The running clock's value made unique: at least one more than this
    /// CPU's last, and than any CPU's while the clocks are in step.
    fn unique_clock(&mut self) -> u64 {
        let value = self.config.unique_clock(self.tod.value.max(self.next_stck));
        self.next_stck = value.wrapping_add(1);
        value
    }

    /// STORE CLOCK (p. 7-35) and the clock and timer control instructions
    /// SET CLOCK, SET/STORE CLOCK COMPARATOR, SET/STORE CPU TIMER
    /// (pp. 10-39, 10-40, 10-47, 10-49).
    pub(crate) fn clock_instruction(&mut self, mem: &MainStorage, op: u16, addr: u32) -> Exec {
        if op != 0xB205 && !addr.is_multiple_of(8) {
            return Err(exc(P::Specification));
        }
        // The instructions that see or change the clock or the CPU timer
        // read the host clock first: the time up to them has passed.
        if matches!(op, 0xB204 | 0xB205 | 0xB208 | 0xB209) {
            self.sync_time(mem);
        }
        match op {
            // SCK: the CPU's own clock is set and stopped; it starts again
            // at once unless the TOD-clock sync control is on (D124).
            0xB204 => {
                let value = self.fetch_be::<8>(mem, addr)?;
                self.psw.cc = if self.tod.state == TodState::NotOperational {
                    3
                } else if !self.tod.settable {
                    1
                } else {
                    self.tod.value = value;
                    self.tod.stopped_at = self.tod.base;
                    self.tod.state = if self.cr[0] & CR0_SYNC_CONTROL != 0 {
                        TodState::Stopped
                    } else {
                        TodState::Set
                    };
                    self.next_stck = 0;
                    self.publish_clock(true);
                    0
                };
                crate::signal_log::set_clock(self, value);
            }
            0xB205 => {
                let (value, cc) = self.store_clock_value();
                self.store(mem, addr, &value.to_be_bytes())?;
                self.psw.cc = cc;
            }
            0xB206 => {
                let value = self.fetch_be::<8>(mem, addr)?;
                self.set_clock_comparator(value);
            }
            0xB207 => self.store(mem, addr, &self.clock_comparator.to_be_bytes())?,
            0xB208 => {
                let value = self.fetch_be::<8>(mem, addr)?;
                self.set_cpu_timer(value);
            }
            _ => self.store(mem, addr, &self.cpu_timer_value().to_be_bytes())?,
        }
        if op != 0xB205 {
            crate::signal_log::timer(self, op);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Psw, Step};

    /// BC-mode disabled wait, used as external new PSW.
    const DISABLED_WAIT: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0E, 0xEE];
    /// BC-mode enabled wait (external mask).
    const ENABLED_WAIT: [u8; 8] = [0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

    /// A CPU at X'1000' with `code` there and a disabled-wait external
    /// new PSW.
    fn cpu_with(code: &[u8]) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(88, &DISABLED_WAIT).unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        (cpu, mem)
    }

    #[test]
    fn a_host_clock_read_is_not_taken() {
        let now = Rc::new(std::cell::Cell::new(100u64));
        let source = Rc::clone(&now);
        let mut clock = HostClock::new(move || source.get());
        assert_eq!(clock.unread(), 100);
        assert_eq!(clock.take(), 100);
        now.set(160);
        assert_eq!(clock.unread(), 60);
        assert_eq!(clock.unread(), 60);
        assert_eq!(clock.take(), 60);
        assert_eq!(clock.unread(), 0);
    }

    #[test]
    fn store_clock_values_increase() {
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x05, 0x02, 0x00, // STCK  X'200'
            0xB2, 0x05, 0x02, 0x08, // STCK  X'208'
        ]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.step(&mem), Step::Executed);
        let first = mem.read_u64(0x200).unwrap();
        let second = mem.read_u64(0x208).unwrap();
        assert_eq!(second - first, cpu.time_per_instruction);
        assert_eq!(cpu.psw.cc, 0);
    }

    #[test]
    fn cpu_timer_interruption() {
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x08, 0x02, 0x00, // SPT   X'200'
            0x82, 0x00, 0x02, 0x08, // LPSW  X'208'         enabled, X'F00'
        ]);
        mem.write(0xF00, &[0x47, 0xF0, 0x0F, 0x00]).unwrap(); // B *
        // One microsecond, four steps; the rightmost byte is ignored.
        mem.write(0x200, &(TOD_MICROSECOND | 0xFF).to_be_bytes())
            .unwrap();
        mem.write(0x208, &[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x00])
            .unwrap();
        mem.write(132, &[0xAB, 0xCD]).unwrap();
        cpu.cr[0] = CR0_CPU_TIMER;
        for _ in 0..5 {
            assert_eq!(cpu.step(&mem), Step::Executed);
        }
        assert_eq!(cpu.cpu_timer as i64, -1024);
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x1005));
        assert_eq!(cpu.step(&mem), Step::Wait);
        // BC mode: the code in the old PSW, locations 132-133 unchanged.
        assert_eq!(mem.read_u16(26).unwrap(), 0x1005);
        assert_eq!(mem.read_u16(30).unwrap(), 0x0F00);
        assert_eq!(mem.read_u16(132).unwrap(), 0xABCD);
        // The condition remains while the timer is negative.
        cpu.psw = Psw::from_bytes(ENABLED_WAIT);
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x1005));
    }

    #[test]
    fn clock_comparator_in_the_wait_state() {
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x06, 0x02, 0x00, // SCKC  X'200'
            0xB2, 0x07, 0x02, 0x10, // STCKC X'210'
            0x82, 0x00, 0x02, 0x08, // LPSW  X'208'         enabled wait
        ]);
        let comparator = 1000 * TOD_MICROSECOND;
        mem.write(0x200, &(comparator | 0x7F).to_be_bytes())
            .unwrap();
        mem.write(0x208, &ENABLED_WAIT).unwrap();
        cpu.cr[0] = CR0_CLOCK_COMPARATOR;
        for _ in 0..3 {
            assert_eq!(cpu.step(&mem), Step::Executed);
        }
        // Bits 56-63 are not kept.
        assert_eq!(mem.read_u64(0x210).unwrap(), comparator);
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x1004));
        // Time jumped to the first clock value whose bits 0-55 exceed the
        // comparator.
        assert_eq!(cpu.tod.value, comparator + 256);
        assert_eq!(cpu.step(&mem), Step::Wait);
    }

    /// What a waiting CPU's thread sleeps to ([`Cpu::next_event`]): an
    /// event is ahead of the clock, by a unit at least, or there is none.
    /// A condition that is there already and that the CPU cannot take,
    /// the external mask or its subclass mask being off, is no event: a
    /// thread that slept up to it would not sleep at all, pass after pass
    /// (D98).
    #[test]
    fn an_event_is_ahead_or_there_is_none() {
        let (mut cpu, mem) = cpu_with(&[]);
        let all = CR0_CLOCK_COMPARATOR | CR0_CPU_TIMER | CR0_INTERVAL_TIMER;
        cpu.tod.value = 5000 * TOD_MICROSECOND;
        // The clock is past the comparator, and the CPU timer is negative.
        cpu.clock_comparator = 1000 * TOD_MICROSECOND;
        cpu.cpu_timer = u64::MAX;
        mem.write_u32(80, 0xFFFF_FFFF).unwrap();
        // A wait for I/O alone: the external mask is off.
        cpu.psw = Psw::from_bytes([0xFE, 0x02, 0, 0, 0, 0, 0, 0]);
        cpu.cr[0] = all;
        assert_eq!(cpu.next_event(&mem), None);
        // Enabled for external interruptions, and no subclass mask.
        cpu.psw = Psw::from_bytes(ENABLED_WAIT);
        cpu.cr[0] = 0;
        assert_eq!(cpu.next_event(&mem), None);
        // With the masks the conditions are interruptions, not events.
        cpu.cr[0] = all;
        assert_eq!(cpu.next_event(&mem), None);
        // The nearest events there are: the clock's next value above the
        // comparator, and the CPU timer's step below zero.
        cpu.clock_comparator = cpu.tod.value;
        assert_eq!(cpu.next_event(&mem), Some(1 << COMPARATOR_SHIFT));
        cpu.cpu_timer = 0;
        assert_eq!(cpu.next_event(&mem), Some(1));
    }

    #[test]
    fn disabled_wait_stops_time() {
        let (mut cpu, mem) = cpu_with(&[]);
        cpu.psw = Psw::from_bytes(DISABLED_WAIT);
        cpu.cr[0] = CR0_CLOCK_COMPARATOR | CR0_CPU_TIMER;
        cpu.cpu_timer = 1 << 40;
        cpu.clock_comparator = 1 << 40;
        assert_eq!(cpu.step(&mem), Step::Wait);
        assert_eq!(cpu.tod.value, 0);
    }

    #[test]
    fn interval_timer_is_decremented() {
        let (mut cpu, mem) = cpu_with(&[0x47, 0xF0, 0x0F, 0x00]); // B X'F00'
        mem.write(0xF00, &[0x47, 0xF0, 0x0F, 0x00]).unwrap(); // B *
        mem.write_u32(80, 100).unwrap();
        for _ in 0..1000 {
            assert_eq!(cpu.step(&mem), Step::Executed);
        }
        // 1000 steps of 1024 units: 19.2 decrements of bit 31.
        assert_eq!(mem.read_u32(80).unwrap(), 81);
        assert!(!cpu.interval_timer_pending);
        // Disabled by the manual control.
        cpu.interval_timer = false;
        cpu.step(&mem);
        assert_eq!(mem.read_u32(80).unwrap(), 81);
    }

    #[test]
    fn interval_timer_interruption_in_the_wait_state() {
        let (mut cpu, mem) = cpu_with(&[]);
        mem.write_u32(80, 2).unwrap();
        cpu.psw = Psw::from_bytes(ENABLED_WAIT);
        cpu.cr[0] = CR0_INTERVAL_TIMER;
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x0080));
        // Three decrements of 160000/3 units each.
        assert_eq!(cpu.tod.value, 160_000);
        assert_eq!(mem.read_u32(80).unwrap(), 0xFFFF_FFFF);
        assert!(!cpu.interval_timer_pending);
    }

    #[test]
    fn interrupt_key_and_interval_timer_together() {
        let (mut cpu, mem) = cpu_with(&[0x07, 0x00]);
        cpu.psw.system_mask = EXTERNAL_MASK;
        cpu.interval_timer_pending = true;
        cpu.press_interrupt_key();
        // Disabled for the subclasses: the instruction is executed.
        assert_eq!(cpu.step(&mem), Step::Executed);
        cpu.psw.address = 0x1000;
        cpu.cr[0] = CR0_INTERVAL_TIMER | CR0_INTERRUPT_KEY;
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x00C0));
        assert!(!cpu.interval_timer_pending && !cpu.interrupt_key_pending);
    }

    /// A host clock that reads `times` in turn, then the last of them.
    fn host_clock(times: &[u64]) -> HostClock {
        let times = times.to_vec();
        let next = std::cell::Cell::new(0);
        HostClock::new(move || {
            let i = next.get();
            next.set(i + 1);
            times[i.min(times.len() - 1)]
        })
    }

    /// Two STORE CLOCKs 1003 instructions apart, then a disabled wait.
    fn two_store_clocks() -> (Cpu, MainStorage) {
        let (cpu, mem) = cpu_with(&[
            0xB2, 0x05, 0x02, 0x00, // STCK  X'200'
            0x41, 0x10, 0x03, 0xE8, // LA    1,1000
            0x05, 0x20, //             BALR  2,0
            0x06, 0x12, //             BCTR  1,2      1000 times
            0xB2, 0x05, 0x02, 0x08, // STCK  X'208'
            0x82, 0x00, 0x02, 0x10, // LPSW  X'210'
        ]);
        mem.write(0x210, &DISABLED_WAIT).unwrap();
        (cpu, mem)
    }

    #[test]
    fn with_a_host_clock_store_clock_shows_the_time_of_the_host() {
        // CP measures the time between two STORE CLOCKs a few thousand
        // instructions apart, and divides by it in microseconds. It is
        // the host's time, not that of the instructions.
        let (mut cpu, mem) = two_store_clocks();
        cpu.host_clock = Some(host_clock(&[5 * TOD_MICROSECOND, 15 * TOD_MICROSECOND]));
        assert_eq!(cpu.run(&mem, 2000).1, Step::Wait);
        assert_eq!(cpu.gpr[1], 0);
        assert_eq!(mem.read_u64(0x200).unwrap(), 5 * TOD_MICROSECOND);
        assert_eq!(mem.read_u64(0x208).unwrap(), 15 * TOD_MICROSECOND);
    }

    #[test]
    fn with_a_host_clock_no_time_passes_with_the_instructions() {
        // The host clock stands still: the second STORE CLOCK stores the
        // next unique value, and the CPU timer is as it was.
        let (mut cpu, mem) = two_store_clocks();
        cpu.host_clock = Some(host_clock(&[0]));
        cpu.cpu_timer = 1 << 40;
        assert_eq!(cpu.run(&mem, 2000).1, Step::Wait);
        assert_eq!(cpu.gpr[1], 0);
        assert_eq!(
            mem.read_u64(0x208).unwrap(),
            mem.read_u64(0x200).unwrap() + 1
        );
        assert_eq!(cpu.cpu_timer, 1 << 40);
    }

    #[test]
    fn with_a_host_clock_the_cpu_timer_is_set_and_stored_at_the_time_of_the_host() {
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x08, 0x02, 0x00, // SPT   X'200'
            0xB2, 0x09, 0x02, 0x08, // STPT  X'208'
        ]);
        mem.write(0x200, &(1000 * TOD_MICROSECOND).to_be_bytes())
            .unwrap();
        // SET CPU TIMER at 1 µs, STORE CPU TIMER at 251 µs.
        cpu.host_clock = Some(host_clock(&[TOD_MICROSECOND, 251 * TOD_MICROSECOND]));
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(mem.read_u64(0x208).unwrap(), 750 * TOD_MICROSECOND);
    }

    #[test]
    fn with_a_host_clock_store_status_stores_the_cpu_timer_of_the_time_of_the_host() {
        // Stop and store status (SIGP): at absolute 216 (p. 4-37). The
        // CPU ran for 100 µs and stopped; the 50 µs stopped do not count.
        let (mut cpu, mem) = cpu_with(&[]);
        cpu.cpu_timer = 1000 * TOD_MICROSECOND;
        cpu.host_clock = Some(host_clock(&[100 * TOD_MICROSECOND, 150 * TOD_MICROSECOND]));
        cpu.sync_time(&mem);
        cpu.state = crate::RunState::Stopped;
        cpu.store_status_pending = true;
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(mem.read_u64(216).unwrap(), 900 * TOD_MICROSECOND);
    }

    #[test]
    fn with_a_host_clock_the_timers_run_only_as_the_cpu_state_lets_them() {
        // The interval timer in the operating state only (p. 4-29), the
        // CPU timer in the operating and the load state (p. 4-28), the
        // clock in every state; in the check-stop state the CPU timer
        // stands too (p. 11-11 leaves it to the model; D118 Q1). 3 ms of
        // host time each.
        for (state, cpu_timer, interval) in [
            (crate::RunState::Operating, true, true),
            (crate::RunState::Load, true, false),
            (crate::RunState::Stopped, false, false),
            (crate::RunState::CheckStop, false, false),
        ] {
            let (mut cpu, mem) = cpu_with(&[]);
            cpu.state = state;
            cpu.cpu_timer = 1 << 40;
            mem.write_u32(80, 0x7000_0000).unwrap();
            cpu.host_clock = Some(host_clock(&[3000 * TOD_MICROSECOND]));
            let tod = cpu.tod.value;
            cpu.sync_time(&mem);
            assert_eq!(cpu.tod.value, tod + 3000 * TOD_MICROSECOND, "{state:?}");
            let timer = if cpu_timer {
                (1 << 40) - 3000 * TOD_MICROSECOND
            } else {
                1 << 40
            };
            assert_eq!(cpu.cpu_timer, timer, "{state:?}");
            // 3 ms are 230 decrements of bit 31 at 76800 per second.
            let location_80 = if interval {
                0x7000_0000 - 230
            } else {
                0x7000_0000
            };
            assert_eq!(mem.read_u32(80).unwrap(), location_80, "{state:?}");
        }
    }

    #[test]
    fn with_a_host_clock_a_store_clock_past_the_comparator_ends_the_run() {
        // The host's time that STORE CLOCK brings makes the clock-comparator
        // condition pending: the interruption comes after it, not at the
        // end of the run.
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x05, 0x02, 0x00, // STCK  X'200'
            0x41, 0x10, 0x00, 0x01, // LA    1,1
            0x41, 0x10, 0x00, 0x02, // LA    1,2
            0x82, 0x00, 0x02, 0x10, // LPSW  X'210'
        ]);
        mem.write(0x210, &DISABLED_WAIT).unwrap();
        cpu.psw.system_mask = EXTERNAL_MASK;
        cpu.cr[0] = CR0_CLOCK_COMPARATOR;
        cpu.clock_comparator = 10 * TOD_MICROSECOND;
        cpu.host_clock = Some(host_clock(&[20 * TOD_MICROSECOND]));
        assert_eq!(cpu.run(&mem, 100), (2, Step::ExternalInterruption(0x1004)));
        // The external old PSW (BC mode) points after the STORE CLOCK.
        assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1004);
        assert_eq!(cpu.gpr[1], 0);
    }

    #[test]
    fn a_run_ends_before_set_clock_comparator() {
        // Of the instructions that have no handler, a run executes STORE
        // CLOCK only: it ends before SET CLOCK COMPARATOR, so that the
        // condition of the comparator it sets is seen after it, as in
        // steps.
        for run in [false, true] {
            let (mut cpu, mem) = cpu_with(&[
                0x41, 0x10, 0x00, 0x01, // LA    1,1
                0xB2, 0x06, 0x02, 0x00, // SCKC  X'200'         zero
                0x41, 0x10, 0x00, 0x02, // LA    1,2
                0x41, 0x10, 0x00, 0x03, // LA    1,3
            ]);
            cpu.psw.system_mask = EXTERNAL_MASK;
            cpu.cr[0] = CR0_CLOCK_COMPARATOR;
            cpu.clock_comparator = u64::MAX;
            let outcome = if run {
                cpu.run(&mem, 100)
            } else {
                let mut k = 1;
                loop {
                    let step = cpu.step(&mem);
                    if step != Step::Executed {
                        break (k, step);
                    }
                    k += 1;
                }
            };
            assert_eq!(outcome, (3, Step::ExternalInterruption(0x1004)), "{run}");
            assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1008, "{run}");
            assert_eq!(cpu.gpr[1], 1, "{run}");
        }
    }

    #[test]
    fn set_clock() {
        let (mut cpu, mem) = cpu_with(&[
            0xB2, 0x04, 0x02, 0x00, // SCK   X'200'
            0xB2, 0x05, 0x02, 0x08, // STCK  X'208'
            0xB7, 0x00, 0x02, 0x18, // LCTL  0,0,X'218'     sync control off
            0xB2, 0x05, 0x02, 0x10, // STCK  X'210'
            0xB2, 0x04, 0x02, 0x00, // SCK   X'200'
        ]);
        let value = 0x1234_5678_9ABC_DEF0;
        mem.write(0x200, &u64::to_be_bytes(value)).unwrap();
        // The TOD-clock sync control keeps the clock stopped.
        cpu.cr[0] = CR0_SYNC_CONTROL;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.tod.state), (0, TodState::Stopped));
        cpu.step(&mem);
        assert_eq!(cpu.psw.cc, 3);
        assert_eq!(mem.read_u64(0x208).unwrap(), value);
        // Without it, the clock starts.
        cpu.step(&mem);
        cpu.step(&mem);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(mem.read_u64(0x210).unwrap(), value + 1024);
        // The manual control in the secure position.
        cpu.tod.settable = false;
        cpu.step(&mem);
        assert_eq!(cpu.psw.cc, 1);
    }
}
