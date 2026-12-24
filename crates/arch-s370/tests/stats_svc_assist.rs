//! The counters of the feature `stats` for SVC ASSIST's complete form
//! (GA22-7079-1, pp. 8-9): it assisted, an access exception ended it,
//! or its plan gave up, by the reason. A test binary of its own, so
//! that no other test counts at the same time; one test, which steps
//! SVC ASSIST once for each case.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, S370_FACILITIES};
use ferrite_mem::MainStorage;

const MAPL: u32 = 0x3000;
const SVC_TABLE: u32 = 0x4000;
const ESVC6: u32 = 0x5600;
const RSVC6: u32 = 0x5604;
const ASCB: u32 = 0x8000;
const TCB: u32 = 0x8100;
const RB: u32 = 0x8400;
/// SVC 13's entry in the SVC table.
const ENTRY: u32 = SVC_TABLE + 8 * 13;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

fn put(mem: &MainStorage, at: u32, bytes: &[u8]) {
    mem.write(u64::from(at), bytes).unwrap();
}

fn word(mem: &MainStorage, at: u32, w: u32) {
    put(mem, at, &w.to_be_bytes());
}

/// The count of the line that begins with `key` in a report.
fn count(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

/// A change of the CPU and storage before the step.
type Setup = dyn Fn(&mut Cpu, &MainStorage);

/// SVC ASSIST X'224'(0),X'21C'(0) at X'1100' after SVC 13, in the EC
/// mode and the supervisor state, with `mvs-assists` installed: SVC 13
/// of type 6, assistable, needing no locks, so that every condition of
/// p. 8 is met; `setup` changes that. Steps it once.
fn step(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    // The program new PSW, for the access exception.
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    // The SVC old PSW: EC, enabled for I/O and external interruptions,
    // after the SVC at X'1000'; the ILC and SVC 13.
    put(&mem, 0x20, &[0x03, 0x08, 0, 0, 0, 0, 0x10, 0x02]);
    put(&mem, 0x89, &[0x02, 0x00, 0x0D]);
    // The MAPL at X'A4' (p. 2): the SVC table, MPLESVC6 and MPLRSVC6.
    word(&mem, 0xA4, MAPL);
    word(&mem, MAPL, SVC_TABLE);
    word(&mem, MAPL + 0x18, ESVC6);
    word(&mem, MAPL + 0x1C, RSVC6);
    // SVC 13: its routine, type 6 and SVCASF, no locks.
    put(
        &mem,
        ENTRY,
        &[0x00, 0x00, 0x54, 0x00, 0x21, 0x00, 0x00, 0x00],
    );
    // PSATOLD, PSAAOLD; TCBRBP.
    word(&mem, 0x21C, TCB);
    word(&mem, 0x224, ASCB);
    word(&mem, TCB, RB);
    put(&mem, 0x1100, &[0xE5, 0x03, 0x02, 0x24, 0x02, 0x1C]);

    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
    setup(&mut cpu, &mem);
    cpu.step(&mem);
    (cpu, mem)
}

/// What SVC ASSIST did, counted once for each case, and the counts add
/// up to the instructions executed.
#[test]
fn what_svc_assist_did_is_counted() {
    // Every condition met: it assists and branches to MPLESVC6.
    let (cpu, _) = step(|_, _| {});
    assert_eq!(cpu.psw.address, ESVC6);
    assert_eq!((cpu.gpr[4], cpu.gpr[5], cpu.gpr[7]), (TCB, RB, ASCB));
    // A condition of p. 8 not met: it completes with nothing else done;
    // the last case meets them all again.
    let cases: [&Setup; 13] = [
        // The SVC old PSW in the BC mode: not settled.
        &|_, mem| put(mem, 0x21, &[0x00]),
        // Only the I/O mask one: not enabled.
        &|_, mem| put(mem, 0x20, &[0x02]),
        // MVS/SP's word at X'49C' not zero: no task dispatched.
        &|_, mem| word(mem, 0x49C, 0x8000_0000),
        // PSAHLHI not zero: locks held.
        &|_, mem| word(mem, 0x2F8, 1),
        // SVC screening active (TCB+X'CB' bit X'08').
        &|_, mem| put(mem, TCB + 0xCB, &[0x08]),
        // SVCASF zero: not assistable.
        &|_, mem| put(mem, ENTRY + 4, &[0x20]),
        // Type 6 needing the local lock.
        &|_, mem| put(mem, ENTRY + 6, &[0x80]),
        // Type 1 needing more than the local lock.
        &|_, mem| put(mem, ENTRY + 4, &[0x01, 0x00, 0xC0]),
        // Type 1 and the local lock held.
        &|_, mem| {
            put(mem, ENTRY + 4, &[0x01]);
            word(mem, ASCB + 0x80, 0x40);
        },
        // Types 2-4 and the SVRB pool empty.
        &|_, mem| put(mem, ENTRY + 4, &[0xC1]),
        // The dual-address-space form: the spaces differ.
        &|cpu, mem| {
            das(cpu, mem);
            cpu.cr[3] = 2;
        },
        // The dual-address-space form: the secondary-space mode.
        &|cpu, mem| {
            das(cpu, mem);
            put(mem, 0x22, &[0x80]);
        },
        // The dual-address-space form with the spaces the same and the
        // primary-space mode: it assists.
        &das,
    ];
    for (i, setup) in cases.iter().enumerate() {
        let (cpu, _) = step(setup);
        let to = if i == 12 { ESVC6 } else { 0x1106 };
        assert_eq!(cpu.psw.address, to, "case {i}");
    }
    // The MAPL outside storage: an addressing exception.
    let (_, mem) = step(|_, mem| word(mem, 0xA4, 0x0001_0000));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);

    let report = ferrite_arch_s370::stats::report();
    for (key, n) in [
        ("E503 assisted", 2),
        ("E503 lock or pool changed", 0),
        ("E503 access exception", 1),
        ("E503 gave up: inaccessible", 0),
        ("E503 gave up: not settled", 1),
        ("E503 gave up: spaces differ", 1),
        ("E503 gave up: secondary", 1),
        ("E503 gave up: not enabled", 1),
        ("E503 gave up: no task", 1),
        ("E503 gave up: locks held", 1),
        ("E503 gave up: screening", 1),
        ("E503 gave up: not assistable", 1),
        ("E503 gave up: type 1 locks", 1),
        ("E503 gave up: local lock", 1),
        ("E503 gave up: type 6 locks", 1),
        ("E503 gave up: pool empty", 1),
    ] {
        assert_eq!(count(&report, key), n, "{key}\n{report}");
    }
    let all: u64 = report
        .lines()
        .filter(|l| l.starts_with("E503 "))
        .map(|l| l.split_whitespace().last().unwrap().parse::<u64>().unwrap())
        .sum();
    assert_eq!(all, 15, "{report}");
    assert_eq!(count(&report, "executed E503"), all, "{report}");
}

/// The dual-address-space form (p. 8): `mvs-assists-3033x` installed,
/// MPLSVCTA bit 0 one, and the primary, the secondary and the last
/// dispatched space all ASN 1.
fn das(cpu: &mut Cpu, mem: &MainStorage) {
    for id in ["dual-address-space", "mvs-assists-3033x"] {
        cpu.facilities.insert(facility(id));
    }
    word(mem, MAPL, 0x8000_0000 | SVC_TABLE);
    word(mem, ASCB + 0x24, 0x0001_0000);
    cpu.cr[3] = 1;
    cpu.cr[4] = 1;
}
