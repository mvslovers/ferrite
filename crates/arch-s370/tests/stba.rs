//! The shadow-table-bypass assist (GA22-7074-0, pp. 31-41, D123): IPTE,
//! LCTL, LRA, PTLB, STNSM, STOSM, TPROT and the page-fault reflection,
//! each with its own path and the paths it leaves to CP or to the VM
//! assist.
//!
//! The machine is a V=R virtual machine as CP runs it with SET STBYPASS
//! VR: its real storage is the real storage at the same addresses, but
//! its page 0, which is at real X'8000'. With its DAT on, the real CR0 and
//! CR1 are its own (its segment table at X'5000', the page table at
//! X'5100', page 0 mapped by CP to X'8000', page 5 invalid); with its DAT
//! off, CP's tables of its real storage (MICRSEG, X'4000' and X'4100').
//! CR6 has bit 0 on and bit 5 off; MICACF's second byte is X'FB'.

use ferrite_arch_s370::compare::{Action, Compare, Reference, Referenced, Space};
use ferrite_arch_s370::stepped::NotExecuted;
use ferrite_arch_s370::{
    Cpu, ProgramException, Psw, RateControl, Reset, RunState, S370_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const PROGRAM: u32 = 0x1000;
const MICBLOK: u32 = 0x3000;
const ECBLOK: u32 = 0x3100;
const VMPSW: u32 = 0x3200;
/// CP's tables of the machine's real storage (MICRSEG).
const SEGMENTS: u32 = 0x4000;
const PAGES: u32 = 0x4100;
/// The machine's own segment and page tables.
const GSEGMENTS: u32 = 0x5000;
const GPAGES: u32 = 0x5100;
/// The machine's page 0, at this real address.
const PAGE0: u32 = 0x8000;
/// A page of the machine that is not in storage.
const ABSENT: u32 = 0x5000;
/// An operand of the machine, at the same real address.
const OPERAND: u32 = 0x2800;
/// The other CPU's PSA (PTLB).
const OTHER_PSA: u32 = 0xC000;
/// CR6: the VM assist on, MICBLOK; bits 1 and 5.
const CR6: u32 = 0x8000_0000 | MICBLOK;
const CR6_PROBLEM: u32 = 0x4000_0000;
const CR6_VALIDATE: u32 = 0x0400_0000;
/// CR0: 4K pages, 64K segments.
const CR0: u32 = 0x0080_0000;
/// MICACF's second byte as VM/ESA 370 sets it.
const ACF: u8 = 0xFB;
/// The real PSW key while the machine runs.
const KEY: u8 = 3;
/// Virtual PSW halfwords 0: the EC mode, key 5, the supervisor state,
/// with DAT on and off; the BC mode.
const EC_DAT: [u8; 2] = [0x07, 0x58];
const EC: [u8; 2] = [0x03, 0x58];
const BC: [u8; 2] = [0xFF, 0x50];
/// The machine's program new PSW: the EC mode, key 0, DAT off, at X'700'.
const NEW_PSW: [u8; 8] = [0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x07, 0x00];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

fn word(mem: &MainStorage, addr: u32) -> u32 {
    mem.read_u32(u64::from(addr)).unwrap()
}

fn read(mem: &MainStorage, addr: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(addr), &mut b).unwrap();
    b
}

fn put(mem: &MainStorage, addr: u32, data: &[u8]) {
    mem.write(u64::from(addr), data).unwrap();
}

/// A page-table entry for 4K pages: the frame at `real`, or invalid.
fn pte(real: Option<u32>) -> [u8; 2] {
    real.map_or(0x0008, |r| (r >> 8) as u16).to_be_bytes()
}

/// The machine with `program` at X'1000' and the virtual PSW `vmpsw`;
/// the shadow-table-bypass assist installed unless `stba` is false.
/// `setup` changes the CPU or storage first.
fn machine(
    program: &[u8],
    vmpsw: [u8; 2],
    stba: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(128 * 1024);
    for block in (0..128 * 1024).step_by(2048) {
        mem.set_key(block, StorageKey::from_byte(KEY << 4)).unwrap();
    }
    put(&mem, PROGRAM, program);
    // CP's program new PSW: an EC wait state.
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    // MICBLOK: MICRSEG, MICCREG, MICVPSW, X'EE', MICACF (the expanded VM
    // assist's byte zero, STBA's X'FB').
    put(&mem, MICBLOK, &[0xEE; 0x18]);
    for (i, w) in [SEGMENTS, ECBLOK, VMPSW].iter().enumerate() {
        put(&mem, MICBLOK + 4 * i as u32, &w.to_be_bytes());
    }
    put(&mem, MICBLOK + 0x14, &[0x00, ACF, 0x00, 0x00]);
    // ECBLOK: the virtual control registers, EXTSHCR0 and EXTSHCR1.
    for r in 0..16u32 {
        let v = match r {
            0 => CR0,
            1 => GSEGMENTS,
            _ => (r << 28) | r,
        };
        put(&mem, ECBLOK + 4 * r, &v.to_be_bytes());
    }
    put(&mem, ECBLOK + 0x40, &CR0.to_be_bytes());
    put(&mem, ECBLOK + 0x44, &GSEGMENTS.to_be_bytes());
    put(&mem, VMPSW, &[vmpsw[0], vmpsw[1], 0xEE, 0xEE]);
    // CP's tables: the machine's page 0 at X'8000', the others where they
    // are (V=R).
    put(&mem, SEGMENTS, &(0xF000_0000 | PAGES).to_be_bytes());
    for p in 0..16u32 {
        let real = if p == 0 { PAGE0 } else { p << 12 };
        put(&mem, PAGES + 2 * p, &pte(Some(real)));
    }
    // The machine's own tables: segment 0 only, page 0 at X'8000' (CP's
    // change), page 5 not in storage.
    put(&mem, GSEGMENTS, &(0xF000_0000 | GPAGES).to_be_bytes());
    for s in 1..16u32 {
        put(&mem, GSEGMENTS + 4 * s, &1u32.to_be_bytes());
    }
    for p in 0..16u32 {
        let real = match p {
            0 => Some(PAGE0),
            5 => None,
            _ => Some(p << 12),
        };
        put(&mem, GPAGES + 2 * p, &pte(real));
    }
    put(&mem, PAGE0 + 0x68, &NEW_PSW);
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("vm-assist"));
    if stba {
        cpu.facilities
            .insert(facility("shadow-table-bypass-assist"));
    }
    cpu.state = RunState::Operating;
    // The real PSW: the EC mode, DAT on, key 3, the problem state, cc 2.
    cpu.psw = Psw::from_bytes([0x04, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[0] = CR0;
    cpu.cr[1] = GSEGMENTS;
    cpu.cr[6] = CR6;
    cpu.gpr[2] = 0x2000;
    setup(&mut cpu, &mem);
    (cpu, mem)
}

/// Steps the machine once, with the assist.
fn once(
    program: &[u8],
    vmpsw: [u8; 2],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine(program, vmpsw, true, setup);
    let step = cpu.step(&mem);
    (cpu, mem, step)
}

/// The assist leaves the instruction as without it: to CP, or to the VM
/// assist. The step and what it leaves are those of the machine without
/// the facility; the step is returned.
fn as_without(program: &[u8], vmpsw: [u8; 2], setup: impl Fn(&mut Cpu, &MainStorage)) -> Step {
    let (mut with, mem_with) = machine(program, vmpsw, true, &setup);
    let (mut without, mem_without) = machine(program, vmpsw, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert_eq!(with.cr, without.cr);
    for (at, len) in [
        (0, 0x1000),
        (ECBLOK, 0x100),
        (VMPSW, 8),
        (GPAGES, 32),
        (PAGE0, 0x100),
    ] {
        assert_eq!(
            read(&mem_with, at, len),
            read(&mem_without, at, len),
            "at {at:X}"
        );
    }
    step
}

/// [`as_without`], to CP: the privileged-operation exception.
fn to_cp(program: &[u8], vmpsw: [u8; 2], setup: impl Fn(&mut Cpu, &MainStorage)) {
    assert_eq!(
        as_without(program, vmpsw, setup),
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
}

/// MICACF's second byte.
fn acf(mem: &MainStorage, byte: u8) {
    put(mem, MICBLOK + 0x15, &[byte]);
}

// IPTE (pp. 33, 34).

/// IPTE 6,7: R6 the machine's page table, R7 the address `vaddr`.
const IPTE: [u8; 4] = [0xB2, 0x21, 0x00, 0x67];

fn ipte_of(vaddr: u32, origin: u32) -> impl Fn(&mut Cpu, &MainStorage) {
    move |cpu, _| {
        cpu.gpr[6] = origin;
        cpu.gpr[7] = vaddr;
    }
}

#[test]
fn ipte_invalidates_the_machines_entry() {
    let (cpu, mem, step) = once(&IPTE, EC_DAT, ipte_of(0x2000, GPAGES));
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, GPAGES + 4, 2), [0x00, 0x28]);
    assert_eq!(cpu.psw.address, PROGRAM + 4);
    assert!(cpu.psw.problem);
}

#[test]
fn ipte_leaves_an_entry_in_the_first_4k_and_the_rest_to_cp() {
    // The entry in the first 4K of real storage.
    to_cp(&IPTE, EC_DAT, ipte_of(0x2000, 0x0100));
    // The machine's DAT off, its BC mode, the function's bit off, the
    // virtual problem state, a System/360 machine.
    to_cp(&IPTE, EC, ipte_of(0x2000, GPAGES));
    to_cp(&IPTE, BC, ipte_of(0x2000, GPAGES));
    to_cp(&IPTE, EC_DAT, |cpu, mem| {
        ipte_of(0x2000, GPAGES)(cpu, mem);
        acf(mem, ACF & !0x20);
    });
    to_cp(&IPTE, EC_DAT, |cpu, mem| {
        ipte_of(0x2000, GPAGES)(cpu, mem);
        acf(mem, ACF & !0x80);
    });
    to_cp(&IPTE, EC_DAT, |cpu, mem| {
        ipte_of(0x2000, GPAGES)(cpu, mem);
        cpu.cr[6] |= CR6_PROBLEM;
    });
    to_cp(&IPTE, EC_DAT, |cpu, mem| {
        ipte_of(0x2000, GPAGES)(cpu, mem);
        cpu.cr[6] |= 0x1000_0000;
    });
}

// LCTL (pp. 34, 35).

/// LCTL 1,1,X'800'(2).
const LCTL: [u8; 4] = [0xB7, 0x11, 0x28, 0x00];

#[test]
fn lctl_loads_the_real_cr1_and_cps_copies() {
    let (cpu, mem, step) = once(&LCTL, EC_DAT, |_, mem| {
        put(mem, OPERAND, &0x0000_6000u32.to_be_bytes());
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.cr[1], 0x6000);
    assert_eq!(word(&mem, ECBLOK + 4), 0x6000);
    assert_eq!(word(&mem, ECBLOK + 0x44), 0x6000);
    assert_eq!(word(&mem, 0x344), 0x6000);
    assert_eq!(cpu.psw.address, PROGRAM + 4);
}

#[test]
fn lctl_of_the_same_cr1_stores_nothing() {
    let (cpu, mem, step) = once(&LCTL, EC_DAT, |_, mem| {
        put(mem, OPERAND, &GSEGMENTS.to_be_bytes());
        put(mem, ECBLOK + 4, &[0xEE; 4]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.cr[1], GSEGMENTS);
    assert_eq!(read(&mem, ECBLOK + 4, 4), [0xEE; 4]);
    assert_eq!(word(&mem, 0x344), 0);
}

#[test]
fn lctl_leaves_other_registers_and_unavailable_blocks_to_cp() {
    let operand = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, OPERAND, &0x0000_6000u32.to_be_bytes());
    };
    // LCTL 0,1 and LCTL 1,2.
    to_cp(&[0xB7, 0x01, 0x28, 0x00], EC_DAT, operand);
    to_cp(&[0xB7, 0x12, 0x28, 0x00], EC_DAT, operand);
    to_cp(&LCTL, EC, operand);
    to_cp(&LCTL, EC_DAT, |cpu, mem| {
        operand(cpu, mem);
        acf(mem, ACF & !0x01);
    });
    // MICCREG outside storage: passed on before CR1 is loaded (D123 Q4
    // (b)).
    to_cp(&LCTL, EC_DAT, |cpu, mem| {
        operand(cpu, mem);
        put(mem, MICBLOK + 4, &0x00FF_0000u32.to_be_bytes());
    });
}

#[test]
fn lctls_operand_exceptions_are_its_own() {
    // Not on a word: the specification exception, to CP.
    let (cpu, _, step) = once(&[0xB7, 0x11, 0x28, 0x02], EC_DAT, |_, _| {});
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Specification)
    );
    assert_eq!(cpu.cr[1], GSEGMENTS);
    // In a page that is not in storage: reflected to the machine.
    let (cpu, mem, step) = once(&[0xB7, 0x11, 0x50, 0x00], EC_DAT, |cpu, _| {
        cpu.gpr[5] = ABSENT;
    });
    assert_eq!(step, Step::Validated);
    assert_eq!(read(&mem, PAGE0 + 0x8C, 4), [0, 4, 0, 0x11]);
    assert_eq!(word(&mem, PAGE0 + 0x90), ABSENT);
    assert_eq!(cpu.psw.address, 0x700);
}

// LRA (pp. 35, 36).

/// LRA 5,0(7).
const LRA: [u8; 4] = [0xB1, 0x50, 0x70, 0x00];

fn lra(vaddr: u32, setup: impl Fn(&mut Cpu, &MainStorage)) -> (u8, u32, Step) {
    let (cpu, _, step) = once(&LRA, EC_DAT, |cpu, mem| {
        cpu.gpr[7] = vaddr;
        setup(cpu, mem);
    });
    (cpu.psw.cc, cpu.gpr[5], step)
}

#[test]
fn lra_translates_through_the_real_tables() {
    assert_eq!(lra(0x2468, |_, _| {}), (0, 0x2468, Step::Executed));
    // The page CP relocated: its frame (D123 Q4 (a)).
    assert_eq!(lra(0x0123, |_, _| {}), (0, PAGE0 + 0x123, Step::Executed));
    // An invalid page-table entry, an invalid segment-table entry.
    assert_eq!(lra(ABSENT, |_, _| {}), (2, GPAGES + 10, Step::Executed));
    assert_eq!(lra(0x10000, |_, _| {}), (1, GSEGMENTS + 4, Step::Executed));
}

#[test]
fn lra_without_its_bit_is_the_vm_assists() {
    // The VM assist's LRA, through the virtual control registers: the
    // same tables, the result through MICRSEG.
    let step = as_without(&LRA, EC_DAT, |cpu, mem| {
        cpu.gpr[7] = 0x2468;
        acf(mem, ACF & !0x08);
    });
    assert_eq!(step, Step::Executed);
    // With its bit on and the machine's DAT off, CP's (step 3), where the
    // VM assist alone would do it: with the assist installed, the VM
    // assist's LRA comes only from its step 2 (pp. 13, 35).
    let (_, _, step) = once(&LRA, EC, |cpu, _| cpu.gpr[7] = 0x2468);
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
    to_cp(&LRA, EC_DAT, |cpu, _| {
        cpu.gpr[7] = 0x2468;
        cpu.cr[6] |= CR6_PROBLEM;
    });
}

// PTLB (pp. 36, 37).

const PTLB: [u8; 4] = [0xB2, 0x0D, 0x00, 0x00];

/// This CPU's APSTAT1 and APSTAT2, the other CPU's PSA.
fn psa(status: [u8; 2]) -> impl Fn(&mut Cpu, &MainStorage) {
    move |_, mem| {
        put(mem, 0x664, &OTHER_PSA.to_be_bytes());
        put(mem, 0x69A, &status);
        put(mem, OTHER_PSA + 0x69B, &[0x01]);
    }
}

#[test]
fn ptlb_resets_this_cpus_cpptlb_and_sets_the_others() {
    let (cpu, mem, step) = once(&PTLB, EC_DAT, psa([0x80, 0x03]));
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, 0x69A, 2), [0x80, 0x01]);
    assert_eq!(read(&mem, OTHER_PSA + 0x69B, 1), [0x03]);
    assert_eq!(cpu.psw.address, PROGRAM + 4);
    // With the other CPU not operating, only this CPU's; the machine's
    // PSW is not looked at.
    let (_, mem, step) = once(&PTLB, BC, psa([0x00, 0x03]));
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, 0x69A, 2), [0x00, 0x01]);
    assert_eq!(read(&mem, OTHER_PSA + 0x69B, 1), [0x01]);
}

#[test]
fn ptlb_s_references_are_compared() {
    // This CPU's APSTAT1 and APSTAT2 fetched, PREFIXB, the other CPU's
    // APSTAT2 fetched; then both APSTAT2 stored: implicit references
    // of the PTLB at X'1000' (N123 (17)).
    let (cpu, _, step) = once(&PTLB, EC_DAT, |cpu, mem| {
        psa([0x80, 0x03])(cpu, mem);
        for (reference, address) in [
            (Reference::Fetch, 0x69A),
            (Reference::Any, 0x69B),
            (Reference::Fetch, 0x667),
            (Reference::Any, OTHER_PSA + 0x69B),
        ] {
            let compare = Compare {
                reference,
                address,
                space: Space::Real,
                action: Action::Trace,
                cpu: None,
            };
            cpu.config.set_compare(compare).unwrap();
        }
    });
    assert_eq!(step, Step::Executed);
    let (fetch, store) = (Referenced::ImplicitFetch, Referenced::ImplicitStore);
    let trace: Vec<_> = cpu
        .config
        .trace(None)
        .iter()
        .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
        .collect();
    let at = Some(PROGRAM);
    assert_eq!(
        trace,
        [
            (1, fetch, at),
            (2, fetch, at),
            (3, fetch, at),
            (4, fetch, at),
            (2, store, at),
            (4, store, at),
        ]
    );
}

#[test]
fn ptlb_finds_the_other_psa_by_prefixb() {
    // This CPU's PSA at X'6000': its fields there, PREFIXB naming the
    // other CPU's at X'C000', whose CPPTLB is set by absolute address.
    let (_, mem, step) = once(&PTLB, EC_DAT, |cpu, mem| {
        cpu.prefix = 0x6000;
        put(mem, 0x6664, &OTHER_PSA.to_be_bytes());
        put(mem, 0x669A, &[0x80, 0x02]);
        put(mem, OTHER_PSA + 0x69B, &[0x01]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, 0x669A, 2), [0x80, 0x00]);
    assert_eq!(read(&mem, OTHER_PSA + 0x69B, 1), [0x03]);
}

#[test]
fn ptlb_without_its_bit_and_the_expanded_assist_is_cps() {
    to_cp(&PTLB, EC_DAT, |cpu, mem| {
        psa([0x80, 0x03])(cpu, mem);
        acf(mem, ACF & !0x40);
    });
    to_cp(&PTLB, EC_DAT, |cpu, mem| {
        psa([0x80, 0x03])(cpu, mem);
        cpu.cr[6] |= CR6_PROBLEM;
    });
}

// STNSM and STOSM (pp. 37, 38).

/// STNSM X'800'(2),X'FB' and STOSM X'800'(2),X'04'.
const DAT_OFF: [u8; 4] = [0xAC, 0xFB, 0x28, 0x00];
const DAT_ON: [u8; 4] = [0xAD, 0x04, 0x28, 0x00];

#[test]
fn stnsm_turns_the_machines_dat_off() {
    let (cpu, mem, step) = once(&DAT_OFF, EC_DAT, |cpu, _| cpu.cr[0] |= 0x0000_00F0);
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, OPERAND, 1), [0x07]);
    assert_eq!(read(&mem, VMPSW, 2), [0x03, 0x58]);
    // The real CR0's format 10000, its other bits kept; CR1 MICRSEG.
    assert_eq!(cpu.cr[0], CR0 | 0xF0);
    assert_eq!(cpu.cr[1], SEGMENTS);
    assert_eq!(word(&mem, 0x340), CR0 | 0xF0);
    assert_eq!(word(&mem, 0x344), SEGMENTS);
}

#[test]
fn stosm_turns_the_machines_dat_on() {
    let (cpu, mem, step) = once(&DAT_ON, EC, |cpu, mem| {
        cpu.cr[1] = SEGMENTS;
        put(mem, ECBLOK + 0x40, &0x0080_00F0u32.to_be_bytes());
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, OPERAND, 1), [0x03]);
    assert_eq!(read(&mem, VMPSW, 2), [0x07, 0x58]);
    assert_eq!(cpu.cr[0], 0x0080_00F0);
    assert_eq!(cpu.cr[1], GSEGMENTS);
    assert_eq!(word(&mem, 0x340), 0x0080_00F0);
    assert_eq!(word(&mem, 0x344), GSEGMENTS);
}

#[test]
fn stnsm_and_stosm_without_a_change_only_store() {
    let (cpu, mem, step) = once(&DAT_OFF, EC, |_, _| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, OPERAND, 1), [0x03]);
    assert_eq!(read(&mem, VMPSW, 2), [0x03, 0x58]);
    assert_eq!((cpu.cr[0], cpu.cr[1]), (CR0, GSEGMENTS));
    assert_eq!(word(&mem, 0x340), 0);
    let (_, mem, step) = once(&DAT_ON, EC_DAT, |_, _| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, OPERAND, 1), [0x07]);
}

#[test]
fn stnsm_and_stosm_otherwise_are_the_vm_assists() {
    // Another mask: the VM assist's STNSM (I/O off).
    assert_eq!(
        as_without(&[0xAC, 0xFD, 0x28, 0x00], EC_DAT, |_, _| {}),
        Step::Executed
    );
    // The BC mode: the VM assist's.
    assert_eq!(as_without(&DAT_OFF, BC, |_, _| {}), Step::Executed);
    // The function's bit off: the VM assist's, which passes DAT on.
    to_cp(&DAT_OFF, EC_DAT, |_, mem| acf(mem, ACF & !0x02));
    to_cp(&DAT_ON, EC, |_, mem| acf(mem, ACF & !0x80));
    // The virtual problem state.
    to_cp(&DAT_OFF, EC_DAT, |cpu, _| cpu.cr[6] |= CR6_PROBLEM);
}

#[test]
fn stnsms_operand_exception_ends_it() {
    let (cpu, mem, step) = once(&DAT_OFF, EC_DAT, |_, mem| {
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x90))
            .unwrap();
    });
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert_eq!(read(&mem, VMPSW, 2), [0x07, 0x58]);
    assert_eq!(cpu.cr[1], GSEGMENTS);
}

// TPROT (pp. 38, 39).

/// TPROT X'800'(2),X'30' (key 3) and with key 9.
const TPROT: [u8; 6] = [0xE5, 0x01, 0x28, 0x00, 0x00, 0x30];
const TPROT_9: [u8; 6] = [0xE5, 0x01, 0x28, 0x00, 0x00, 0x90];

#[test]
fn tprot_tests_as_in_the_supervisor_state() {
    let (cpu, _, step) = once(&TPROT, EC_DAT, |_, _| {});
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    let (cpu, _, step) = once(&TPROT_9, BC, |_, _| {});
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
    let (cpu, _, step) = once(&TPROT, EC_DAT, |cpu, _| cpu.gpr[2] = ABSENT);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 3));
}

#[test]
fn tprot_without_its_bit_is_cps() {
    to_cp(&TPROT, EC_DAT, |_, mem| acf(mem, ACF & !0x20));
    to_cp(&TPROT, EC_DAT, |cpu, _| cpu.cr[6] |= 0x1000_0000);
}

// The seven in general.

#[test]
fn nothing_without_the_facility_or_with_the_real_per_mask_on() {
    // `as_without` compares with the machine without the facility.
    to_cp(&IPTE, EC_DAT, |cpu, _| {
        cpu.gpr[6] = GPAGES;
        cpu.gpr[7] = 0x2000;
        cpu.psw.system_mask |= 0x40;
    });
    to_cp(&LCTL, EC_DAT, |cpu, mem| {
        put(mem, OPERAND, &0x6000u32.to_be_bytes());
        cpu.psw.system_mask |= 0x40;
    });
}

#[test]
fn a_shadow_table_machine_is_unchanged() {
    // CP's shadow tables (CR6 bit 5) and MICACF's byte zero: as without
    // the facility.
    let v_eq_v = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.cr[6] |= CR6_VALIDATE;
        acf(mem, 0);
        cpu.gpr[6] = GPAGES;
        cpu.gpr[7] = 0x2468;
    };
    to_cp(&IPTE, EC_DAT, v_eq_v);
    to_cp(&LCTL, EC_DAT, v_eq_v);
    to_cp(&TPROT, EC_DAT, v_eq_v);
    to_cp(&PTLB, EC_DAT, v_eq_v);
    assert_eq!(as_without(&LRA, EC_DAT, v_eq_v), Step::Executed);
    to_cp(&DAT_OFF, EC_DAT, v_eq_v);
    // A page-translation exception: the validation finds no shadow table
    // to fill, and CP takes it.
    assert_eq!(
        as_without(&LOAD, EC_DAT, |cpu, mem| {
            v_eq_v(cpu, mem);
            cpu.gpr[8] = ABSENT;
        }),
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
}

// The page-fault reflection (pp. 39-41).

/// L 5,0(8), with R8 an address in the page that is not in storage.
const LOAD: [u8; 4] = [0x58, 0x50, 0x80, 0x00];

fn faulting(cpu: &mut Cpu, _: &MainStorage) {
    cpu.gpr[8] = ABSENT + 0x123;
}

#[test]
fn a_page_fault_is_reflected_to_the_machine() {
    let (cpu, mem, step) = once(&LOAD, EC_DAT, faulting);
    assert_eq!(step, Step::Validated);
    // The old PSW: VMPSW's halfword and the real PSW's rest, at the
    // instruction (nullified); the ILC and code; the page's address.
    assert_eq!(
        read(&mem, PAGE0 + 0x28, 8),
        [0x07, 0x58, 0x20, 0, 0, 0, 0x10, 0x00]
    );
    assert_eq!(read(&mem, PAGE0 + 0x8C, 4), [0, 4, 0, 0x11]);
    assert_eq!(word(&mem, PAGE0 + 0x90), ABSENT);
    // The new PSW: VMPSW's halfword, the real PSW's key, cc, address;
    // the machine's DAT off in the real CR0 and CR1 and CP's copies;
    // still the real problem state.
    assert_eq!(read(&mem, VMPSW, 2), [0x00, 0x08]);
    assert_eq!(cpu.psw.address, 0x700);
    assert_eq!((cpu.psw.key, cpu.psw.cc), (0, 0));
    assert!(cpu.psw.problem && cpu.psw.dat());
    assert_eq!((cpu.cr[0], cpu.cr[1]), (CR0, SEGMENTS));
    assert_eq!(word(&mem, 0x344), SEGMENTS);
    assert_eq!(cpu.cr[6] & CR6_PROBLEM, 0);
    assert_eq!(cpu.gpr[5], 0);
    // CP's own program old PSW is untouched.
    assert_eq!(read(&mem, 0x28, 8), [0; 8]);
}

#[test]
fn a_reflected_page_fault_ends_a_step() {
    // At instruction step the reflection is the instruction's end: the
    // CPU stops at the machine's new PSW (D218 Q6).
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, faulting);
    cpu.config
        .set_rate(Some(0), RateControl::InstructionStep)
        .unwrap();
    cpu.state = RunState::Stopped;
    cpu.start();
    assert_eq!(cpu.step(&mem), Step::Validated);
    assert_eq!(cpu.step(&mem), Step::Stopped);
    assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x700));
    // Its record has the instruction, and that it was not completed.
    let s = cpu.stepped().unwrap();
    assert_eq!(s.executed.len(), 1);
    assert_eq!(s.none, Some(NotExecuted::Reflected));
    assert!(s.before.is_empty() && s.after.is_empty());
    // Where the fetch itself faults there is no instruction.
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, _| cpu.psw.address = ABSENT);
    cpu.config
        .set_rate(Some(0), RateControl::InstructionStep)
        .unwrap();
    cpu.state = RunState::Stopped;
    cpu.start();
    assert_eq!(cpu.step(&mem), Step::Validated);
    assert_eq!(cpu.step(&mem), Step::Stopped);
    let s = cpu.stepped().unwrap();
    assert!(s.executed.is_empty());
    assert_eq!(s.none, Some(NotExecuted::Reflected));
}

#[test]
fn the_problem_state_of_the_new_psw_goes_to_cr6() {
    let (cpu, _, step) = once(&LOAD, EC_DAT, |cpu, mem| {
        faulting(cpu, mem);
        put(mem, PAGE0 + 0x69, &[0x09]);
    });
    assert_eq!(step, Step::Validated);
    assert_eq!(cpu.cr[6] & CR6_PROBLEM, CR6_PROBLEM);
}

#[test]
fn a_page_fault_of_an_instruction_fetch_is_reflected() {
    let (cpu, mem, step) = once(&LOAD, EC_DAT, |cpu, _| cpu.psw.address = ABSENT);
    assert_eq!(step, Step::Validated);
    assert_eq!(read(&mem, PAGE0 + 0x2E, 2), [0x50, 0x00]);
    assert_eq!(cpu.psw.address, 0x700);
}

#[test]
fn a_run_goes_on_after_a_reflection() {
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| {
        faulting(cpu, mem);
        // At X'700' of the machine (real X'8700'): SVC 1; CP's SVC new
        // PSW an EC wait state.
        put(mem, PAGE0 + 0x700, &[0x0A, 0x01]);
        put(mem, 0x60, &[0x00, 0x0A, 0, 0, 0, 0, 0x21, 0x00]);
        // The machine's SVC new PSW: in the problem state, not loaded by
        // the VM assist (CR6 bit 4), so CP takes the SVC.
        cpu.cr[6] |= 0x0800_0000;
    });
    assert_eq!(cpu.run(&mem, 100).1, Step::SupervisorCall(1));
    assert_eq!(read(&mem, PAGE0 + 0x8C, 4), [0, 4, 0, 0x11]);
}

#[test]
fn page_faults_the_reflection_leaves_to_cp() {
    let to_cp = |setup: &dyn Fn(&mut Cpu, &MainStorage)| {
        assert_eq!(
            as_without(&LOAD, EC_DAT, |cpu, mem| {
                faulting(cpu, mem);
                setup(cpu, mem);
            }),
            Step::ProgramInterruption(ProgramException::PageTranslation)
        );
    };
    // The function's bit off, the assist off.
    to_cp(&|_, mem| acf(mem, ACF & !0x10));
    to_cp(&|_, mem| acf(mem, ACF & !0x80));
    // The machine in the BC mode, or with PER on.
    to_cp(&|_, mem| put(mem, VMPSW, &BC));
    to_cp(&|_, mem| put(mem, VMPSW, &[0x47, 0x58]));
    // The real PER mask on.
    to_cp(&|cpu, _| cpu.psw.system_mask |= 0x40);
    // MICRSEG with 2K pages or 1M segments; the machine's page 0 not in
    // storage.
    to_cp(&|_, mem| put(mem, MICBLOK, &(SEGMENTS | 2).to_be_bytes()));
    to_cp(&|_, mem| put(mem, MICBLOK, &(SEGMENTS | 1).to_be_bytes()));
    to_cp(&|_, mem| put(mem, PAGES, &pte(None)));
    // The new PSW: in the BC mode, with DAT on, with PER on, a wait
    // state, a bit that must be zero.
    to_cp(&|_, mem| put(mem, PAGE0 + 0x69, &[0x00]));
    to_cp(&|_, mem| put(mem, PAGE0 + 0x68, &[0x04]));
    to_cp(&|_, mem| put(mem, PAGE0 + 0x68, &[0x40]));
    to_cp(&|_, mem| put(mem, PAGE0 + 0x69, &[0x0A]));
    to_cp(&|_, mem| put(mem, PAGE0 + 0x6C, &[0x01]));
    // An interruption pending, and the new PSW enables for it.
    to_cp(&|_, mem| {
        put(mem, MICBLOK + 8, &(0x8000_0000 | VMPSW).to_be_bytes());
        put(mem, VMPSW, &[0x04, 0x58]);
        put(mem, PAGE0 + 0x68, &[0x01]);
    });
}

#[test]
fn a_pending_interruption_the_new_psw_does_not_enable_is_reflected_past() {
    let (_, _, step) = once(&LOAD, EC_DAT, |cpu, mem| {
        faulting(cpu, mem);
        put(mem, MICBLOK + 8, &(0x8000_0000 | VMPSW).to_be_bytes());
    });
    assert_eq!(step, Step::Validated);
}

#[test]
fn a_page_fault_in_the_secondary_space_is_cps() {
    // Model choice (N30): CP's tables of the machine are those of CR1.
    // The operand in the secondary-space mode, through CR7, the same
    // tables.
    assert_eq!(
        as_without(&LOAD, EC_DAT, |cpu, mem| {
            faulting(cpu, mem);
            cpu.psw.space_control = true;
            cpu.cr[7] = GSEGMENTS;
        }),
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
}

#[test]
fn a_segment_fault_is_cps() {
    // Segment 1 is invalid in the machine's table.
    assert_eq!(
        as_without(&LOAD, EC_DAT, |cpu, _| cpu.gpr[8] = 0x10000),
        Step::ProgramInterruption(ProgramException::SegmentTranslation)
    );
}
