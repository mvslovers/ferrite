//! The log of the signals between CPUs: a diagnostic aid for races
//! between the CPUs of a multiprocessor, such as MVS/SP's at NIP on two
//! CPUs, to be laid beside what another side logs.
//!
//! With `FERRITE_SIGNAL_LOG` naming a file, each CPU writes a line to it
//! - for each SIGNAL PROCESSOR it executes: the order, the CPU addressed,
//!   the condition code, the status where it is stored (cc 1), the PSW
//!   after it and the general registers;
//! - for each order of SIGNAL PROCESSOR it performs (start, stop, stop and
//!   store status, restart, the resets);
//! - for each external interruption it takes: the code, the CPU that
//!   signalled for a malfunction alert, emergency signal or external call
//!   (X'1200', X'1201', X'1202'), the old PSW; and for each restart
//!   interruption;
//! - when it enters the wait state: the PSW, CR0, and what is pending,
//!   whatever the masks: in the CPU its own conditions (interval timer,
//!   interrupt key, the virtual interval timer, clock comparator, CPU
//!   timer), and in each CPU of the configuration the emergency signals,
//!   the external call and the orders not yet performed; and its general
//!   registers;
//! - for each program interruption it takes: the interruption code, the
//!   ILC, the old PSW, and the translation-exception address for a
//!   segment- or page-translation exception (X'10', X'11');
//! - for each SET STORAGE KEY and RESET REFERENCE BIT it executes (and
//!   their extended forms): the 2K block's absolute address and its key
//!   before and after;
//! - for each PURGE TLB and INVALIDATE PAGE TABLE ENTRY it executes (for
//!   IPTE its R1 and R2), and each TLB purge it performs for another
//!   CPU's IPTE;
//! - for each SET CLOCK it executes, and each start of a clock that SET
//!   CLOCK stopped (D124);
//! - for each SET and STORE CLOCK COMPARATOR and SET and STORE CPU TIMER
//!   it executes ([`timer`]): the comparator or the timer after it, the
//!   CPU's clock as the CPU has it then (and with a host clock how much
//!   host time has passed that the CPU has not yet read), when the
//!   comparator's condition arises or the timer goes negative, and the
//!   CR0 subclass mask;
//! - for the devices traced (`FERRITE_TRACE_IO`, [`crate::Io::trace`]):
//!   each I/O instruction it executes for one (the condition code, the
//!   CSW where it stores one, the PSW after it and CR2), and each I/O
//!   interruption it takes from one (the CSW, the old PSW and CR2);
//! - with `FERRITE_SIGNAL_WATCH` naming a logical address (in hex) as
//!   well, for the word there ([`accessed`]): each store that may cover it
//!   and each fetch that begins in it, with the word as it is before the
//!   access, and each change of the word, by whichever CPU sees it first
//!   (at an access to its 2K block, at the end of a run or step, or at a
//!   run's look at the other CPUs);
//! - with `FERRITE_SIGNAL_STEPS` giving a number N as well, for a window
//!   of the next N instructions of a CPU after each malfunction alert,
//!   emergency signal and external call it takes (X'1200', X'1201',
//!   X'1202'), or after each external interruption whose code
//!   `FERRITE_SIGNAL_STEPS_AFTER` names instead (X'1004', the clock
//!   comparator, say; [`opens`]), and after each SIGNAL
//!   PROCESSOR with the order emergency signal it executes
//!   ([`stepping`]): for each instruction its address and bytes, the
//!   condition code after it, the general registers it changed, and the
//!   real address of each store checked for it (the first byte of an
//!   operand stored, and of its part in each further 2K block). A window
//!   opened again within one goes on N instructions from there.
//!
//! With `FERRITE_SIGNAL_FROM` giving a time in seconds as well, the watch
//! and the windows begin that long after the log was opened ([`arm`]),
//! with a line; before, the CPUs run as with the log alone, so that the
//! watch's checks and the windows' steps do not change the timing of
//! what comes before.
//!
//! With `FERRITE_SIGNAL_RING` giving a number K as well, each CPU keeps a
//! ring of its last K entries ([`Ring`]): the address of each instruction
//! it executes, in runs and in steps, and between them a mark ([`Mark`])
//! of each interruption it takes (the code, and for an emergency signal
//! or external call the CPU that signalled), of each SIGNAL PROCESSOR it
//! executes (the order, the CPU addressed, the condition code) and of
//! each wait PSW it loads (its instruction address). With
//! `FERRITE_SIGNAL_RING_AT` giving a time in seconds, each CPU writes its
//! ring to the log once, oldest first, at its first look at the clock
//! that long after the log was opened ([`ring_due`]): a line for each
//! entry, an instruction's with its own number in the CPU's count of
//! instructions and a mark's with the count before it, as the log's other
//! lines have them. With `FERRITE_SIGNAL_RING_WHEN` naming a file, each
//! CPU writes it so at its first look once the file exists ([`asked`]),
//! whatever the time: a test that sees a hang makes the file, and the
//! rings have what came before it. A CPU writes only its own ring, which
//! no other CPU changes while it is written; it costs each instruction a
//! load and two stores, and nothing else of the CPU's timing until it is
//! written.
//!
//! Each line begins with the host's time since the log was opened, in
//! seconds to the microsecond, the CPU's address and the instructions it
//! has executed so far (a SIGNAL PROCESSOR counts itself). Lines are
//! written one at a time under a lock, so the file has them in the order
//! in which the CPUs wrote them. The CPU does what it does without the
//! log; unset, or a file that cannot be created, the log costs a test at
//! the end of each run and step, in SIGNAL PROCESSOR, and where an
//! external or restart interruption is taken or an order performed; and
//! one for the window at the start of each run, for each instruction a
//! step executes and for each store checked; one for the ring at the
//! start of each run and step and at each interruption. In a window the CPU steps,
//! so that each instruction is seen and each store checked; a store that
//! no check sees (a channel's, an assist's to real storage, an
//! interruption's) is not in a window's lines.
//!
//! The counts are kept here by CPU address, for the process's one
//! configuration with the log; a run's instructions before its last are
//! counted when that last one is executed ([`within`]), so that a line
//! of the watch within a run has the count of the run's start.
//!
//! The watch keeps the access cache from the word's 2K block, so that
//! every access of a CPU to it is checked, and seen here: that costs the
//! accesses to the block their checks, and every access that is checked
//! a test. A change that no CPU makes by an operand access (a channel's,
//! an assist's, an interruption's store) is seen when the next CPU looks.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ferrite_mem::MainStorage;

use crate::cpu::{ADDR_MASK, Cpu};
use crate::mp::{MAX_CPUS, order};
use crate::psw::Psw;
use crate::timer::{CR0_CLOCK_COMPARATOR, CR0_CPU_TIMER, HostClock, TOD_MICROSECOND, TodState};

/// The log: its file, when it was opened, and of the word watched, where
/// it was last seen (absolute) and what it was, and by CPU address the
/// instruction and the word of the last fetch of it logged.
struct Log {
    file: File,
    opened: Instant,
    word: Option<u64>,
    last: Option<u32>,
    fetched: [Option<(u32, u32)>; MAX_CPUS as usize],
}

/// The log, from `FERRITE_SIGNAL_LOG`.
static OUT: LazyLock<Option<Mutex<Log>>> = LazyLock::new(|| {
    let path = std::env::var_os("FERRITE_SIGNAL_LOG")?;
    File::create(path).ok().map(|file| {
        Mutex::new(Log {
            file,
            opened: Instant::now(),
            word: None,
            last: None,
            fetched: [None; MAX_CPUS as usize],
        })
    })
});

/// The word watched, from `FERRITE_SIGNAL_WATCH`; only with the log.
static WATCH: LazyLock<Option<u32>> = LazyLock::new(|| {
    OUT.as_ref()?;
    parse_watch(&std::env::var("FERRITE_SIGNAL_WATCH").ok()?)
});

/// By CPU address: the instructions executed in the runs and steps that
/// ended; those of the run under way before its last instruction; the wait
/// PSW the CPU had when its last run or step ended, zero when it was not
/// in the wait state (a wait PSW is never zero).
static COUNT: [AtomicU64; MAX_CPUS as usize] = [const { AtomicU64::new(0) }; MAX_CPUS as usize];
static WITHIN: [AtomicU64; MAX_CPUS as usize] = [const { AtomicU64::new(0) }; MAX_CPUS as usize];
static WAIT_PSW: [AtomicU64; MAX_CPUS as usize] = [const { AtomicU64::new(0) }; MAX_CPUS as usize];

/// When the watch and the windows begin, from `FERRITE_SIGNAL_FROM`: so
/// many seconds after the log was opened; only with the log, and none
/// without the variable, so that they begin with the log.
static FROM: LazyLock<Option<Instant>> = LazyLock::new(|| {
    let opened = OUT
        .as_ref()?
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .opened;
    let from = parse_from(&std::env::var("FERRITE_SIGNAL_FROM").ok()?)?;
    Some(opened + from)
});

/// Whether the time of `FERRITE_SIGNAL_FROM` has come ([`armed`]).
static ARMED: AtomicBool = AtomicBool::new(false);

/// The instructions of a window ([`stepping`]), from
/// `FERRITE_SIGNAL_STEPS`; only with the log, and zero without a window.
static STEPS: LazyLock<u64> = LazyLock::new(|| {
    OUT.as_ref()
        .and_then(|_| parse_steps(&std::env::var("FERRITE_SIGNAL_STEPS").ok()?))
        .unwrap_or(0)
});

/// The external interruptions after which a window opens ([`opens`]),
/// by their codes, from `FERRITE_SIGNAL_STEPS_AFTER`: a malfunction
/// alert, an emergency signal and an external call without it, or where
/// it does not parse.
static AFTER: LazyLock<Vec<u16>> = LazyLock::new(|| {
    std::env::var("FERRITE_SIGNAL_STEPS_AFTER")
        .ok()
        .and_then(|text| parse_codes(&text))
        .unwrap_or_else(|| vec![0x1200, 0x1201, 0x1202])
});

/// By CPU address: the count of instructions executed ([`executed`]) at
/// which its window ends, zero without one; and the real addresses of the
/// stores checked for the instruction of the window under way.
static END: [AtomicU64; MAX_CPUS as usize] = [const { AtomicU64::new(0) }; MAX_CPUS as usize];
static STORES: [Mutex<Vec<u32>>; MAX_CPUS as usize] =
    [const { Mutex::new(Vec::new()) }; MAX_CPUS as usize];

/// The most entries of a ring: one less than 64M, which take 256 MiB a
/// CPU ([`Ring::new`]).
const RING_MOST: usize = (1 << 26) - 1;

/// The entries of a CPU's ring ([`Ring`]), from `FERRITE_SIGNAL_RING`;
/// only with the log, and zero without a ring.
static RING_SIZE: LazyLock<usize> = LazyLock::new(|| {
    OUT.as_ref()
        .and_then(|_| parse_ring(&std::env::var("FERRITE_SIGNAL_RING").ok()?))
        .unwrap_or(0)
});

/// When each CPU writes its ring to the log ([`ring_due`]), from
/// `FERRITE_SIGNAL_RING_AT`: so many seconds after the log was opened;
/// only with a ring.
static RING_AT: LazyLock<Option<Instant>> = LazyLock::new(|| {
    if *RING_SIZE == 0 {
        return None;
    }
    let opened = OUT
        .as_ref()?
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .opened;
    let at = parse_from(&std::env::var("FERRITE_SIGNAL_RING_AT").ok()?)?;
    Some(opened + at)
});

/// The file whose making has each CPU write its ring ([`asked`]), from
/// `FERRITE_SIGNAL_RING_WHEN`; looked for only by a CPU with a ring.
static RING_WHEN: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| std::env::var_os("FERRITE_SIGNAL_RING_WHEN").map(PathBuf::from));

/// The file of `FERRITE_SIGNAL_RING_WHEN` was found: each CPU writes its
/// ring at its next look.
static RING_ASKED: AtomicBool = AtomicBool::new(false);

/// When the file of `FERRITE_SIGNAL_RING_WHEN` is looked for next, in
/// milliseconds from [`RING_EPOCH`]: at most once in [`RING_LOOK`].
static RING_NEXT: AtomicU64 = AtomicU64::new(0);

/// The time [`RING_NEXT`] counts from.
static RING_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// How often the file of `FERRITE_SIGNAL_RING_WHEN` is looked for at
/// most, in milliseconds: a look at a file is a call of the system, and
/// a waiting CPU's thread looks each time it wakes.
const RING_LOOK: u64 = 100;

/// By CPU address, its ring, made where it is first asked for.
static RINGS: [OnceLock<Ring>; MAX_CPUS as usize] = [const { OnceLock::new() }; MAX_CPUS as usize];

/// Whether the log is on.
#[inline]
pub(crate) fn enabled() -> bool {
    OUT.is_some()
}

/// The instructions the CPU at `cpu` has executed.
fn executed(cpu: u16) -> u64 {
    let i = usize::from(cpu);
    COUNT[i].load(Ordering::Relaxed) + WITHIN[i].load(Ordering::Relaxed)
}

/// A run of the CPU at `cpu` executes its last instruction after `n`.
#[inline]
pub(crate) fn within(cpu: u16, n: u64) {
    if enabled() {
        WITHIN[usize::from(cpu)].store(n, Ordering::Relaxed);
    }
}

/// A run or step of `cpu` ended after `n` instructions: they are counted,
/// a change of the word watched is logged, and a wait PSW that the CPU
/// did not have when its last run or step ended (one that an
/// interruption loaded in the wait state too); the CPU writes its ring
/// when the time has come.
#[inline]
pub(crate) fn passed(cpu: &Cpu, mem: &MainStorage, n: u64) {
    if !enabled() {
        return;
    }
    let i = usize::from(cpu.cpu_address);
    let before = COUNT[i].fetch_add(n, Ordering::Relaxed);
    WITHIN[i].store(0, Ordering::Relaxed);
    arm(cpu, mem, before, before + n);
    look(cpu, mem);
    let waits = cpu.psw.wait && cpu.state == crate::cpu::RunState::Operating;
    let now = if waits {
        u64::from_be_bytes(cpu.psw.to_bytes())
    } else {
        0
    };
    if WAIT_PSW[i].swap(now, Ordering::Relaxed) != now && waits {
        mark(cpu.cpu_address, Mark::Wait(cpu.psw.address));
        write(cpu.cpu_address, executed(cpu.cpu_address), &wait_line(cpu));
    }
    ring_due(cpu.cpu_address, before, before + n);
}

/// The CPU at `cpu`, after `n` instructions, did what `what` says.
fn write(cpu: u16, n: u64, what: &str) {
    let Some(out) = OUT.as_ref() else {
        return;
    };
    line(
        &mut out.lock().unwrap_or_else(|e| e.into_inner()),
        cpu,
        n,
        what,
    );
}

/// [`write`] with the log held.
fn line(log: &mut Log, cpu: u16, n: u64, what: &str) {
    let mut line = String::new();
    stamp(&mut line, log.opened.elapsed(), cpu, n, what);
    let _ = log.file.write_all(line.as_bytes());
}

/// A line of the log, at the time `t` since it was opened, to `text`.
fn stamp(text: &mut String, t: Duration, cpu: u16, n: u64, what: &str) {
    let _ = writeln!(
        text,
        "{:6}.{:06} cpu {cpu} at {n} {what}",
        t.as_secs(),
        t.subsec_micros()
    );
}

/// The address of the instruction the CPU executes, or executed last.
fn instruction(cpu: &Cpu) -> u32 {
    cpu.psw.address.wrapping_sub(2 * u32::from(cpu.psw.ilc)) & ADDR_MASK
}

/// The name of an order of SIGNAL PROCESSOR (GA22-7000-10, p. 4-38;
/// X'11' ESA/390's, SA22-7201-08, p. 4-47).
fn order_name(order: u8) -> &'static str {
    match order {
        0x01 => "sense",
        0x02 => "external call",
        0x03 => "emergency signal",
        0x04 => "start",
        0x05 => "stop",
        0x06 => "restart",
        0x07 => "initial program reset",
        0x08 => "program reset",
        0x09 => "stop and store status",
        0x0A => "initial microprogram load",
        0x0B => "initial CPU reset",
        0x0C => "CPU reset",
        0x11 => "store extended status at address",
        _ => "unassigned",
    }
}

/// The CPU executed SIGNAL PROCESSOR with `order` for the CPU at `target`:
/// its condition code is in the PSW, and `status` what it stored (cc 1).
pub(crate) fn sigp(cpu: &Cpu, order: u8, target: u16, status: Option<u32>) {
    if !enabled() {
        return;
    }
    let at = instruction(cpu);
    let mut what = format!(
        "sigp {order:02X} {} to cpu {target} at {at:06X}: cc {}",
        order_name(order),
        cpu.psw.cc
    );
    if let Some(status) = status {
        let _ = write!(what, ", status {status:08X}");
    }
    // The PSW and the registers, which name the routine that issued it
    // through a common one (R14).
    let _ = write!(what, ", psw {}", psw(&cpu.psw));
    registers(&mut what, cpu);
    let n = executed(cpu.cpu_address) + 1;
    mark(cpu.cpu_address, Mark::Sigp(order, target, cpu.psw.cc));
    write(cpu.cpu_address, n, &what);
    if order == 0x03 {
        open(cpu.cpu_address, n);
    }
}

/// The CPU's general registers at the end of a line.
fn registers(line: &mut String, cpu: &Cpu) {
    line.push_str("; registers");
    for r in 0..16 {
        let _ = write!(line, " {:08X}", cpu.gpr[r]);
    }
}

/// The CPU executed the I/O instruction `op` (`9C00` START I/O, ...) for
/// the traced device at `address`: its condition code is in the PSW, and
/// `csw` the CSW where it stored one.
pub(crate) fn io_instruction(cpu: &Cpu, op: u16, address: u16, csw: Option<u64>) {
    if !enabled() {
        return;
    }
    let at = instruction(cpu);
    let mut what = format!(
        "{} {address:03X} at {at:06X}: cc {}",
        io_name(op),
        cpu.psw.cc
    );
    if let Some(csw) = csw {
        let _ = write!(what, ", csw {csw:016X}");
    }
    let _ = write!(what, ", psw {} cr2 {:08X}", psw(&cpu.psw), cpu.cr[2]);
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The CPU takes an I/O interruption from the traced device at `address`
/// with `csw`; its PSW is the old one.
pub(crate) fn io_interruption(cpu: &Cpu, address: u16, csw: u64) {
    if !enabled() {
        return;
    }
    let what = format!(
        "io {address:03X}, csw {csw:016X}, old psw {} cr2 {:08X}",
        psw(&cpu.psw),
        cpu.cr[2]
    );
    write(cpu.cpu_address, executed(cpu.cpu_address), &what);
}

/// The name of an I/O instruction (GA22-7000-10, chapter 13).
fn io_name(op: u16) -> &'static str {
    match op {
        0x9C00 => "sio",
        0x9C01 => "siof",
        0x9C02 => "rio",
        0x9D00 => "tio",
        0x9D01 => "clrio",
        0x9E00 => "hio",
        0x9E01 => "hdv",
        0x9F00 => "tch",
        0xB203 => "stidc",
        _ => "i/o",
    }
}

/// The CPU takes an external interruption with `code`, signalled by the CPU
/// at `from` for an emergency signal or an external call.
pub(crate) fn external(cpu: &Cpu, code: u16, from: Option<u16>) {
    if !enabled() {
        return;
    }
    let mut what = format!("external {code:04X}");
    if let Some(from) = from {
        let _ = write!(what, " from cpu {from}");
    }
    let _ = write!(what, ", old psw {}", psw(&cpu.psw));
    let n = executed(cpu.cpu_address);
    mark(cpu.cpu_address, Mark::External(code, from));
    write(cpu.cpu_address, n, &what);
    if opens(code) {
        open(cpu.cpu_address, n);
    }
}

/// Whether an external interruption with `code`, as the CPU stores it,
/// opens a window where there are windows ([`open`]): one
/// `FERRITE_SIGNAL_STEPS_AFTER` names, or without it a malfunction
/// alert, an emergency signal or an external call.
fn opens(code: u16) -> bool {
    AFTER.contains(&code)
}

/// The CPU takes a program interruption with `code` and `ilc`, `old` its
/// old PSW (in the BC mode with the code and ILC), `tea` the
/// translation-exception address it stores.
pub(crate) fn program(cpu: &Cpu, code: u16, ilc: u8, old: &Psw, tea: Option<u32>) {
    if !enabled() {
        return;
    }
    let mut what = format!("program {code:04X} ilc {ilc}, old psw {}", psw(old));
    if let Some(tea) = tea {
        let _ = write!(what, ", translation-exception address {tea:08X}");
    }
    write(cpu.cpu_address, executed(cpu.cpu_address), &what);
}

/// The CPU executed `name` (SSK, RRB, SSKE, RRBE): the key of the 2K
/// block at `abs` is `new`, `old` before.
pub(crate) fn key_set(cpu: &Cpu, name: &str, abs: u64, old: u8, new: u8) {
    if !enabled() {
        return;
    }
    let what = format!(
        "{name} {abs:08X} key {old:02X} to {new:02X} at {:06X}",
        instruction(cpu)
    );
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The CPU executed PTLB, or IPTE with `ipte` its R1 and R2 (the
/// page-table origin, the virtual address), which the other CPUs perform
/// at their next interruption point.
pub(crate) fn purge(cpu: &Cpu, name: &str, ipte: Option<(u32, u32)>) {
    if !enabled() {
        return;
    }
    let mut what = format!("{name} at {:06X}", instruction(cpu));
    if let Some((r1, r2)) = ipte {
        let _ = write!(what, ", page table {r1:08X}, page {r2:08X}");
    }
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The CPU executed SET CLOCK with the operand `value` (D124): the
/// TOD-clock sync control and the condition code.
pub(crate) fn set_clock(cpu: &Cpu, value: u64) {
    if !enabled() {
        return;
    }
    let what = format!(
        "sck {} at {:06X}, sync control {}, cc {}",
        tod(value),
        instruction(cpu),
        if cpu.cr[0] & 0x2000_0000 != 0 {
            "on"
        } else {
            "off"
        },
        cpu.psw.cc
    );
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The CPU's clock, which SET CLOCK stopped, starts from its value
/// (D124): at the carry of the clock of the CPU at `carry`, or with the
/// TOD-clock sync control off.
pub(crate) fn clock_started(cpu: &Cpu, carry: Option<u16>) {
    if !enabled() {
        return;
    }
    let mut what = format!("clock starts at {}", tod(cpu.tod.value));
    match carry {
        Some(other) => {
            let _ = write!(what, ", at the carry of cpu {other}'s clock");
        }
        None => what.push_str(", sync control off"),
    }
    write(cpu.cpu_address, executed(cpu.cpu_address), &what);
}

/// The CPU executed SET CLOCK COMPARATOR, STORE CLOCK COMPARATOR, SET
/// CPU TIMER or STORE CPU TIMER (`op` X'B206' to X'B209'), for lost
/// timer wake-ups on a multiprocessor: a line with the comparator or
/// the timer after it ([`timer_line`]).
pub(crate) fn timer(cpu: &Cpu, op: u16) {
    if !enabled() {
        return;
    }
    let unread = cpu.host_clock.as_ref().map(HostClock::unread);
    let what = timer_line(cpu, op, unread);
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The line of [`timer`], `unread` the host time in TOD units that has
/// passed and that the CPU has not yet read (none without a host clock):
/// `sckc` or `stckc` and the comparator, `spt` or `stpt` and the CPU
/// timer as STORE CPU TIMER has it; the instruction's address; the CPU's
/// clock; for the comparator, whether its condition holds (the clock is
/// past it) or in how many microseconds of this clock it arises, and for
/// the timer whether it is negative or in how many it goes negative; and
/// the subclass mask in CR0 (bit 20 for the comparator, 21 for the
/// timer).
fn timer_line(cpu: &Cpu, op: u16, unread: Option<u64>) -> String {
    let comparator = matches!(op, 0xB206 | 0xB207);
    let (name, value) = match op {
        0xB206 => ("sckc", cpu.clock_comparator),
        0xB207 => ("stckc", cpu.clock_comparator),
        0xB208 => ("spt", cpu.cpu_timer_value()),
        _ => ("stpt", cpu.cpu_timer_value()),
    };
    let mut what = format!(
        "{name} {} at {:06X}, clock {}",
        tod(value),
        instruction(cpu),
        tod(cpu.tod.value)
    );
    let state = match cpu.tod.state {
        TodState::Set => "",
        TodState::NotSet => " (not set)",
        TodState::Stopped => " (stopped)",
        TodState::Error => " (error)",
        TodState::NotOperational => " (not operational)",
    };
    what.push_str(state);
    if let Some(unread) = unread {
        let _ = write!(what, ", host {} us ahead", micros(unread));
    }
    let (due, mask) = if comparator {
        let due = if cpu.clock_comparator_condition() {
            "condition pending".to_string()
        } else {
            match cpu.units_to_comparator() {
                Some(units) => format!("due in {} us", micros(units)),
                None => "clock not running".to_string(),
            }
        };
        (due, CR0_CLOCK_COMPARATOR)
    } else {
        let due = if (cpu.cpu_timer as i64) < 0 {
            "negative".to_string()
        } else {
            format!("negative in {} us", micros(cpu.cpu_timer + 1))
        };
        (due, CR0_CPU_TIMER)
    };
    let _ = write!(
        what,
        ", {due}, cr0 mask {}",
        if cpu.cr[0] & mask != 0 { "on" } else { "off" }
    );
    what
}

/// TOD units in microseconds, to the nanosecond (rounded down).
fn micros(units: u64) -> String {
    format!(
        "{}.{:03}",
        units / TOD_MICROSECOND,
        units % TOD_MICROSECOND * 1000 / TOD_MICROSECOND
    )
}

/// A TOD-clock value, its two words in hex.
fn tod(value: u64) -> String {
    format!("{:08X} {:08X}", value >> 32, value as u32)
}

/// A logical address in hex, with or without `0x`, rounded down to a
/// word.
fn parse_watch(text: &str) -> Option<u32> {
    let text = text.trim();
    let text = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u32::from_str_radix(text, 16)
        .ok()
        .map(|a| a & ADDR_MASK & !3)
}

/// A time in seconds, a decimal number such as `2.5`.
fn parse_from(text: &str) -> Option<Duration> {
    Duration::try_from_secs_f64(text.trim().parse().ok()?).ok()
}

/// Whether the watch and the windows have begun: at once without
/// `FERRITE_SIGNAL_FROM`, else from its time on ([`passed`]).
#[inline]
fn armed() -> bool {
    ARMED.load(Ordering::Relaxed) || FROM.is_none()
}

/// The CPU, after its instructions went from `before` to `after`, looks
/// whether the time of `FERRITE_SIGNAL_FROM` has come: after its first
/// instructions, and then once in 65536; when it has, the watch and the
/// windows begin, and the CPUs' caches of checked accesses keep nothing
/// they had, so that each access to the block of the word watched is
/// checked: by this CPU from now on, by another from the start of its
/// next run or its next look at the other CPUs within one.
fn arm(cpu: &Cpu, mem: &MainStorage, before: u64, after: u64) {
    if ARMED.load(Ordering::Relaxed)
        || before == after
        || (before != 0 && before >> 16 == after >> 16)
    {
        return;
    }
    let Some(from) = *FROM else {
        return;
    };
    if Instant::now() >= from && !ARMED.swap(true, Ordering::Relaxed) {
        mem.renew_key_generation();
        write(
            cpu.cpu_address,
            after,
            "from here the watch and the windows (FERRITE_SIGNAL_FROM)",
        );
    }
}

/// The instructions of a window, a decimal number; zero is none.
fn parse_steps(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// External-interruption codes in hex, separated by commas (`1004,1202`);
/// none in an empty text, and `None` where one is not a halfword in hex.
fn parse_codes(text: &str) -> Option<Vec<u16>> {
    text.split(',')
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(|code| u16::from_str_radix(code, 16).ok())
        .collect()
}

/// Whether the CPU at `cpu` is in a window: each instruction it executes
/// is logged ([`stepped`]), and steps, so that no run goes past one.
#[inline]
pub(crate) fn stepping(cpu: u16) -> bool {
    let end = END[usize::from(cpu)].load(Ordering::Relaxed);
    end != 0 && executed(cpu) < end
}

/// The CPU at `cpu` opens a window, or opens it anew, after `n`
/// instructions: the next ones are logged, as many as
/// `FERRITE_SIGNAL_STEPS` says.
fn open(cpu: u16, n: u64) {
    let steps = *STEPS;
    if steps != 0 && armed() {
        END[usize::from(cpu)].store(n + steps, Ordering::Relaxed);
    }
}

/// The CPU at `cpu` begins an instruction of its window: no store is
/// checked for it yet.
pub(crate) fn begin(cpu: u16) {
    STORES[usize::from(cpu)]
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// The CPU at `cpu`, in a window, checked a store at the real address
/// `real`: the first byte of an operand, or of its part in another 2K
/// block. One checked again (the check before an update's fetch, then
/// its store) is kept once.
pub(crate) fn stored(cpu: u16, real: u32) {
    let mut stores = STORES[usize::from(cpu)]
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !stores.contains(&real) {
        stores.push(real);
    }
}

/// The CPU executed the instruction `text` at `ia` in its window, with
/// the general registers `before` it: the line of the instruction.
pub(crate) fn stepped(cpu: &Cpu, ia: u32, text: &[u8], before: &[u32; 16]) {
    let i = usize::from(cpu.cpu_address);
    let stores = std::mem::take(&mut *STORES[i].lock().unwrap_or_else(|e| e.into_inner()));
    let what = step_line(ia, text, cpu.psw.cc, before, &cpu.gpr, &stores);
    write(cpu.cpu_address, executed(cpu.cpu_address) + 1, &what);
}

/// The line of an instruction of a window: its address and bytes, the
/// condition code after it, the general registers it changed, and the
/// real addresses of the stores checked for it.
fn step_line(
    ia: u32,
    text: &[u8],
    cc: u8,
    before: &[u32; 16],
    after: &[u32; 16],
    stores: &[u32],
) -> String {
    let mut line = format!("step {ia:06X} ");
    for b in text {
        let _ = write!(line, "{b:02X}");
    }
    let _ = write!(line, ": cc {cc}");
    for r in 0..16 {
        if before[r] != after[r] {
            let _ = write!(line, ", r{r} {:08X}", after[r]);
        }
    }
    for real in stores {
        let _ = write!(line, ", store at real {real:06X}");
    }
    line
}

/// The entries of a ring, a decimal number, at most [`RING_MOST`]; zero
/// is none.
fn parse_ring(text: &str) -> Option<usize> {
    text.trim().parse::<usize>().ok().map(|n| n.min(RING_MOST))
}

/// A CPU's ring (`FERRITE_SIGNAL_RING`): what it did last, as many
/// entries as the ring keeps, each newer one in the place of the oldest.
/// An entry is the address of an instruction the CPU executed, or a
/// [`Mark`] of what else it did, in the order in which it did them. Only
/// its CPU pushes to it, and writes it to the log ([`ring_due`]).
pub(crate) struct Ring {
    /// The places, more than the entries kept: a power of two, so that a
    /// push finds its place by a mask; and one at least that is not kept,
    /// the place of an instruction pushed and taken back ([`Self::unpush`])
    /// until the next push.
    places: Box<[AtomicU32]>,
    /// The entries kept.
    kept: usize,
    /// The entries pushed: the next goes to this place, modulo their
    /// number.
    pushed: AtomicU64,
    /// Whether the CPU wrote the ring to the log.
    written: AtomicBool,
}

impl Ring {
    /// A ring that keeps `kept` entries (not zero).
    fn new(kept: usize) -> Self {
        Self {
            places: (0..(kept + 1).next_power_of_two())
                .map(|_| AtomicU32::new(0))
                .collect(),
            kept,
            pushed: AtomicU64::new(0),
            written: AtomicBool::new(false),
        }
    }

    /// The CPU executes the instruction at `ia`.
    #[inline(always)]
    pub(crate) fn push(&self, ia: u32) {
        self.put(ia & ADDR_MASK);
    }

    /// The instruction pushed last is not executed: the run that pushed it
    /// leaves it to the step, or to what the run does after its handler
    /// ([`crate::cpu::Stop::NotInRun`]), which pushes it again.
    #[cold]
    pub(crate) fn unpush(&self) {
        let pushed = self.pushed.load(Ordering::Relaxed);
        self.pushed
            .store(pushed.saturating_sub(1), Ordering::Relaxed);
    }

    #[inline(always)]
    fn put(&self, entry: u32) {
        let pushed = self.pushed.load(Ordering::Relaxed);
        let place = pushed as usize & (self.places.len() - 1);
        self.places[place].store(entry, Ordering::Relaxed);
        self.pushed.store(pushed + 1, Ordering::Relaxed);
    }

    /// The entries kept, oldest first.
    fn entries(&self) -> Vec<u32> {
        let pushed = self.pushed.load(Ordering::Relaxed);
        let mask = self.places.len() as u64 - 1;
        (pushed.saturating_sub(self.kept as u64)..pushed)
            .map(|p| self.places[(p & mask) as usize].load(Ordering::Relaxed))
            .collect()
    }
}

/// What a CPU did besides an instruction, in its ring: an entry with a
/// kind of mark in its high byte, where an instruction's has zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// An external interruption with its code, and the CPU that signalled
    /// for an emergency signal or an external call.
    External(u16, Option<u16>),
    /// A program interruption with its code.
    Program(u16),
    /// A supervisor-call interruption with its code.
    SupervisorCall(u16),
    /// An I/O interruption from the device at the address.
    Io(u16),
    /// A restart interruption.
    Restart,
    /// SIGNAL PROCESSOR: the order, the CPU addressed (the low 14 bits of
    /// its address), the condition code.
    Sigp(u8, u16, u8),
    /// A wait PSW loaded, with its instruction address.
    Wait(u32),
}

impl Mark {
    /// The entry of the mark.
    fn entry(self) -> u32 {
        match self {
            Self::External(code, from) => {
                1 << 24 | u32::from(code) | from.map_or(0, |c| 1 << 20 | (u32::from(c) & 0xF) << 16)
            }
            Self::Program(code) => 2 << 24 | u32::from(code),
            Self::SupervisorCall(code) => 3 << 24 | u32::from(code),
            Self::Io(address) => 4 << 24 | u32::from(address),
            Self::Restart => 5 << 24,
            Self::Sigp(order, target, cc) => {
                6 << 24
                    | u32::from(order) << 16
                    | u32::from(cc & 3) << 14
                    | u32::from(target) & 0x3FFF
            }
            Self::Wait(address) => 7 << 24 | address & ADDR_MASK,
        }
    }

    /// The mark of `entry`; none for an instruction's.
    fn of(entry: u32) -> Option<Self> {
        let code = entry as u16;
        Some(match entry >> 24 {
            0 => return None,
            1 => Self::External(
                code,
                (entry & 1 << 20 != 0).then_some((entry >> 16 & 0xF) as u16),
            ),
            2 => Self::Program(code),
            3 => Self::SupervisorCall(code),
            4 => Self::Io(code),
            5 => Self::Restart,
            6 => Self::Sigp(
                (entry >> 16) as u8,
                (entry & 0x3FFF) as u16,
                (entry >> 14 & 3) as u8,
            ),
            _ => Self::Wait(entry & ADDR_MASK),
        })
    }

    /// The text of the mark in the log.
    fn text(self) -> String {
        match self {
            Self::External(code, Some(from)) => format!("external {code:04X} from cpu {from}"),
            Self::External(code, None) => format!("external {code:04X}"),
            Self::Program(code) => format!("program {code:04X}"),
            Self::SupervisorCall(code) => format!("svc {code:02X}"),
            Self::Io(address) => format!("io {address:03X}"),
            Self::Restart => "restart".to_string(),
            Self::Sigp(order, target, cc) => format!("sigp {order:02X} to cpu {target}: cc {cc}"),
            Self::Wait(address) => format!("wait, psw address {address:06X}"),
        }
    }
}

/// The ring of the CPU at `cpu`, with `FERRITE_SIGNAL_RING`.
#[inline]
pub(crate) fn ring(cpu: u16) -> Option<&'static Ring> {
    let kept = *RING_SIZE;
    if kept == 0 {
        return None;
    }
    Some(RINGS[usize::from(cpu)].get_or_init(|| Ring::new(kept)))
}

/// The CPU at `cpu` did what `mark` says: an entry of its ring.
#[inline]
pub(crate) fn mark(cpu: u16, mark: Mark) {
    if let Some(ring) = ring(cpu) {
        ring.put(mark.entry());
    }
}

/// The CPU at `cpu`, after its instructions went from `before` to
/// `after`, writes its ring to the log once the time of
/// `FERRITE_SIGNAL_RING_AT` has come or the file of
/// `FERRITE_SIGNAL_RING_WHEN` was found. It looks at each step that
/// executes no instruction (in the wait state, stopped, at an
/// interruption), which a waiting CPU's thread makes each time it wakes,
/// and when its count passes a multiple of 65536.
fn ring_due(cpu: u16, before: u64, after: u64) {
    if RING_AT.is_none() && RING_WHEN.is_none() {
        return;
    }
    if before != after && before >> 16 == after >> 16 {
        return;
    }
    let Some(ring) = ring(cpu) else {
        return;
    };
    if !ring.written.load(Ordering::Relaxed)
        && (RING_AT.is_some_and(|at| Instant::now() >= at) || asked())
        && !ring.written.swap(true, Ordering::Relaxed)
    {
        write_ring(cpu, ring);
    }
}

/// Whether the file of `FERRITE_SIGNAL_RING_WHEN` was found: by this
/// look, or by one before it of any CPU. The file is looked for at most
/// once in [`RING_LOOK`].
fn asked() -> bool {
    let Some(path) = RING_WHEN.as_ref() else {
        return false;
    };
    if RING_ASKED.load(Ordering::Relaxed) {
        return true;
    }
    let now = RING_EPOCH.elapsed().as_millis() as u64;
    if now < RING_NEXT.load(Ordering::Relaxed) {
        return false;
    }
    RING_NEXT.store(now + RING_LOOK, Ordering::Relaxed);
    if path.exists() {
        RING_ASKED.store(true, Ordering::Relaxed);
        return true;
    }
    false
}

/// The CPU at `cpu` writes its ring to the log ([`ring_lines`]), in
/// writes of a megabyte, all of them with the log held: no other line
/// comes between them.
fn write_ring(cpu: u16, ring: &Ring) {
    let Some(out) = OUT.as_ref() else {
        return;
    };
    let entries = ring.entries();
    let mut log = out.lock().unwrap_or_else(|e| e.into_inner());
    let t = log.opened.elapsed();
    let mut text = String::new();
    for (n, what) in ring_lines(&entries, executed(cpu)) {
        stamp(&mut text, t, cpu, n, &what);
        if text.len() >= 1 << 20 {
            let _ = log.file.write_all(text.as_bytes());
            text.clear();
        }
    }
    let _ = log.file.write_all(text.as_bytes());
}

/// The lines of a ring with `entries`, oldest first, whose newest
/// instruction is the CPU's `n`-th, with the count of each: a line of the
/// entries and the instructions among them, at `n`; then a line for each
/// entry, an instruction's with its own number, a mark's with the
/// instructions before it. Each instruction a CPU executes is pushed
/// once, so that its newest is its last one counted.
fn ring_lines(entries: &[u32], n: u64) -> impl Iterator<Item = (u64, String)> + '_ {
    let instructions = entries.iter().filter(|e| Mark::of(**e).is_none()).count() as u64;
    let head = format!(
        "ring: the last {} entries, {instructions} of them instructions",
        entries.len()
    );
    let mut count = n.saturating_sub(instructions);
    std::iter::once((n, head)).chain(entries.iter().map(move |&entry| match Mark::of(entry) {
        None => {
            count += 1;
            (count, format!("ring {entry:06X}"))
        }
        Some(mark) => (count, format!("ring {}", mark.text())),
    }))
}

/// Whether the logical address `logical` is in the 2K block of the word
/// watched: the access cache keeps no entry for that block, so that every
/// access to it is checked, and seen by [`accessed`].
#[inline]
pub(crate) fn watching(logical: u32) -> bool {
    WATCH.is_some_and(|w| (w ^ logical) & !0x7FF == 0) && armed()
}

/// The CPU checked an access to the byte at the logical address `logical`,
/// in the 2K block of the word watched, at the absolute address `abs`. A
/// store that begins in the block at or before the word's last byte (one
/// that may cover the word) and a fetch that begins in the word are
/// logged, with the word as it is before the access; a change of the word
/// since it was last seen is logged first. A fetch by the instruction of
/// the CPU's last fetch logged, of the word as it was then, is not logged
/// again: a loop that waits for the word to change logs its first fetch,
/// and its first after the change.
pub(crate) fn accessed(cpu: &Cpu, mem: &MainStorage, logical: u32, abs: u64, store: bool) {
    let Some(w) = *WATCH else {
        return;
    };
    let logged = if store {
        logical <= w + 3
    } else {
        (w..=w + 3).contains(&logical)
    };
    let ia = instruction(cpu);
    let what = logged.then(|| {
        format!(
            "{} at {logical:06X} (absolute {abs:08X}) by the instruction at {ia:06X}",
            if store { "store" } else { "fetch" },
        )
    });
    let word = (abs & !0x7FF) | u64::from(w & 0x7FF);
    let fetch = (logged && !store).then_some(ia);
    seen(cpu.cpu_address, mem, Some(word), what.as_deref(), fetch);
}

/// The CPU looks at the word watched, where it was last seen: a change is
/// logged.
#[inline]
pub(crate) fn look(cpu: &Cpu, mem: &MainStorage) {
    if WATCH.is_some() && armed() {
        seen(cpu.cpu_address, mem, None, None, None);
    }
}

/// The CPU at `cpu` sees the word watched, at the absolute address `word`
/// or where it was last seen; and did what `what` says, if anything, with
/// the word as it is: a fetch by the instruction at `fetch`.
fn seen(cpu: u16, mem: &MainStorage, word: Option<u64>, what: Option<&str>, fetch: Option<u32>) {
    let (Some(w), Some(out)) = (*WATCH, OUT.as_ref()) else {
        return;
    };
    let mut log = out.lock().unwrap_or_else(|e| e.into_inner());
    let n = executed(cpu);
    if let Some(word) = word
        && log.word != Some(word)
    {
        // Another frame, or the first access: nothing to compare.
        log.word = Some(word);
        log.last = None;
    }
    let Some(at) = log.word else {
        return;
    };
    let now = mem.read_u32(at).ok();
    if let (Some(was), Some(now)) = (log.last, now)
        && was != now
    {
        let what = format!("word {w:06X} (absolute {at:08X}) changed from {was:08X} to {now:08X}");
        line(&mut log, cpu, n, &what);
    }
    if let (Some(what), Some(now)) = (what, now) {
        let fetched = &mut log.fetched[usize::from(cpu)];
        let again = fetch.is_some() && *fetched == fetch.map(|ia| (ia, now));
        if fetch.is_some() {
            *fetched = fetch.map(|ia| (ia, now));
        }
        if !again {
            line(&mut log, cpu, n, &format!("{what}: word {now:08X}"));
        }
    }
    log.last = now;
}

/// The CPU takes a restart interruption.
pub(crate) fn restart(cpu: &Cpu) {
    if enabled() {
        let what = format!("restart, old psw {}", psw(&cpu.psw));
        write(cpu.cpu_address, executed(cpu.cpu_address), &what);
    }
}

/// The CPU performs the orders `orders` of SIGNAL PROCESSOR
/// ([`crate::mp::order`]).
pub(crate) fn performs(cpu: &Cpu, orders: u32) {
    if enabled() && orders != 0 {
        let what = format!("performs {}", orders_named(orders));
        write(cpu.cpu_address, executed(cpu.cpu_address), &what);
    }
}

/// The orders not yet performed, by name.
fn orders_named(orders: u32) -> String {
    let names = [
        (order::START, "start"),
        (order::STOP, "stop"),
        (order::RESTART, "restart"),
        (order::STORE_STATUS, "store status"),
        (order::CPU_RESET, "CPU reset"),
        (order::INITIAL_CPU_RESET, "initial CPU reset"),
        (order::STORE_EXTENDED, "store extended status"),
        (order::PURGE_TLB, "TLB purge"),
        (order::TESTS, "address compare or rate change"),
    ];
    let named: Vec<&str> = names
        .iter()
        .filter(|(bit, _)| orders & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    named.join(" and ")
}

fn psw(p: &Psw) -> String {
    let b = p.to_bytes();
    format!(
        "{:08X} {:08X}",
        u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        u32::from_be_bytes([b[4], b[5], b[6], b[7]])
    )
}

/// The line of a CPU that enters the wait state.
fn wait_line(cpu: &Cpu) -> String {
    let mut own = vec![];
    if cpu.interval_timer_pending {
        own.push("interval timer");
    }
    if cpu.interrupt_key_pending {
        own.push("interrupt key");
    }
    if cpu.vm_timer_pending {
        own.push("virtual interval timer");
    }
    if cpu.clock_comparator_condition() {
        own.push("clock comparator");
    }
    if (cpu.cpu_timer as i64) < 0 {
        own.push("CPU timer");
    }
    let mut line = format!(
        "wait psw {} cr0 {:08X}; pending in it: {}",
        psw(&cpu.psw),
        cpu.cr[0],
        if own.is_empty() {
            "nothing".to_string()
        } else {
            own.join(", ")
        }
    );
    for c in 0..cpu.config.cpus() {
        let _ = write!(line, "; cpu {c}: {}", signals(&cpu.config, c));
    }
    // The registers, which name the caller of a wait that the program
    // loads after a check of its own (R14, R15).
    registers(&mut line, cpu);
    line
}

/// The malfunction alerts, the emergency signals, the external call and
/// the orders pending in the CPU at `c`.
fn signals(config: &crate::mp::Configuration, c: u16) -> String {
    let mut parts = vec![];
    let from = |bits: u32| -> String {
        let cpus: Vec<String> = (0..32)
            .filter(|b| bits & (1 << b) != 0)
            .map(|b| b.to_string())
            .collect();
        cpus.join(", ")
    };
    let malfunction = config.malfunction_alerts(c);
    if malfunction != 0 {
        parts.push(format!("malfunction alert from cpu {}", from(malfunction)));
    }
    let emergency = config.emergency_signals(c);
    if emergency != 0 {
        parts.push(format!("emergency signal from cpu {}", from(emergency)));
    }
    if let Some(from) = config.external_call(c) {
        parts.push(format!("external call from cpu {from}"));
    }
    let orders = config.orders(c);
    if orders != 0 {
        parts.push(format!("orders {}", orders_named(orders)));
    }
    if parts.is_empty() {
        "nothing".to_string()
    } else {
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_are_named() {
        assert_eq!(order_name(0x03), "emergency signal");
        assert_eq!(order_name(0x0D), "unassigned");
        assert_eq!(
            orders_named(order::STOP | order::STORE_STATUS),
            "stop and store status"
        );
        assert_eq!(orders_named(order::RESTART), "restart");
        assert_eq!(orders_named(order::PURGE_TLB), "TLB purge");
        assert_eq!(orders_named(order::TESTS), "address compare or rate change");
    }

    #[test]
    fn a_step_line_has_the_registers_changed_and_the_stores() {
        let before = [0u32; 16];
        let mut after = before;
        after[1] = 0x00FF_E278;
        after[15] = 0x8000_0001;
        assert_eq!(
            step_line(
                0xDF_15D6,
                &[0x50, 0x10, 0xF0, 0x00],
                2,
                &before,
                &after,
                &[0xFF_F278, 0x1000]
            ),
            "step DF15D6 5010F000: cc 2, r1 00FFE278, r15 80000001, \
             store at real FFF278, store at real 001000"
        );
        assert_eq!(
            step_line(0x1000, &[0x07, 0xFE], 0, &before, &before, &[]),
            "step 001000 07FE: cc 0"
        );
    }

    #[test]
    fn a_store_checked_again_is_kept_once() {
        // CPU 15, which no other test here has.
        begin(15);
        for real in [0x200, 0x300, 0x200] {
            stored(15, real);
        }
        let stores = std::mem::take(&mut *STORES[15].lock().unwrap());
        assert_eq!(stores, [0x200, 0x300]);
    }

    #[test]
    fn the_steps_of_a_window_are_a_decimal_number() {
        assert_eq!(parse_steps(" 200 "), Some(200));
        assert_eq!(parse_steps("0"), Some(0));
        assert_eq!(parse_steps("x10"), None);
    }

    #[test]
    fn the_codes_that_open_a_window_are_halfwords_in_hex() {
        assert_eq!(parse_codes("1004, 1202"), Some(vec![0x1004, 0x1202]));
        assert_eq!(parse_codes("0040,"), Some(vec![0x0040]));
        assert_eq!(parse_codes(""), Some(vec![]));
        assert_eq!(parse_codes("1004,x"), None);
        assert_eq!(parse_codes("10040"), None);
    }

    #[test]
    fn the_entries_of_a_ring_are_a_decimal_number() {
        assert_eq!(parse_ring(" 1000000 "), Some(1_000_000));
        assert_eq!(parse_ring("0"), Some(0));
        assert_eq!(parse_ring("1e6"), None);
        assert_eq!(parse_ring(&u64::MAX.to_string()), Some(RING_MOST));
    }

    #[test]
    fn a_mark_is_an_entry_and_back() {
        let marks = [
            Mark::External(0x1201, Some(0)),
            Mark::External(0x1201, Some(15)),
            Mark::External(0x1004, None),
            Mark::Program(0x0011),
            Mark::Program(0x0091),
            Mark::SupervisorCall(0x00FF),
            Mark::Io(0x0F0E),
            Mark::Restart,
            Mark::Sigp(0x03, 1, 0),
            Mark::Sigp(0x0B, 0x3FFF, 3),
            Mark::Wait(0x00FF_FFFE),
            Mark::Wait(0),
        ];
        for mark in marks {
            assert_eq!(Mark::of(mark.entry()), Some(mark), "{mark:?}");
        }
        // An instruction's entry is its address.
        assert_eq!(Mark::of(0x00FF_FFFE), None);
        assert_eq!(Mark::of(0), None);
        let texts: Vec<String> = marks.iter().map(|m| m.text()).collect();
        assert_eq!(
            texts,
            [
                "external 1201 from cpu 0",
                "external 1201 from cpu 15",
                "external 1004",
                "program 0011",
                "program 0091",
                "svc FF",
                "io F0E",
                "restart",
                "sigp 03 to cpu 1: cc 0",
                "sigp 0B to cpu 16383: cc 3",
                "wait, psw address FFFFFE",
                "wait, psw address 000000",
            ]
        );
    }

    #[test]
    fn a_ring_keeps_its_last_entries() {
        let ring = Ring::new(3);
        assert_eq!(ring.places.len(), 4);
        ring.push(0x1000);
        ring.push(0xFF_1002);
        assert_eq!(ring.entries(), [0x1000, 0xFF_1002]);
        // An address of 31 bits is one of 24.
        ring.push(0x7F00_1004);
        ring.put(Mark::Restart.entry());
        assert_eq!(ring.entries(), [0xFF_1002, 0x1004, 5 << 24]);
        // One taken back, and pushed again: the oldest is the one before.
        ring.push(0x1006);
        ring.unpush();
        assert_eq!(ring.entries(), [0xFF_1002, 0x1004, 5 << 24]);
        ring.push(0x1006);
        ring.push(0x1008);
        assert_eq!(ring.entries(), [5 << 24, 0x1006, 0x1008]);
    }

    #[test]
    fn the_lines_of_a_ring_have_the_counts_of_the_instructions() {
        let entries = [
            0x1002,
            Mark::Sigp(0x03, 1, 0).entry(),
            0x1006,
            Mark::SupervisorCall(5).entry(),
            0x1100,
            0x1104,
            Mark::Wait(0xEEE).entry(),
        ];
        let lines: Vec<(u64, String)> = ring_lines(&entries, 105).collect();
        let lines: Vec<(u64, &str)> = lines.iter().map(|(n, l)| (*n, l.as_str())).collect();
        assert_eq!(
            lines,
            [
                (105, "ring: the last 7 entries, 4 of them instructions"),
                (102, "ring 001002"),
                (102, "ring sigp 03 to cpu 1: cc 0"),
                (103, "ring 001006"),
                (103, "ring svc 05"),
                (104, "ring 001100"),
                (105, "ring 001104"),
                (105, "ring wait, psw address 000EEE"),
            ]
        );
        // A ring with nothing in it.
        assert_eq!(
            ring_lines(&[], 0).collect::<Vec<_>>(),
            [(
                0,
                "ring: the last 0 entries, 0 of them instructions".to_string()
            )]
        );
    }

    #[test]
    fn the_time_of_the_beginning_is_in_seconds() {
        assert_eq!(parse_from(" 2.5 "), Some(Duration::from_millis(2500)));
        assert_eq!(parse_from("0"), Some(Duration::ZERO));
        assert_eq!(parse_from("-1"), None);
        assert_eq!(parse_from("soon"), None);
    }

    #[test]
    fn a_timer_line_has_the_clock_and_when_it_is_due() {
        let config = crate::mp::Configuration::new(1);
        let mut cpu = config.cpu(0);
        // After the instruction at X'1000'.
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x04]);
        cpu.psw.ilc = 2;
        cpu.cr[0] = CR0_CLOCK_COMPARATOR;
        cpu.tod.value = 0x0010_0000;
        // Bits 0-55 compared: the first clock past it is X'101100'.
        cpu.clock_comparator = 0x0010_1000;
        assert_eq!(
            timer_line(&cpu, 0xB206, None),
            "sckc 00000000 00101000 at 001000, clock 00000000 00100000, \
             due in 1.062 us, cr0 mask on"
        );
        // With a host clock read earlier, and a clock not set.
        cpu.tod.state = TodState::NotSet;
        assert_eq!(
            timer_line(&cpu, 0xB207, Some(6 * TOD_MICROSECOND + 1)),
            "stckc 00000000 00101000 at 001000, clock 00000000 00100000 (not set), \
             host 6.000 us ahead, due in 1.062 us, cr0 mask on"
        );
        // The clock past the comparator, and a clock that does not run.
        cpu.tod.state = TodState::Set;
        cpu.clock_comparator = 0x000F_FF00;
        assert!(timer_line(&cpu, 0xB206, None).ends_with(", condition pending, cr0 mask on"));
        // Stopped, the comparator ahead of the clock: no time to it.
        cpu.tod.state = TodState::Stopped;
        cpu.clock_comparator = 0x0010_1000;
        assert!(
            timer_line(&cpu, 0xB206, None).ends_with(" (stopped), clock not running, cr0 mask on")
        );
        // The CPU timer: it goes negative after itself and one unit; as
        // STORE CPU TIMER has it, the rightmost byte zeros.
        cpu.tod.state = TodState::Set;
        cpu.cr[0] = crate::timer::CR0_CPU_TIMER;
        cpu.cpu_timer = 5 * TOD_MICROSECOND - 1;
        assert_eq!(
            timer_line(&cpu, 0xB208, None),
            "spt 00000000 00004F00 at 001000, clock 00000000 00100000, \
             negative in 5.000 us, cr0 mask on"
        );
        cpu.cpu_timer = 0;
        assert!(timer_line(&cpu, 0xB209, None).ends_with(", negative in 0.000 us, cr0 mask on"));
        cpu.cpu_timer = u64::MAX;
        cpu.cr[0] = CR0_CLOCK_COMPARATOR;
        assert_eq!(
            timer_line(&cpu, 0xB209, None),
            "stpt FFFFFFFF FFFFFF00 at 001000, clock 00000000 00100000, \
             negative, cr0 mask off"
        );
    }

    #[test]
    fn a_wait_line_names_what_is_pending() {
        let config = crate::mp::Configuration::new(2);
        let mut cpu = config.cpu(1);
        cpu.psw = Psw::from_bytes([0x01, 0x0A, 0, 0, 0, 0, 0, 0]);
        cpu.cr[0] = 0xDD84_EE40;
        cpu.interval_timer_pending = true;
        cpu.gpr[14] = 0x8001_03D8;
        cpu.gpr[15] = 0x0001_0300;
        config.signal_emergency(1, 0);
        assert!(config.call(1, 0));
        config.post(0, order::RESTART);
        assert_eq!(
            wait_line(&cpu),
            "wait psw 010A0000 00000000 cr0 DD84EE40; pending in it: interval timer; \
             cpu 0: orders restart; cpu 1: emergency signal from cpu 0, external call from cpu 0; \
             registers 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 \
             00000000 00000000 00000000 00000000 00000000 00000000 800103D8 00010300"
        );
    }
}
