//! The counters of the feature `stats` for FIX PAGE's complete form
//! (GA22-7079-1, pp. 6-8): it assisted, an access exception ended it,
//! or its plan gave up, by the reason. A test binary of its own, so
//! that no other test counts at the same time; one test, which steps
//! FIX PAGE once for each case.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, S370_FACILITIES};
use ferrite_mem::MainStorage;

const MAPL: u32 = 0x6000;
const PFAL: u32 = 0x7000;
const PFT: u32 = 0x8000;
const CNTRS: u32 = 0x9000;
const ASVT: u32 = 0xA000;
/// The PFTE of the frame at GR0 X'3000'.
const PFTE: u32 = PFT + 0x30;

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

/// FIX PAGE X'070'(6),X'0A4'(0) at X'1000', in the EC mode and the
/// supervisor state, with `mvs-assists` installed. The MAPL at X'6000'
/// (X'A4', p. 2) has MPLLCSA X'8700', MPLLPRIV X'1000', MPLPFTP X'8000',
/// MPLMAXFX X'0100', MPLCNTRS X'9000' and MPLPFAL X'7000'; the private
/// page at GR1 X'123000', the last of its group (GR2), has its frame at
/// GR0 X'3000' already fixed once, so that it assists: the fix count
/// becomes 2, GR15 zero, on to the next instruction. `setup` changes
/// that. Steps it once.
fn step(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    // The program new PSW, for the access exception.
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    word(&mem, 0xA4, MAPL);
    put(&mem, MAPL + 0x20, &[0x87, 0x00, 0x10, 0x00]);
    word(&mem, MAPL + 0x24, PFT);
    put(&mem, MAPL + 0x2A, &[0x01, 0x00]);
    word(&mem, MAPL + 0x2C, CNTRS);
    word(&mem, MAPL + 0x34, PFAL);
    put(&mem, PFTE + 8, &[0x00, 0x01]);
    put(&mem, CNTRS + 6, &[0x00, 0x10, 0, 0, 0x00, 0x05]);
    put(&mem, 0x1000, &[0xE5, 0x02, 0x60, 0x70, 0x00, 0xA4]);

    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[0] = 0x3000;
    cpu.gpr[1] = 0x0012_3000;
    cpu.gpr[2] = 0x0012_3000;
    setup(&mut cpu, &mem);
    cpu.step(&mem);
    (cpu, mem)
}

/// What FIX PAGE did, counted once for each case, and the counts add up
/// to the instructions executed.
#[test]
fn what_fix_page_did_is_counted() {
    // It assists: on to the next instruction with the fix count raised.
    let (cpu, mem) = step(|_, _| {});
    assert_eq!((cpu.psw.address, cpu.gpr[15]), (0x1006, 0));
    assert_eq!(mem.read_u16(u64::from(PFTE + 8)).unwrap(), 2);
    // It gives up, and branches to MPLPFAL (p. 6), for each reason.
    let cases: [&Setup; 4] = [
        // The page a common one (MPLLCSA X'0100'), its frame not fixed
        // and not preferred: the branch to MPLPFAL.
        &|_, mem| {
            put(mem, MAPL + 0x20, &[0x01, 0x00]);
            put(mem, PFTE + 8, &[0x00, 0x00]);
        },
        // The fix count at X'FFFF'.
        &|_, mem| put(mem, PFTE + 8, &[0xFF, 0xFF]),
        // The frame's first fix with the system's count at X'FFFF'.
        &|_, mem| {
            put(mem, PFTE + 8, &[0x00, 0x00]);
            put(mem, CNTRS + 6, &[0xFF, 0xFF]);
        },
        // The dual-address-space form: ASN 0's ASVT entry free.
        &|cpu, mem| {
            for id in ["dual-address-space", "mvs-assists-3033x"] {
                cpu.facilities.insert(facility(id));
            }
            word(mem, MAPL + 0x24, 0x8000_0000 | PFT);
            word(mem, MAPL + 0x40, ASVT);
            word(mem, ASVT, 0x8000_0000);
        },
    ];
    for (i, setup) in cases.iter().enumerate() {
        let (cpu, _) = step(setup);
        assert_eq!((cpu.psw.address, cpu.gpr[14]), (PFAL, 0x1006), "case {i}");
    }
    // The MAPL outside storage: an addressing exception.
    let (_, mem) = step(|_, mem| word(mem, 0xA4, 0x0001_0000));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);

    let report = ferrite_arch_s370::stats::report();
    for (key, n) in [
        ("E502 assisted", 1),
        ("E502 access exception", 1),
        ("E502 gave up: to MPLPFAL", 1),
        ("E502 gave up: count full", 2),
        ("E502 gave up: ASVT free", 1),
        ("E502 gave up: other", 0),
    ] {
        assert_eq!(count(&report, key), n, "{key}\n{report}");
    }
    let all: u64 = report
        .lines()
        .filter(|l| l.starts_with("E502 "))
        .map(|l| l.split_whitespace().last().unwrap().parse::<u64>().unwrap())
        .sum();
    assert_eq!(all, 6, "{report}");
    assert_eq!(count(&report, "executed E502"), all, "{report}");
}
