//! The expanded VM assist's complete instructions PTLB, STPT and TCH,
//! on CP's fields as VM/370 R6 with VM/370 CE V1R1.2's updates has
//! them: MICBLOK with MICCREG, MICVPSW and MICEVMA (+X'14'); the VMBLOK
//! at MICVPSW - X'A8'; the machine's ECBLOK at MICCREG; CP's PSA with
//! CPCREG8 (X'3DC'), AVMALIST (X'3E8'), PREFIXB (X'664') and APSTAT2
//! (X'69B').

use ferrite_arch_s370::{
    Cpu, HostClock, ProgramException, Psw, Reset, RunState, S370_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const PROGRAM: u32 = 0x1000;
const MICBLOK: u32 = 0x3000;
const VMBLOK: u32 = 0x3400;
const VMPSW: u32 = VMBLOK + 0xA8;
const ECBLOK: u32 = 0x3800;
/// The CPU timer's TRQBLOK; the machine's channel blocks.
const TRQBLOK: u32 = 0x3900;
const VCHBLOKS: u32 = 0x3A00;
/// The shadow segment table and its page tables; DMKVAT's architecture
/// table (row X'80': PINVBIT X'08', PAGTLEN 32); the VMALIST.
const SHADOW: u32 = 0x5000;
const ARCHTECT: u32 = 0x5800;
const VMALIST: u32 = 0x5A00;
/// An operand of the machine.
const OPERAND: u32 = 0x0800;
/// The real PSW key while the machine runs.
const KEY: u8 = 3;
/// CR6: the VM assist (bit 0) and the CP assist and EVMA (bit 6) on,
/// MICBLOK; bits 1, 2 and 3.
const CR6: u32 = 0x8200_0000 | MICBLOK;
const CR6_PROBLEM: u32 = 0x4000_0000;
const CR6_SHARED: u32 = 0x2000_0000;
const CR6_S360: u32 = 0x1000_0000;
/// MICEVMA: PTLB, STPT, TCH.
const MICEVMA: u32 = MICBLOK + 0x14;
/// VMBLOK fields.
const VMCHSTRT: u32 = VMBLOK + 0x18;
const VMCHTBL: u32 = VMBLOK + 0x38;
const VMDSTAT: u32 = VMBLOK + 0x59;
const VMPSTAT: u32 = VMBLOK + 0x5C;
const VMESTAT: u32 = VMBLOK + 0x5D;
const VMTRCTL: u32 = VMBLOK + 0x5E;
const VMTLEVEL: u32 = VMBLOK + 0x62;
const VMPEND: u32 = VMBLOK + 0x63;
const VMIOINT: u32 = VMBLOK + 0x6A;
const VMCXSTAT: u32 = VMBLOK + 0x199;
/// CP's PSA.
const CPCREG8: u32 = 0x3DC;
const AVMALIST: u32 = 0x3E8;
const APSTAT2: u32 = 0x69B;

const PTLB: [u8; 4] = [0xB2, 0x0D, 0x00, 0x00];
/// STPT OPERAND.
const STPT: [u8; 4] = [0xB2, 0x09, 0x08, 0x00];
/// TCH X'190' and TCH 0(5).
const TCH: [u8; 4] = [0x9F, 0x00, 0x01, 0x90];
const TCH_R5: [u8; 4] = [0x9F, 0x00, 0x50, 0x00];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

fn put(mem: &MainStorage, addr: u32, data: &[u8]) {
    mem.write(u64::from(addr), data).unwrap();
}

fn words(mem: &MainStorage, addr: u32, w: &[u32]) {
    for (i, v) in w.iter().enumerate() {
        put(mem, addr + 4 * i as u32, &v.to_be_bytes());
    }
}

fn word(mem: &MainStorage, addr: u32) -> u32 {
    mem.read_u32(u64::from(addr)).unwrap()
}

fn byte(mem: &MainStorage, addr: u32) -> u8 {
    mem.read_u8(u64::from(addr)).unwrap()
}

fn read(mem: &MainStorage, addr: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(addr), &mut b).unwrap();
    b
}

/// The machine with `program` at X'1000' in its supervisor state: the
/// real PSW in the EC mode and the problem state with key 3, DAT off,
/// cc 2; CR6 as above; the VM assist installed, EVMA unless `installed`
/// is false. CP's blocks: MICEVMA X'46' (PTLB, STPT, TCH); the machine
/// with the EC option, shadow tables (VMSHADT) and VMBADCR0 and VMINVPAG
/// on, its CR0 of 4K pages; three shadow segment-table entries, two with
/// a page table; VMTIO on; channel 0 a selector channel, channel 1 a
/// block multiplexer, the others missing. `setup` changes the CPU or
/// storage first.
fn machine(
    program: &[u8],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    machine_of(64 * 1024, program, installed, setup)
}

/// [`machine`] with `size` bytes of storage, the keys of the first 64K
/// set.
fn machine_of(
    size: u64,
    program: &[u8],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(size);
    for block in (0..64 * 1024).step_by(2048) {
        mem.set_key(block, StorageKey::from_byte(KEY << 4)).unwrap();
    }
    put(&mem, PROGRAM, program);
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    // MICBLOK: MICRSEG, MICCREG, MICVPSW, MICWORK, MICVTMR, MICACF.
    words(
        &mem,
        MICBLOK,
        &[0x4000, ECBLOK, VMPSW, 0x200, 0, 0x4600_0000],
    );
    put(&mem, VMBLOK, &[0; 0x200]);
    put(
        &mem,
        VMPSW,
        &[0x07, 0x58, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
    );
    put(&mem, VMPSTAT, &[0x40]);
    put(&mem, VMESTAT, &[0x80 | 0x20 | 0x01]);
    put(&mem, VMDSTAT, &[0x80 | 0x10 | 0x08]);
    // The channels: offsets 0 and X'10' from VMCHSTRT, the rest X'FFFF'.
    words(&mem, VMCHSTRT, &[VCHBLOKS]);
    put(&mem, VMCHTBL, &[0xFF; 32]);
    put(&mem, VMCHTBL, &[0x00, 0x00, 0x00, 0x10]);
    put(&mem, VCHBLOKS, &[0x00, 0x00, 0, 0, 0, 0, 0x00, 0x80]);
    put(&mem, VCHBLOKS + 0x10, &[0x01, 0x00, 0, 0, 0, 0, 0x00, 0x00]);
    // The ECBLOK: EXTCR0 (4K pages), EXTSHCR1, EXTSHLEN, EXTARCH,
    // EXTCPTMR, EXTCPTRQ.
    put(&mem, ECBLOK, &[0; 0x70]);
    words(&mem, ECBLOK, &[0x0080_0000]);
    words(&mem, ECBLOK + 0x44, &[SHADOW]);
    words(&mem, ECBLOK + 0x48, &[0x0040_0040]);
    put(&mem, ECBLOK + 0x56, &0x80u16.to_be_bytes());
    put(&mem, ECBLOK + 0x60, &0x0000_0100_0000_0000u64.to_be_bytes());
    words(&mem, ECBLOK + 0x68, &[TRQBLOK]);
    put(
        &mem,
        TRQBLOK + 0x20,
        &0x0000_0080_0000_0000u64.to_be_bytes(),
    );
    // The shadow tables and DMKVAT's architecture table.
    words(&mem, SHADOW, &[SHADOW + 0x101, 0, SHADOW + 0x141]);
    put(&mem, SHADOW + 0x100, &[0xEE; 0x80]);
    put(&mem, ARCHTECT + 0x88, &[0x08]);
    put(&mem, ARCHTECT + 0x92, &32u16.to_be_bytes());
    words(&mem, VMALIST + 24, &[ARCHTECT]);
    words(&mem, AVMALIST, &[VMALIST]);
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("vm-assist"));
    if installed {
        cpu.facilities.insert(facility("expanded-vm-assist"));
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[6] = CR6;
    for r in 0..16 {
        cpu.gpr[r] = 0x0101_0101 * r as u32;
    }
    setup(&mut cpu, &mem);
    (cpu, mem)
}

/// Steps the machine once, with EVMA.
fn once(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine(program, true, setup);
    let step = cpu.step(&mem);
    (cpu, mem, step)
}

/// EVMA passes the instruction on: the step is that of the same machine
/// without EVMA, the privileged-operation exception, and leaves the CPU
/// and storage as that does.
fn passes_on(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut with, mem_with) = machine(program, true, &setup);
    let (mut without, mem_without) = machine(program, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert_eq!(with.cr, without.cr);
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

/// The real PSW at the next instruction with `cc`, and the registers as
/// they were.
fn completed(cpu: &Cpu, step: Step, cc: u8) {
    assert_eq!(step, Step::Executed);
    let mut psw = Psw::from_bytes([0x00, KEY << 4 | 0x09, cc << 4, 0, 0, 0, 0x10, 0x04]);
    psw.ilc = 2;
    assert_eq!(cpu.psw, psw);
    for r in 0..16 {
        assert_eq!(cpu.gpr[r], 0x0101_0101 * r as u32, "R{r}");
    }
}

// ---------------------------------------------------------------------
// Where EVMA acts
// ---------------------------------------------------------------------

#[test]
fn evma_needs_the_facility_cr6_and_the_machine_s_supervisor_state() {
    for program in [PTLB, STPT, TCH] {
        passes_on(&program, |cpu, _| cpu.cr[6] &= !0x0200_0000);
        passes_on(&program, |cpu, _| cpu.cr[6] |= CR6_PROBLEM);
        // Its bit in MICEVMA.
        passes_on(&program, |_, mem| {
            let bits = match program[0] {
                0x9F => 0x46 & !0x02,
                _ if program[1] == 0x0D => 0x46 & !0x40,
                _ => 0x46 & !0x04,
            };
            put(mem, MICEVMA, &[bits]);
        });
        // VMPERCM; the real PER mask; CP's monitor class 5.
        passes_on(&program, |_, mem| put(mem, VMESTAT, &[0x80 | 0x40]));
        passes_on(&program, |cpu, _| cpu.psw.system_mask |= 0x40);
        passes_on(&program, |_, mem| words(mem, CPCREG8, &[0x0000_0400]));
    }
    // Without the facility: CP's own path.
    let (mut cpu, mem) = machine(&TCH, false, |_, _| {});
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
}

#[test]
fn other_monitor_classes_and_micevma_bits_do_not_matter() {
    let (cpu, mem, step) = once(&TCH, |_, mem| {
        words(mem, CPCREG8, &[0xFFFF_FBFF]);
        put(mem, MICEVMA, &[0x02]);
    });
    completed(&cpu, step, 0);
    assert_eq!(byte(&mem, VMDSTAT), 0x88);
}

// ---------------------------------------------------------------------
// PTLB
// ---------------------------------------------------------------------

#[test]
fn ptlb_invalidates_the_shadow_tables() {
    let (cpu, mem, step) = once(&PTLB, |_, mem| put(mem, 0x28, &[0xEE; 8]));
    completed(&cpu, step, 2);
    // No interruption: X'28' untouched.
    assert_eq!(read(&mem, 0x28, 8), [0xEE; 8]);
    // ZAPSEGS: every entry invalid, then valid with its pages invalid
    // where it has a table.
    assert_eq!(
        [SHADOW, SHADOW + 4, SHADOW + 8].map(|a| word(&mem, a)),
        [SHADOW + 0x100, 1, SHADOW + 0x140]
    );
    assert_eq!(
        read(&mem, SHADOW + 0x100, 0x61),
        [[0x08; 0x20], [0xEE; 0x20], [0x08; 0x20], [0xEE; 0x20]].concat()[..0x61]
    );
    // VMBADCR0 and VMINVPAG off, VMSHADT kept; CPPTLBR off.
    assert_eq!(byte(&mem, VMESTAT), 0x80);
    assert_eq!(byte(&mem, APSTAT2), 0x00);
    // The other bits of APSTAT2 kept, CPPTLBR off when it was on.
    let (_, mem, _) = once(&PTLB, |_, mem| put(mem, APSTAT2, &[0xFF]));
    assert_eq!(byte(&mem, APSTAT2), 0xFD);
}

#[test]
fn ptlb_takes_cp_s_chkform() {
    // CR0 bits 8-9 B'01' (2K pages) and bit 11 pass; bit 10, bits 12-15
    // and bits 8-9 B'00' or B'11' do not.
    for format in [0x40, 0x90] {
        let (cpu, mem, step) = once(&PTLB, |_, mem| put(mem, ECBLOK + 1, &[format]));
        completed(&cpu, step, 2);
        assert_eq!(byte(&mem, VMESTAT), 0x80);
    }
    for format in [0x00, 0xC0, 0xA0, 0x88, 0x84, 0x82, 0x81] {
        passes_on(&PTLB, |_, mem| put(mem, ECBLOK + 1, &[format]));
    }
}

#[test]
fn ptlb_leaves_all_else_to_cp() {
    // No shadow tables; VMNEWCR0 or VMINVSEG; without the EC option, or
    // CR6 bit 3; CE's STBYPASS VR.
    passes_on(&PTLB, |_, mem| put(mem, VMESTAT, &[0x21]));
    passes_on(&PTLB, |_, mem| put(mem, VMESTAT, &[0x84]));
    passes_on(&PTLB, |_, mem| put(mem, VMESTAT, &[0x82]));
    passes_on(&PTLB, |_, mem| put(mem, VMPSTAT, &[0x00]));
    passes_on(&PTLB, |cpu, _| cpu.cr[6] |= CR6_S360);
    passes_on(&PTLB, |_, mem| put(mem, VMCXSTAT, &[0x04]));
    // At ECBLOK + X'48' not the shadow segment table's lengths but an
    // address, as the VM/SP line's CPs have there.
    passes_on(&PTLB, |_, mem| words(mem, ECBLOK + 0x48, &[0x007F_5000]));
}

// ---------------------------------------------------------------------
// STPT
// ---------------------------------------------------------------------

/// The doubleword at the operand.
fn stored(mem: &MainStorage) -> u64 {
    u64::from_be_bytes(read(mem, OPERAND, 8).try_into().unwrap())
}

/// That `value` is what STPT stored for a CPU timer of `timer`: up to the
/// time the instruction itself takes less.
fn about(value: u64, expected: u64) {
    assert!(
        (expected - 0x1_0000_0000..=expected).contains(&value),
        "{value:#018X} for {expected:#018X}"
    );
}

#[test]
fn stpt_stores_the_real_cpu_timer_where_it_runs_the_machine_s() {
    let (cpu, mem, step) = once(&STPT, |cpu, mem| {
        put(mem, VMTLEVEL, &[0x20]);
        cpu.cpu_timer = 0x0000_0123_4567_8000;
    });
    completed(&cpu, step, 2);
    about(stored(&mem), 0x0000_0123_4567_8000);
}

#[test]
fn stpt_stores_the_machine_s_timer_less_the_part_of_the_interval_not_used() {
    // EXTCPTMR X'100' less (TRQBQUE X'80' less the real timer X'30').
    let (cpu, mem, step) = once(&STPT, |cpu, _| cpu.cpu_timer = 0x0000_0030_0000_0000);
    completed(&cpu, step, 2);
    about(stored(&mem), 0x0000_00B0_0000_0000);
}

#[test]
fn stpt_reads_the_host_clock_first() {
    // The real-time mode: the host's time up to STPT has passed, 10M
    // units of a clock read first at 10M, then at 20M.
    let (_, mem, _) = once(&STPT, |cpu, mem| {
        put(mem, VMTLEVEL, &[0x20]);
        cpu.cpu_timer = 0x0000_0123_4567_8000;
        let reads = std::cell::Cell::new(0u64);
        cpu.host_clock = Some(HostClock::new(move || {
            reads.set(reads.get() + 1);
            10_000_000 * reads.get().min(2)
        }));
    });
    let expected = 0x0000_0123_4567_8000 - 10_000_000;
    assert!(
        (expected - 0x1000..=expected).contains(&stored(&mem)),
        "{:#X}",
        stored(&mem)
    );
}

#[test]
fn stpt_takes_a_negative_real_timer_as_zero() {
    let (_, mem, _) = once(&STPT, |cpu, mem| {
        put(mem, VMTLEVEL, &[0x20]);
        cpu.cpu_timer = 0xFFFF_FF00_0000_0000;
    });
    assert_eq!(stored(&mem), 0);
    let (_, mem, _) = once(&STPT, |cpu, _| cpu.cpu_timer = 0xFFFF_FF00_0000_0000);
    assert_eq!(stored(&mem), 0x0000_0080_0000_0000);
}

#[test]
fn stpt_leaves_its_operand_s_exceptions_to_cp() {
    // Not on a doubleword; store-protected; outside storage.
    passes_on(&[0xB2, 0x09, 0x08, 0x04], |_, _| {});
    passes_on(&STPT, |_, mem| {
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x50))
            .unwrap();
    });
    passes_on(&[0xB2, 0x09, 0x50, 0x00], |cpu, _| cpu.gpr[5] = 0x0002_0000);
}

#[test]
fn stpt_leaves_all_else_to_cp() {
    // A shared system's user (CR6 bit 2); CR6 bit 3; without the EC
    // option; no TRQBLOK for the queue-drop interval.
    passes_on(&STPT, |cpu, _| cpu.cr[6] |= CR6_SHARED);
    passes_on(&STPT, |cpu, _| cpu.cr[6] |= CR6_S360);
    passes_on(&STPT, |_, mem| put(mem, VMPSTAT, &[0x00]));
    passes_on(&STPT, |_, mem| words(mem, ECBLOK + 0x68, &[0]));
}

// ---------------------------------------------------------------------
// TCH
// ---------------------------------------------------------------------

#[test]
fn tch_gives_cc_0_without_an_interruption_pending() {
    // VMIOINT counts only with VMIOPND; VMTIO off, VMDSTAT's other bits
    // kept.
    let (cpu, mem, step) = once(&TCH, |_, mem| put(mem, VMIOINT, &[0x40, 0x00]));
    completed(&cpu, step, 0);
    assert_eq!(byte(&mem, VMDSTAT), 0x88);
}

#[test]
fn tch_gives_cc_1_with_an_interruption_pending_for_the_channel() {
    let (cpu, mem, step) = once(&TCH, |_, mem| {
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0x40, 0x00]);
    });
    completed(&cpu, step, 1);
    assert_eq!(byte(&mem, VMDSTAT), 0x88);
    // Another channel's: cc 0.
    let (cpu, _, step) = once(&TCH, |_, mem| {
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0xBF, 0xFF]);
    });
    completed(&cpu, step, 0);
    // Channel 15's bit, from its VCHADD.
    let (cpu, _, step) = once(&[0x9F, 0x00, 0x0F, 0x00], |_, mem| {
        put(mem, VMCHTBL + 30, &[0x00, 0x20]);
        put(mem, VCHBLOKS + 0x20, &[0x0F, 0x00, 0, 0, 0, 0, 0, 0]);
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0x00, 0x01]);
    });
    completed(&cpu, step, 1);
}

#[test]
fn tch_gives_cc_2_for_a_busy_selector_channel() {
    let (cpu, _, step) = once(&[0x9F, 0x00, 0x00, 0x90], |_, mem| {
        put(mem, VCHBLOKS + 6, &[0x80]);
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0x80, 0x00]);
    });
    completed(&cpu, step, 2);
    // Not busy, or busy but not a selector channel: as for the others.
    let (cpu, _, step) = once(&[0x9F, 0x00, 0x00, 0x90], |_, mem| {
        put(mem, VCHBLOKS + 6, &[0x7F]);
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0x80, 0x00]);
    });
    completed(&cpu, step, 1);
    let (cpu, _, step) = once(&TCH, |_, mem| put(mem, VCHBLOKS + 0x16, &[0x80]));
    completed(&cpu, step, 0);
}

#[test]
fn tch_takes_the_channel_from_b2_and_d2() {
    // The device part does not matter; neither do bits 0-19.
    let (cpu, _, step) = once(&TCH_R5, |cpu, mem| {
        cpu.gpr[5] = 0xFF00_01FF;
        put(mem, VMPEND, &[0x02]);
        put(mem, VMIOINT, &[0x40, 0x00]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 1);
}

#[test]
fn tch_leaves_all_else_to_cp() {
    // No channel (cc 3); CP tracing the machine's I/O; a VCHADD off
    // DMKVIOMK's masks.
    passes_on(&[0x9F, 0x00, 0x02, 0x00], |_, _| {});
    passes_on(&TCH, |_, mem| put(mem, VMTRCTL, &[0x02]));
    for vchadd in [[0x01, 0x80], [0x10, 0x00]] {
        passes_on(&TCH, |_, mem| {
            put(mem, VMPEND, &[0x02]);
            put(mem, VCHBLOKS + 0x10, &vchadd);
        });
    }
}

#[test]
fn tch_on_a_system_360_machine_and_with_other_tracing() {
    let (cpu, _, step) = once(&TCH, |cpu, mem| {
        cpu.cr[6] |= CR6_S360 | CR6_SHARED;
        put(mem, VMTRCTL, &[0xFD]);
    });
    completed(&cpu, step, 0);
}

// ---------------------------------------------------------------------
// LPSW, SSM, STNSM and STOSM in part: CP's prologue, then the exit
// ---------------------------------------------------------------------

/// The VMALIST's DMKDSPCH and DMKDSPB, and its counts of LPSW and of
/// SSM, STNSM and STOSM; CP's program new PSW (EC, key 0, machine checks
/// on); CPCREG0, CPCREG8, CPSTATUS (CPRUN), TIMER; VMSEG, VMTTIME.
const DSPCH: u32 = 0x6000;
const DSPB: u32 = 0x6100;
/// DMKTMR, DMKTMRCC, DMKTMRSP.
const TMR: u32 = 0x6200;
const TMRCC: u32 = 0x6280;
const TMRSP: u32 = 0x6300;
const PROGRAM_NEW: [u8; 8] = [0x00, 0x0C, 0, 0, 0, 0, 0, 0];
const CPCREG0: u32 = 0x3D4;
const CPSTATUS: u32 = 0x348;
const VMRSTAT: u32 = VMBLOK + 0x58;
const VMSEG: u32 = VMBLOK + 0x10;
const VMTTIME: u32 = VMBLOK + 0x80;
const VMTMOUTQ: u32 = VMBLOK + 0x78;
const VMVCR0: u32 = VMBLOK + 0x0C;
const VMPXINT: u32 = VMBLOK + 0x184;
const TRACE: u32 = 0x7000;
/// The real CPU timer and VMTTIME.
const TIMER_NOW: u64 = 0x0000_0123_4567_8000;
const TIMER_CP: u64 = 0x0000_0700_0000_0000;
/// LPSW OPERAND, SSM OPERAND, STNSM OPERAND,X'FB', STOSM OPERAND,X'04'.
const LPSW: [u8; 4] = [0x82, 0x00, 0x08, 0x00];
const SSM: [u8; 4] = [0x80, 0x00, 0x08, 0x00];
const STNSM: [u8; 4] = [0xAC, 0xFB, 0x08, 0x00];
const STOSM: [u8; 4] = [0xAD, 0x04, 0x08, 0x00];

/// The fields of the partial instructions on top of `machine`'s: the
/// machine in the EC mode with the EC option, VMDSTAT with VMDSP, VMRUN
/// and VMINQ, VMEXWAIT on before (CP's prologue sets it, the exit turns
/// it off), the virtual PSW EC with PER on (the VM assist passes LPSW
/// on), the FPRs; MICEVMA X'FE', as CP sets it at level 20.
fn partial(cpu: &mut Cpu, mem: &MainStorage) {
    put(mem, MICEVMA, &[0xFE]);
    put(mem, 0x68, &PROGRAM_NEW);
    words(mem, VMALIST + 8, &[DSPCH]);
    words(mem, VMALIST + 28, &[DSPB]);
    words(mem, VMALIST + 12, &[TMRCC, TMR, TMRSP]);
    words(mem, VMALIST + 36, &[5, 7, 9, 0, 11]);
    words(mem, VMVCR0, &[ECBLOK]);
    words(mem, CPCREG0, &[0x00C0_0060]);
    words(mem, CPCREG8, &[0x0000_8000]);
    put(mem, CPSTATUS, &[0x40]);
    words(mem, 0x50, &[0x1234_5600]);
    words(mem, VMSEG, &[0x0F00_4000]);
    put(mem, VMTTIME, &TIMER_CP.to_be_bytes());
    put(mem, VMESTAT, &[0x08]);
    put(mem, VMDSTAT, &[0x8C]);
    put(mem, VMRSTAT, &[0x09]);
    put(
        mem,
        VMPSW,
        &[0x47, 0x58, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
    );
    words(mem, 0x0C, &[TRACE, TRACE + 0x40, TRACE]);
    cpu.cpu_timer = TIMER_NOW;
    cpu.fpr = [0x1111, 0x2222, 0x3333, 0x4444];
}

/// The exit to `to` (DMKDSPCH or DMKDSPB): the real PSW CP's program new
/// PSW with its address, R11 the VMBLOK, R12 the exit, the others the
/// machine's; CR0, CR1 and CR8 CPCREG0, VMSEG and CPCREG8; the CPU timer
/// VMTTIME, VMTMOUTQ the machine's; CP's prologue's fields; VMEXWAIT off.
fn exits(cpu: &Cpu, mem: &MainStorage, step: Step, to: u32) {
    exits_with(cpu, mem, step, to, &[(12, to)], 0x01);
}

/// As [`exits`], with the registers `regs` set besides R11 (R12 among
/// them) and VMRSTAT `rstat`.
fn exits_with(cpu: &Cpu, mem: &MainStorage, step: Step, to: u32, regs: &[(usize, u32)], rstat: u8) {
    assert_eq!(step, Step::Executed);
    let mut psw = PROGRAM_NEW;
    psw[5..].copy_from_slice(&to.to_be_bytes()[1..]);
    assert_eq!(cpu.psw.to_bytes(), psw);
    for r in 0..16 {
        let want = match regs.iter().find(|&&(n, _)| n == r) {
            Some(&(_, v)) => v,
            None if r == 11 => VMBLOK,
            None => 0x0101_0101 * r as u32,
        };
        assert_eq!(cpu.gpr[r], want, "R{r}");
        assert_eq!(
            word(mem, VMBLOK + 0xB0 + 4 * r as u32),
            0x0101_0101 * r as u32
        );
    }
    assert_eq!(
        [0, 1, 8].map(|r| cpu.cr[r]),
        [0x00C0_0060, 0x0F00_4000, 0x0000_8000]
    );
    assert_eq!(cpu.cr[6], CR6);
    assert!((TIMER_CP - 0x1_0000_0000..=TIMER_CP).contains(&cpu.cpu_timer));
    assert_eq!(read(mem, VMTMOUTQ, 8), TIMER_NOW.to_be_bytes());
    for f in 0..4u32 {
        assert_eq!(
            read(mem, VMBLOK + 0xF0 + 8 * f, 8),
            (0x1111 * u64::from(f + 1)).to_be_bytes()
        );
    }
    assert_eq!((byte(mem, CPSTATUS), word(mem, 0x4C)), (0x48, 0x1234_5600));
    assert_eq!(byte(mem, VMRSTAT), rstat);
    assert_eq!(read(mem, VMBLOK + 0x156, 2), [0x00, 0x04]);
    assert_eq!(read(mem, VMBLOK + 0x98, 4), read(mem, PROGRAM, 4));
    // The privileged-operation interruption's old PSW (the next
    // instruction), ILC and code.
    assert_eq!(
        read(mem, 0x28, 8),
        [0x00, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x04]
    );
    assert_eq!(read(mem, 0x8C, 4), [0x00, 0x04, 0x00, 0x02]);
}

/// A change of `machine`'s storage for a case.
type Extra = fn(&MainStorage);

/// The new PSW at the operand.
fn new_psw(mem: &MainStorage, psw: [u8; 8]) {
    put(mem, OPERAND, &psw);
}

#[test]
fn lpsw_exits_to_dmkdspch_where_nothing_needs_checking() {
    // The same masks, key and mode, only the address: CP's fast path.
    let (cpu, mem, step) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        new_psw(mem, [0x47, 0x58, 0x20, 0x00, 0x00, 0x00, 0x30, 0x00]);
    });
    exits(&cpu, &mem, step, DSPCH);
    assert_eq!(
        read(&mem, VMPSW, 8),
        [0x47, 0x58, 0x20, 0x00, 0x00, 0x00, 0x30, 0x00]
    );
    // EVMA's count of LPSW, not of SSM.
    assert_eq!(read(&mem, VMALIST + 36, 8), [0, 0, 0, 6, 0, 0, 0, 7]);
    assert_eq!(word(&mem, VMALIST + 44), 9);
    // No trace entry without TRAC03.
    assert_eq!((word(&mem, 0x14), word(&mem, TRACE)), (TRACE, 0));
}

#[test]
fn lpsw_exits_to_dmkdspb_where_the_new_psw_must_be_checked() {
    let cases: [(&str, [u8; 8], Extra); 9] = [
        // Bits 32-39 not zero; bit 16; DAT turned off; the wait state.
        ("32-39", [0x47, 0x58, 0x20, 0x00, 0x01, 0, 0x30, 0], |_| {}),
        ("16", [0x47, 0x58, 0xA0, 0x00, 0, 0, 0x30, 0], |_| {}),
        ("dat", [0x43, 0x58, 0x20, 0x00, 0, 0, 0x30, 0], |_| {}),
        ("wait", [0x47, 0x5A, 0x20, 0x00, 0, 0, 0x30, 0], |_| {}),
        // I/O enabled with a pseudo page fault or an I/O interruption
        // pending; external interruptions enabled with one queued.
        ("pgpnd", [0x46, 0x58, 0x20, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMPSW, &[0x44, 0x58]);
            put(m, VMPEND, &[0x08]);
        }),
        ("ioint", [0x46, 0x58, 0x20, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMPSW, &[0x44, 0x58]);
            put(m, VMIOINT, &[0x00, 0x01]);
        }),
        ("pxint", [0x45, 0x58, 0x20, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMPSW, &[0x44, 0x58]);
            words(m, VMPXINT, &[0x5F00]);
        }),
        // CP's fast path: VMINQ off; privileged instructions traced.
        ("vminq", [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMDSTAT, &[0x88]);
        }),
        ("vmtrprv", [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMTRCTL, &[0x04]);
        }),
    ];
    for (name, psw, extra) in cases {
        let (cpu, mem, step) = once(&LPSW, |cpu, mem| {
            partial(cpu, mem);
            extra(mem);
            new_psw(mem, psw);
        });
        assert_eq!(cpu.psw.address, DSPB, "{name}");
        exits(&cpu, &mem, step, DSPB);
        assert_eq!(read(&mem, VMPSW, 8), psw, "{name}");
    }
    // Enabling without anything pending, and branch tracing (VMTRBRIN):
    // as before.
    let (cpu, _, _) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x44, 0x58]);
        put(mem, VMPEND, &[0xF7]);
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(cpu.psw.address, DSPCH);
    let (cpu, _, _) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMTRCTL, &[0x01]);
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(cpu.psw.address, DSPB);
    // Only the I/O and external masks changed, and the other's bit:
    // external enabled with nothing queued but an I/O interruption.
    let (cpu, _, _) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x44, 0x58]);
        put(mem, VMIOINT, &[0x80, 0x00]);
        new_psw(mem, [0x45, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(cpu.psw.address, DSPCH);
}

#[test]
fn lpsw_of_a_bc_psw() {
    // The machine in the BC mode with an interruption pending (MICPEND:
    // the VM assist passes an enabling LPSW on); the new PSW BC too.
    let bc = |psw: [u8; 8], extra: Extra| {
        once(&LPSW, move |cpu, mem| {
            partial(cpu, mem);
            put(mem, VMESTAT, &[0x00]);
            put(mem, VMPSW, &[0x00, 0x50, 0xEE, 0xEE]);
            put(mem, MICBLOK + 0x08, &[0x80]);
            extra(mem);
            new_psw(mem, psw);
        })
    };
    // A mask enabled, nothing it enables pending (VMIOINT's channel 0 not
    // in bits 0-15 of the new word 1, no external interruption enabled):
    // DMKDSPCH.
    let (cpu, mem, step) = bc([0x7E, 0x50, 0, 0, 0x80, 0, 0x30, 0], |m| {
        put(m, VMIOINT, &[0x80, 0x00]);
        words(m, VMPXINT, &[0x5F00]);
    });
    exits(&cpu, &mem, step, DSPCH);
    assert_eq!(read(&mem, VMPSW, 8), [0x7E, 0x50, 0, 0, 0x80, 0, 0x30, 0]);
    // The EC bit or the wait bit changed; VMIOINT meeting word 1 (bits
    // 0-15, the key's bits too); external interruptions enabled with one
    // queued: DMKDSPB.
    let cases: [([u8; 8], Extra); 5] = [
        ([0x01, 0x58, 0, 0, 0, 0, 0x30, 0], |_| {}),
        ([0x01, 0x52, 0, 0, 0, 0, 0x30, 0], |_| {}),
        ([0x80, 0x50, 0, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMIOINT, &[0x80, 0x00])
        }),
        ([0x01, 0x50, 0, 0, 0, 0, 0x30, 0], |m| {
            put(m, VMIOINT, &[0x00, 0x10])
        }),
        ([0x01, 0x50, 0, 0, 0, 0, 0x30, 0], |m| {
            words(m, VMPXINT, &[0x5F00])
        }),
    ];
    for (psw, extra) in cases {
        let (cpu, mem, step) = bc(psw, extra);
        assert_eq!(cpu.psw.address, DSPB, "{psw:02X?}");
        exits(&cpu, &mem, step, DSPB);
    }
}

#[test]
fn the_prologue_updates_vmpsw_and_makes_the_trace_entry() {
    // The EC mode: VMPSW bytes 2-7 from the program old PSW; the trace
    // entry with VMPSW's bytes 0-2 as they were.
    let (_, mem, _) = once(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSTAT, &[0x00]);
        put(mem, MICBLOK + 0x08, &[0x80]);
        put(mem, 0x400, &[0x20]);
        put(mem, OPERAND, &[0x03]);
    });
    assert_eq!(
        read(&mem, VMPSW, 8),
        [0x03, 0x58, 0x20, 0x00, 0x00, 0x00, 0x10, 0x04]
    );
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            0x83,
            0x47,
            0x58,
            0xEE,
            0x00,
            0x04,
            0x00,
            0x02,
            0x00,
            KEY << 4 | 0x09,
            0x20,
            0,
            0,
            0,
            0x10,
            0x04
        ]
    );
    assert_eq!(word(&mem, 0x14), TRACE + 16);
    // The BC mode: byte 4 X'80' (ILC 2) with cc 2, then the address;
    // bytes 2-3 kept. The table's end: back to its start.
    let (_, mem, _) = once(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMESTAT, &[0x00]);
        put(mem, VMPSTAT, &[0x00]);
        put(mem, VMPSW, &[0x00, 0x50, 0xEE, 0xEE]);
        put(mem, MICBLOK + 0x08, &[0x80]);
        put(mem, 0x400, &[0x20]);
        words(mem, 0x14, &[TRACE + 0x30]);
        put(mem, OPERAND, &[0x01]);
    });
    assert_eq!(
        read(&mem, VMPSW, 8),
        [0x01, 0x50, 0xEE, 0xEE, 0xA0, 0x00, 0x10, 0x04]
    );
    assert_eq!((byte(&mem, TRACE + 0x30), word(&mem, 0x14)), (0x83, TRACE));
}

#[test]
fn ssm_exits_by_what_the_mask_changes() {
    // A machine with the EC option: a changed mask, DMKDSPB.
    let (cpu, mem, step) = once(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, OPERAND, &[0x43]);
    });
    exits(&cpu, &mem, step, DSPB);
    assert_eq!(byte(&mem, VMPSW), 0x43);
    assert_eq!(read(&mem, VMALIST + 36, 8), [0, 0, 0, 5, 0, 0, 0, 8]);
    // Unchanged (a bit that must be zero, which the VM assist passes
    // on): DMKDSPCH.
    let (cpu, _, _) = once(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x87]);
        put(mem, OPERAND, &[0x87]);
    });
    assert_eq!(cpu.psw.address, DSPCH);
    // A System/370 machine without the EC option, in the BC mode, an
    // interruption pending (the VM assist passes the enabling on).
    let bc = |mask: u8, extra: Extra| {
        once(&SSM, move |cpu, mem| {
            partial(cpu, mem);
            put(mem, VMESTAT, &[0x00]);
            put(mem, VMPSTAT, &[0x00]);
            put(mem, VMPSW, &[0x00, 0x50]);
            put(mem, MICBLOK + 0x08, &[0x80]);
            words(mem, MICBLOK + 0x04, &[VMVCR0]);
            extra(mem);
            put(mem, OPERAND, &[mask]);
        })
        .0
        .psw
        .address
    };
    // External: with a CR0 bit of 24-26 and one queued.
    assert_eq!(
        bc(0x01, |m| {
            put(m, VMVCR0 + 3, &[0x20]);
            words(m, VMPXINT, &[0x5F00]);
        }),
        DSPB
    );
    assert_eq!(bc(0x01, |m| put(m, VMVCR0 + 3, &[0x1F])), DSPCH);
    assert_eq!(bc(0x01, |m| put(m, VMVCR0 + 3, &[0x20])), DSPCH);
    assert_eq!(bc(0x01, |m| words(m, VMPXINT, &[0x5F00])), DSPCH);
    assert_eq!(
        bc(0x82, |m| {
            put(m, VMVCR0 + 3, &[0xE0]);
            words(m, VMPXINT, &[0x5F00]);
        }),
        DSPCH
    );
    // I/O: the mask meeting VMIOINT's byte 0.
    assert_eq!(bc(0x82, |m| put(m, VMIOINT, &[0x02, 0x00])), DSPB);
    assert_eq!(bc(0x82, |m| put(m, VMIOINT, &[0x7D, 0xFF])), DSPCH);
}

#[test]
fn stnsm_and_stosm_store_the_old_mask_then_exit() {
    // STNSM turning DAT off (the VM assist passes it on): the old mask at
    // the operand, the new in VMPSW, DMKDSPB.
    let (cpu, mem, step) = once(&STNSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x07]);
        put(mem, OPERAND, &[0xEE]);
    });
    exits(&cpu, &mem, step, DSPB);
    assert_eq!((byte(&mem, OPERAND), byte(&mem, VMPSW)), (0x07, 0x03));
    assert_eq!(read(&mem, VMALIST + 36, 8), [0, 0, 0, 5, 0, 0, 0, 8]);
    // STOSM turning DAT on.
    let (cpu, mem, _) = once(&STOSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x03]);
    });
    assert_eq!(cpu.psw.address, DSPB);
    assert_eq!((byte(&mem, OPERAND), byte(&mem, VMPSW)), (0x03, 0x07));
}

#[test]
fn the_partial_instructions_leave_all_else_to_cp() {
    // The operand: LPSW's not on a doubleword (its access exceptions are
    // the VM assist's, which fetches it first); STNSM's store-protected.
    let lpsw_pass = |program: &[u8], extra: fn(&mut Cpu, &MainStorage)| {
        passes_on(program, move |cpu, mem| {
            partial(cpu, mem);
            new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
            extra(cpu, mem);
        })
    };
    lpsw_pass(&[0x82, 0x00, 0x08, 0x04], |_, _| {});
    passes_on(&STNSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, VMPSW, &[0x07]);
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x50))
            .unwrap();
    });
    // Their MICEVMA bits, CP's monitor class 5.
    lpsw_pass(&LPSW, |_, mem| put(mem, MICEVMA, &[0x7F]));
    lpsw_pass(&LPSW, |_, mem| words(mem, CPCREG8, &[0x0000_0400]));
    passes_on(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, MICEVMA, &[0xF7]);
        put(mem, OPERAND, &[0x43]);
    });
    // SSM with the machine's CR0 bit 1 (SSM suppression).
    passes_on(&SSM, |cpu, mem| {
        partial(cpu, mem);
        put(mem, ECBLOK, &[0x40]);
        put(mem, OPERAND, &[0x43]);
    });
    // STNSM and STOSM for a shared system's user, or a System/370
    // machine without the EC option.
    for cr6 in [CR6_SHARED, CR6_S360] {
        passes_on(&STNSM, move |cpu, mem| {
            partial(cpu, mem);
            put(mem, VMPSW, &[0x07]);
            cpu.cr[6] |= cr6;
        });
    }
    // CP's program new PSW not one to load: as without EVMA.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        partial(cpu, mem);
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
        put(mem, 0x68, &[0x00, 0x0C, 0, 0, 0x01, 0, 0, 0]);
    };
    let (mut with, mem_with) = machine(&LPSW, true, setup);
    let (mut without, mem_without) = machine(&LPSW, false, setup);
    assert_eq!(with.step(&mem_with), without.step(&mem_without));
    assert_eq!((with.psw, with.gpr), (without.psw, without.gpr));
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

/// CP's program new PSW with bit 16 one can be loaded only with dual
/// address space (GA22-7000-10, p. 6-9): without it the exit is not taken,
/// and the CPU does as without EVMA.
#[test]
fn an_exit_with_psw_bit_16_needs_dual_address_space() {
    let das = facility("dual-address-space");
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        partial(cpu, mem);
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
        put(mem, 0x68, &[0x00, 0x0C, 0x80, 0, 0, 0, 0x20, 0]);
    };
    let (mut cpu, mem) = machine(&LPSW, true, setup);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert!(cpu.psw.space_control);
    assert_eq!(cpu.psw.address, DSPCH);
    let (mut with, mem_with) = machine(&LPSW, true, setup);
    let (mut without, mem_without) = machine(&LPSW, false, setup);
    with.facilities.remove(das);
    without.facilities.remove(das);
    assert_eq!(with.step(&mem_with), without.step(&mem_without));
    assert_eq!((with.psw, with.gpr), (without.psw, without.gpr));
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

#[test]
fn lpsw_and_ssm_on_a_system_360_machine() {
    // CR6 bit 3: LPSW and SSM are EVMA's still.
    let (cpu, _, _) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        cpu.cr[6] |= CR6_S360 | CR6_SHARED;
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(cpu.psw.address, DSPCH);
}

#[test]
fn the_vm_assist_s_own_exceptions_stay() {
    // LPSW's operand fetch-protected: the VM assist ends it with the
    // protection exception, which EVMA does not take over.
    let (cpu, _, step) = once(&LPSW, |cpu, mem| {
        partial(cpu, mem);
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x58))
            .unwrap();
    });
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert_ne!(cpu.psw.address, DSPCH);
}

#[test]
fn evma_fetches_no_operand_where_it_does_not_act() {
    // The virtual problem state: neither assist acts, and the operand is
    // not referenced.
    let (mut cpu, mem) = machine(&LPSW, true, |cpu, mem| {
        partial(cpu, mem);
        cpu.cr[6] |= CR6_PROBLEM;
        new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
    });
    mem.set_key(u64::from(OPERAND), StorageKey::from_byte(KEY << 4))
        .unwrap();
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
    assert_eq!(mem.key(u64::from(OPERAND)).unwrap().to_byte(), KEY << 4);
}

#[test]
fn the_partial_instructions_read_the_host_clock_first() {
    // VMTMOUTQ the CPU timer less the host's time up to the instruction.
    for program in [LPSW, SPT, SIO] {
        let (_, mem, _) = once(&program, |cpu, mem| {
            partial(cpu, mem);
            new_psw(mem, [0x47, 0x58, 0x20, 0, 0, 0, 0x30, 0]);
            let reads = std::cell::Cell::new(0u64);
            cpu.host_clock = Some(HostClock::new(move || {
                reads.set(reads.get() + 1);
                10_000_000 * reads.get().min(2)
            }));
        });
        let timer = u64::from_be_bytes(read(&mem, VMTMOUTQ, 8).try_into().unwrap());
        let expected = TIMER_NOW - 10_000_000;
        assert!(
            (expected - 0x1000..=expected).contains(&timer),
            "{timer:#X}"
        );
    }
}

// ---------------------------------------------------------------------
// SCKC and SPT in part: to DMKTMRCC and DMKTMRSP
// ---------------------------------------------------------------------

/// SCKC OPERAND, SPT OPERAND.
const SCKC: [u8; 4] = [0xB2, 0x06, 0x08, 0x00];
const SPT: [u8; 4] = [0xB2, 0x08, 0x08, 0x00];

#[test]
fn sckc_and_spt_exit_to_dmktmr() {
    // R2 the operand's real address, R8 VMECEXT, R12 DMKTMR; VMEXWAIT
    // on, CP's TMREXIT turns it off; EVMA's count of SCKC (+44) or SPT
    // (+52).
    for (program, to, count) in [(SCKC, TMRCC, 44), (SPT, TMRSP, 52)] {
        let (cpu, mem, step) = once(&program, partial);
        let regs = [(2, OPERAND), (8, ECBLOK), (12, TMR)];
        exits_with(&cpu, &mem, step, to, &regs, 0x09);
        let counts: Vec<u32> = [36, 40, 44, 52]
            .iter()
            .map(|&o| word(&mem, VMALIST + o))
            .collect();
        let want: Vec<u32> = [(36, 5), (40, 7), (44, 9), (52, 11)]
            .iter()
            .map(|&(o, n)| if o == count { n + 1 } else { n })
            .collect();
        assert_eq!(counts, want);
        assert_eq!(read(&mem, VMBLOK + 0x98, 4), program);
        // A shared system's user too: SCKC and SPT only fetch.
        let (cpu, _, _) = once(&program, |cpu, mem| {
            partial(cpu, mem);
            cpu.cr[6] |= CR6_SHARED;
        });
        assert_eq!(cpu.psw.address, to);
    }
}

#[test]
fn sckc_and_spt_translate_their_operand() {
    // DAT on (4K pages, 64K segments): the machine's page 0 at the real
    // X'8000', page 1 (the program) at X'1000'; R2 the real address.
    let (cpu, _, step) = once(&SPT, |cpu, mem| {
        partial(cpu, mem);
        words(mem, 0x4000, &[0xF000_4100]);
        put(mem, 0x4100, &[0x00, 0x80, 0x00, 0x10]);
        for p in 2..16u32 {
            put(mem, 0x4100 + 2 * p, &[0x00, 0x08]);
        }
        cpu.cr[0] = 0x0080_0000;
        cpu.cr[1] = 0x0000_4000;
        cpu.psw.system_mask |= 0x04;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.address, cpu.gpr[2]), (TMRSP, 0x8800));
}

#[test]
fn sckc_and_spt_leave_an_operand_above_16m_to_cp() {
    // DAT on, the machine's page 0 in a frame 16M up (extended real
    // addressing, 64M of storage): R2 cannot give CP the operand's real
    // address. The step and the storage as without EVMA.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        partial(cpu, mem);
        words(mem, 0x4000, &[0xF000_4100]);
        put(mem, 0x4100, &[0x00, 0x82, 0x00, 0x10]);
        for p in 2..16u32 {
            put(mem, 0x4100 + 2 * p, &[0x00, 0x08]);
        }
        cpu.cr[0] = 0x0080_0000;
        cpu.cr[1] = 0x0000_4000;
        cpu.psw.system_mask |= 0x04;
    };
    for program in [SCKC, SPT] {
        let (mut with, mem_with) = machine_of(64 << 20, &program, true, setup);
        let (mut without, mem_without) = machine_of(64 << 20, &program, false, setup);
        let step = with.step(&mem_with);
        assert_eq!(step, without.step(&mem_without));
        assert_eq!(
            step,
            Step::ProgramInterruption(ProgramException::PrivilegedOperation)
        );
        assert_eq!((with.psw, with.gpr), (without.psw, without.gpr));
        assert_eq!(
            read(&mem_with, 0, 64 * 1024),
            read(&mem_without, 0, 64 * 1024)
        );
    }
}

#[test]
fn sckc_and_spt_leave_all_else_to_cp() {
    // The operand: not on a doubleword, fetch-protected, outside storage.
    passes_on(&[0xB2, 0x06, 0x08, 0x04], partial);
    passes_on(&SPT, |cpu, mem| {
        partial(cpu, mem);
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x58))
            .unwrap();
    });
    passes_on(&[0xB2, 0x08, 0x50, 0x00], |cpu, mem| {
        partial(cpu, mem);
        cpu.gpr[5] = 0x0002_0000;
    });
    // A store-protected block is no exception for a fetch.
    let (cpu, _, _) = once(&SPT, |cpu, mem| {
        partial(cpu, mem);
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x50))
            .unwrap();
    });
    assert_eq!(cpu.psw.address, TMRSP);
    // Their MICEVMA bit; a System/370 machine without the EC option;
    // CP's monitor class 5.
    passes_on(&SCKC, |cpu, mem| {
        partial(cpu, mem);
        put(mem, MICEVMA, &[0xDE]);
    });
    passes_on(&SCKC, |cpu, mem| {
        partial(cpu, mem);
        cpu.cr[6] |= CR6_S360;
    });
    passes_on(&SPT, |cpu, mem| {
        partial(cpu, mem);
        words(mem, CPCREG8, &[0x0000_0400]);
    });
}

// ---------------------------------------------------------------------
// SIO and SIOF in part: to DMKVSIVS with a free path, else DMKVSIEX
// ---------------------------------------------------------------------

/// DMKVSIVS, DMKVSIEX; the device X'190': channel 1's VCHBLOK, its
/// control unit 9's VCUBLOK, the device's VDEVBLOK.
const VSIVS: u32 = 0x6400;
const VSIEX: u32 = 0x6480;
const VCH1: u32 = VCHBLOKS + 0x10;
const VCU9: u32 = 0x3B10;
const VDEV0: u32 = 0x3C40;
/// SIO X'190', SIOF X'190', SIO X'290'(5).
const SIO: [u8; 4] = [0x9C, 0x00, 0x01, 0x90];
const SIOF: [u8; 4] = [0x9C, 0x01, 0x01, 0x90];
const SIO_R5: [u8; 4] = [0x9C, 0x00, 0x52, 0x90];

/// The device X'190' on a free path: channel 1 (a block multiplexer),
/// control unit 9, device 0, nothing busy or pending; VMTIO on.
fn device(cpu: &mut Cpu, mem: &MainStorage) {
    partial(cpu, mem);
    words(mem, VMALIST, &[VSIVS, VSIEX]);
    words(mem, VMBLOK + 0x1C, &[0x3B00, 0x3C00]);
    put(mem, VCH1 + 8, &[0xFF; 32]);
    put(mem, VCH1 + 8 + 0x12, &[0x00, 0x10]);
    put(mem, VCU9, &[0; 8]);
    put(mem, VCU9 + 8, &[0xFF; 32]);
    put(mem, VCU9 + 8, &[0x00, 0x40]);
    put(mem, VDEV0, &[0; 0x40]);
    put(mem, VMDSTAT, &[0x9C]);
}

#[test]
fn sio_exits_to_dmkvsivs_on_a_free_path() {
    // R3 the subchannel's block (the VDEVBLOK here), R4 zero, R6-R8 the
    // blocks, R12 DMKVSIEX, R13 the address; VMPSW's cc cleared in both
    // positions, VMTIO off, VMEXWAIT on; EVMA's count at +32.
    for program in [SIO, SIOF] {
        let (cpu, mem, step) = once(&program, device);
        let regs = [
            (3, VDEV0),
            (4, 0),
            (6, VCH1),
            (7, VCU9),
            (8, VDEV0),
            (12, VSIEX),
            (13, 0x190),
        ];
        exits_with(&cpu, &mem, step, VSIVS, &regs, 0x09);
        assert_eq!(read(&mem, VMPSW + 2, 3), [0x00, 0x00, 0x00]);
        assert_eq!(byte(&mem, VMDSTAT), 0x8C);
        assert_eq!(word(&mem, VMALIST + 32), 1);
    }
    // The BC mode: byte 4 (the ILC, cc and program mask) and byte 2
    // (the interruption code's) ANDed with X'CF'.
    let (_, mem, _) = once(&SIO, |cpu, mem| {
        device(cpu, mem);
        put(mem, VMESTAT, &[0x00]);
    });
    assert_eq!(read(&mem, VMPSW + 2, 3), [0xCE, 0xEE, 0x80]);
}

#[test]
fn sio_s_subchannel_is_the_channel_s_or_the_control_unit_s() {
    let r3 = |extra: Extra| {
        once(&SIO, move |cpu, mem| {
            device(cpu, mem);
            extra(mem);
        })
        .0
        .gpr[3]
    };
    assert_eq!(r3(|m| put(m, VCH1 + 7, &[0x80])), VCH1);
    assert_eq!(r3(|m| put(m, VCU9 + 7, &[0x80])), VCU9);
    assert_eq!(r3(|m| put(m, VCU9 + 7, &[0x40])), VCU9);
    assert_eq!(r3(|m| put(m, VCU9 + 7, &[0x3F])), VDEV0);
}

#[test]
fn sio_finds_the_device_by_its_number() {
    // Device 1 of control unit 9; B2 zero, R0 not taken.
    let (cpu, _, _) = once(&[0x9C, 0x00, 0x01, 0x91], |cpu, mem| {
        device(cpu, mem);
        put(mem, VCU9 + 8 + 2, &[0x00, 0x80]);
        put(mem, 0x3C80, &[0; 0x40]);
        cpu.gpr[0] = 0x0000_1234;
    });
    assert_eq!(
        (cpu.psw.address, cpu.gpr[8], cpu.gpr[13]),
        (VSIVS, 0x3C80, 0x191)
    );
    // No channel 2: CP's, though what lies before channel 0's block would
    // lead to a device.
    let (cpu, _, _) = once(&[0x9C, 0x00, 0x02, 0x90], |cpu, mem| {
        device(cpu, mem);
        put(mem, VCH1 + 9, &[0x00, 0x10]);
    });
    assert_eq!(cpu.psw.address, VSIEX);
}

#[test]
fn sio_takes_the_low_halfword_of_r_b2() {
    // X'290' + X'FF00' as a signed halfword: X'190'; R13 the 32-bit sum.
    let (cpu, _, _) = once(&SIO_R5, |cpu, mem| {
        device(cpu, mem);
        cpu.gpr[5] = 0x7FFF_FF00;
    });
    assert_eq!((cpu.psw.address, cpu.gpr[13]), (VSIVS, 0x190));
}

#[test]
fn sio_exits_to_dmkvsiex_without_a_free_path() {
    // The subchannel busy or with CE pending; the control unit busy or
    // with CUE pending; the device busy, an interruption pending for it,
    // virtual reserve/release; a channel, control unit or device missing,
    // the device being detached.
    let cases: [Extra; 12] = [
        |m| put(m, VDEV0 + 6, &[0x80]),
        |m| put(m, VDEV0 + 6, &[0x40]),
        |m| {
            put(m, VCH1 + 7, &[0x80]);
            put(m, VCH1 + 6, &[0x80]);
        },
        |m| put(m, VCU9 + 6, &[0x20]),
        |m| put(m, VCU9 + 4, &[0x20]),
        |m| put(m, VDEV0 + 6, &[0x20]),
        |m| put(m, VDEV0 + 2, &[0x00, 0x01]),
        |m| put(m, VDEV0 + 0x38, &[0x80]),
        |m| put(m, VMCHTBL + 2, &[0xFF, 0xFF]),
        |m| put(m, VCH1 + 8 + 0x12, &[0xFF, 0xFF]),
        |m| put(m, VCU9 + 8, &[0xFF, 0xFF]),
        |m| put(m, VDEV0 + 7, &[0x04]),
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        let (cpu, mem, step) = once(&SIO, move |cpu, mem| {
            device(cpu, mem);
            extra(mem);
        });
        assert_eq!(cpu.psw.address, VSIEX, "case {i}");
        exits_with(&cpu, &mem, step, VSIEX, &[(12, VSIEX)], 0x09);
        // Only the prologue: VMTIO still on, VMPSW from the program old
        // PSW.
        assert_eq!(byte(&mem, VMDSTAT), 0x9C, "case {i}");
        assert_eq!(byte(&mem, VMPSW + 2), 0x20, "case {i}");
        assert_eq!(word(&mem, VMALIST + 32), 1);
    }
    // Other bits do not matter.
    let (cpu, _, _) = once(&SIO, |cpu, mem| {
        device(cpu, mem);
        put(mem, VDEV0 + 6, &[0x1F]);
        put(mem, VCU9 + 6, &[0xDF]);
        put(mem, VCU9 + 4, &[0xDF]);
        put(mem, VDEV0 + 0x38, &[0x7F]);
        put(mem, VDEV0 + 7, &[0xFB]);
    });
    assert_eq!(cpu.psw.address, VSIVS);
}

#[test]
fn sio_leaves_all_else_to_cp() {
    // Its MICEVMA bit; CP's monitor class 5; VMPERCM.
    passes_on(&SIO, |cpu, mem| {
        device(cpu, mem);
        put(mem, MICEVMA, &[0xEE]);
    });
    passes_on(&SIO, |cpu, mem| {
        device(cpu, mem);
        words(mem, CPCREG8, &[0x0000_0400]);
    });
    passes_on(&SIO, |cpu, mem| {
        device(cpu, mem);
        put(mem, VMESTAT, &[0x48]);
    });
    // TRACE SIO, a System/370 machine, a shared system's user: EVMA's
    // still (CP's VSIO traces).
    let (cpu, _, _) = once(&SIO, |cpu, mem| {
        device(cpu, mem);
        put(mem, VMTRCTL, &[0x02]);
        cpu.cr[6] |= CR6_S360 | CR6_SHARED;
    });
    assert_eq!(cpu.psw.address, VSIVS);
}
