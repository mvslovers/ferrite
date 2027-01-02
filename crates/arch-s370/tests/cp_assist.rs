//! The CP assist of ECPS:VM/370: STECPSVM, and LINK and RETURN (SVC 8 and
//! SVC 12 in the supervisor state), on CP's fields as VM/370 R6 (VM/370
//! CE) has them: APAGCP at X'3D0', the address of DMKSVC's SVCLIST at
//! X'3E4' (+0 the first free save area, +4 the end of the V=R area, +8
//! and +12 the bounds of the dynamic paging area), TRACFLG1 at X'400',
//! the trace table's start, end and next entry at X'0C', X'10' and X'14'.

use ferrite_arch_s370::compare::{Action, Compare, Reference, Referenced, Space};
use ferrite_arch_s370::{
    ChannelType, Cpu, HostClock, ProgramException, Psw, Reset, RunState, S370_FACILITIES, Step,
};
use ferrite_ccw::loopback::Loopback;
use ferrite_mem::MainStorage;

const PROGRAM: u32 = 0x1000;
/// DMKSVC's SVCLIST, the free save areas, the trace table.
const SVCLIST: u32 = 0x2000;
const SAVE1: u32 = 0x3000;
const SAVE2: u32 = 0x3060;
const TRACE: u32 = 0x6000;
/// A resident module, the caller's save area.
const MODULE: u32 = 0x5000;
const CALLER_SAVE: u32 = 0x2800;
/// CR6 with the CP assist on (bit 6).
const CR6: u32 = 0x0200_0000;

fn cp_assist() -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == "cp-assist")
        .unwrap()
        .index
}

fn put(mem: &MainStorage, addr: u32, data: &[u8]) {
    mem.write(u64::from(addr), data).unwrap();
}

fn word(mem: &MainStorage, addr: u32) -> u32 {
    mem.read_u32(u64::from(addr)).unwrap()
}

fn read(mem: &MainStorage, addr: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(addr), &mut b).unwrap();
    b
}

/// CP with `program` at X'1000': the EC mode, the supervisor state, key
/// 0, DAT off, cc 2; CR6 bit 6 on; the CP assist installed unless
/// `installed` is false. APAGCP X'00FFFFFF' (no pageable module yet);
/// two free save areas; no V=R area; the dynamic paging area's save areas
/// between X'7000' and X'8000'; CP's tracing off, its table at X'6000'
/// with room for four entries. `setup` changes the CPU or storage first.
fn cp(
    program: &[u8],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    cp_sized(64 * 1024, program, installed, setup)
}

/// As [`cp`], with `size` bytes of storage.
fn cp_sized(
    size: u64,
    program: &[u8],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(size);
    put(&mem, PROGRAM, program);
    // The SVC and program new PSWs: disabled waits.
    put(&mem, 0x60, &[0x00, 0x0A, 0, 0, 0, 0, 0x21, 0x00]);
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    put(&mem, 0x3D0, &0x00FF_FFFFu32.to_be_bytes());
    put(&mem, 0x3E4, &SVCLIST.to_be_bytes());
    for (i, w) in [SAVE1, 0, 0x8000, 0x7000 - 0x60].iter().enumerate() {
        put(&mem, SVCLIST + 4 * i as u32, &w.to_be_bytes());
    }
    put(&mem, SAVE1, &SAVE2.to_be_bytes());
    put(&mem, SAVE2, &0u32.to_be_bytes());
    for (at, w) in [(0x0C, TRACE), (0x10, TRACE + 64), (0x14, TRACE)] {
        put(&mem, at, &w.to_be_bytes());
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    if installed {
        cpu.facilities.insert(cp_assist());
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[6] = CR6;
    setup(&mut cpu, &mem);
    (cpu, mem)
}

fn once(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = cp(program, true, setup);
    let step = cpu.step(&mem);
    (cpu, mem, step)
}

/// The assist leaves it to CP: the SVC interruption, as without the
/// assist, and the same registers and storage.
fn passes_on(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut with, mem_with) = cp(program, true, &setup);
    let (mut without, mem_without) = cp(program, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert!(matches!(step, Step::SupervisorCall(_)), "{step:?}");
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

// ---------------------------------------------------------------------
// STECPSVM and the other E6xx
// ---------------------------------------------------------------------

/// STECPSVM 0(3),0, then a disabled wait.
const STECPSVM: [u8; 6] = [0xE6, 0x12, 0x30, 0x00, 0x00, 0x00];

#[test]
fn stecpsvm_stores_level_20() {
    let (_, mem, step) = once(&STECPSVM, |cpu, _| cpu.gpr[3] = 0x4000);
    assert_eq!(step, Step::Executed);
    assert_eq!(word(&mem, 0x4000), 20);
}

#[test]
fn with_cr6_bit_6_off_an_e6xx_is_a_no_op() {
    let (cpu, mem, step) = once(&STECPSVM, |cpu, mem| {
        cpu.cr[6] = 0;
        cpu.gpr[3] = 0x4000;
        put(mem, 0x4000, &[0xEE; 4]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((word(&mem, 0x4000), cpu.psw.address), (0xEEEE_EEEE, 0x1006));
}

#[test]
fn an_e6xx_in_the_problem_state_is_a_privileged_operation() {
    let (_, _, step) = once(&STECPSVM, |cpu, _| cpu.psw.problem = true);
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
}

#[test]
fn without_the_facility_an_e6xx_is_an_operation_exception() {
    // As CP's probe finds it on a machine without ECPS.
    let (mut cpu, mem) = cp(&STECPSVM, false, |cpu, _| cpu.gpr[3] = 0x4000);
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::Operation)
    );
    assert_eq!(word(&mem, 0x4000), 0);
}

// ---------------------------------------------------------------------
// The CP assist for the VM/SP line (D121)
// ---------------------------------------------------------------------

fn cp_assist_vmsp() -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == "cp-assist-vmsp")
        .unwrap()
        .index
}

/// CP as [`cp`] has it, with `cp-assist-vmsp` installed in place of
/// `cp-assist`.
fn vmsp(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (mut cpu, mem) = cp(program, false, setup);
    cpu.facilities.insert(cp_assist_vmsp());
    (cpu, mem)
}

#[test]
fn the_vmsp_assist_answers_level_20() {
    let (mut cpu, mem) = vmsp(&STECPSVM, |cpu, _| cpu.gpr[3] = 0x4000);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(word(&mem, 0x4000), 20);
}

/// TRACSVCR, where the VM/SP line's TRACE keeps the next entry too, and
/// TRACCURR.
const TRACSVCR: u32 = 0x7B8;
const TRACCURR: u32 = 0x14;

/// Runs `program` once with `cp-assist-vmsp` and once with `cp-assist`:
/// the same step, PSW, registers and storage, but for TRACSVCR, which
/// VM/SP's keeps as TRACCURR where it traced.
fn as_with_cp_assist(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> Step {
    compared(program, setup, |_, _| {})
}

/// As [`as_with_cp_assist`], where `vmsp_only` checks what VM/SP's
/// changes in the registers and storage besides CE's and puts CE's back.
fn compared(
    program: &[u8],
    setup: impl Fn(&mut Cpu, &MainStorage),
    vmsp_only: impl Fn(&mut Cpu, &MainStorage),
) -> Step {
    let (mut sp, mem_sp) = vmsp(program, &setup);
    let (mut ce, mem_ce) = cp(program, true, &setup);
    let step = sp.step(&mem_sp);
    assert_eq!(step, ce.step(&mem_ce));
    vmsp_only(&mut sp, &mem_sp);
    assert_eq!(sp.psw, ce.psw);
    assert_eq!(sp.gpr, ce.gpr);
    let svcr = word(&mem_sp, TRACSVCR);
    if word(&mem_ce, TRACCURR) != word(&mem_ce, TRACCURR - 8) || svcr != 0 {
        assert_eq!(svcr, word(&mem_sp, TRACCURR), "TRACSVCR");
        put(&mem_sp, TRACSVCR, &[0; 4]);
    }
    assert_eq!(read(&mem_sp, 0, 64 * 1024), read(&mem_ce, 0, 64 * 1024));
    step
}

/// `cp-assist-vmsp` leaves the SVC to CP: the SVC interruption, as
/// without an assist, and the same registers and storage.
fn vmsp_passes_on(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut with, mem_with) = vmsp(program, &setup);
    let (mut without, mem_without) = cp(program, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert!(matches!(step, Step::SupervisorCall(_)), "{step:?}");
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

#[test]
fn the_vmsp_assist_leaves_every_other_instruction_to_cp() {
    // A no-op, as with CR6 bit 6 off, which is CP's own code: FREE and
    // FRET (levels 18 and 19), and ZAPSEGS, which the VM/SP line's CP
    // does not issue.
    for op in (0x00..=0x15u8).filter(|&op| matches!(op, 0x00 | 0x01 | 0x0A)) {
        let program = [0xE6, op, 0x30, 0x00, 0x40, 0x00];
        let setup = |cpu: &mut Cpu, _: &MainStorage| {
            cpu.gpr[3] = 0x4000;
            cpu.gpr[4] = 0x4800;
        };
        let (mut with, mem_with) = vmsp(&program, setup);
        let (mut off, mem_off) = vmsp(&program, |cpu, mem| {
            setup(cpu, mem);
            cpu.cr[6] = 0;
        });
        assert_eq!(with.step(&mem_with), Step::Executed, "E6{op:02X}");
        assert_eq!(off.step(&mem_off), Step::Executed, "E6{op:02X}");
        assert_eq!(with.psw, off.psw, "E6{op:02X}");
        assert_eq!(with.gpr, off.gpr, "E6{op:02X}");
        assert_eq!(
            read(&mem_with, 0, 64 * 1024),
            read(&mem_off, 0, 64 * 1024),
            "E6{op:02X}"
        );
    }
}

#[test]
fn the_vmsp_assist_links_as_ce_s() {
    let step = as_with_cp_assist(&LINK, |cpu, _| caller(cpu));
    assert_eq!(step, Step::Executed);
    // And leaves to CP what CE's leaves: a pageable module.
    vmsp_passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, 0x3D0, &MODULE.to_be_bytes());
    });
}

#[test]
fn the_vmsp_return_keeps_the_caller_s_registers_at_tempr13() {
    // R5's SVCRETJ1: R15 ASVCLIST's word, TEMPR13 and TEMPR14 (X'234',
    // X'238') the caller's R12 and R13; the rest as CE's RETURN.
    let (mut sp, mem_sp) = vmsp(&RETURN, callee);
    let (mut ce, mem_ce) = cp(&RETURN, true, callee);
    assert_eq!(sp.step(&mem_sp), Step::Executed);
    assert_eq!(ce.step(&mem_ce), Step::Executed);
    assert_eq!(sp.psw, ce.psw);
    assert_eq!((sp.gpr[15], ce.gpr[15]), (SVCLIST, 4));
    assert_eq!(
        (0..15).map(|r| sp.gpr[r]).collect::<Vec<_>>(),
        (0..15).map(|r| ce.gpr[r]).collect::<Vec<_>>()
    );
    assert_eq!(
        (word(&mem_sp, 0x234), word(&mem_sp, 0x238)),
        (PROGRAM, CALLER_SAVE)
    );
    put(&mem_sp, 0x234, &[0; 8]);
    assert_eq!(read(&mem_sp, 0, 64 * 1024), read(&mem_ce, 0, 64 * 1024));
    // What CE's leaves to CP, R5's too: a save area with an affinity.
    vmsp_passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SAVE1, &(0x0100_0000 | (PROGRAM + 2)).to_be_bytes());
    });
}

#[test]
fn the_vmsp_assist_leaves_traced_svcs_to_cp() {
    // TRAC02 on: VM/ESA's trace entry of an SVC is not CE's.
    let tracing = |mem: &MainStorage| put(mem, 0x400, &[0x40]);
    vmsp_passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        tracing(mem);
    });
    vmsp_passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        tracing(mem);
    });
    // Other tracing on, not of SVCs: assisted.
    let (mut cpu, mem) = vmsp(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, 0x400, &[0xBF]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
}

/// R5's DMKFRET: FRETX MAXSIZE,DMKFRETL, then L R15,X'10'(,R15) and
/// BR R15, the word at X'1010' the V-con of DMKFRTT ([`DMKFRTT`]). R15
/// is the E615's address, as CP's CALL leaves it ([`r5_fret`]).
const FRETX_R5: [u8; 20] = [
    0xE6, 0x15, 0x09, 0x00, 0x09, 0x50, 0x58, 0xF0, 0xF0, 0x10, 0x07, 0xFF, 0, 0, 0, 0, 0x00, 0x00,
    0x1E, 0x80,
];

/// DMKFRTT, R5's FRET in DMKFRT.
const DMKFRTT: u32 = 0x1E80;

/// [`storage`] with R15 the E615's address, and R0 and R1 the size and
/// block to give back.
fn r5_fret(size: u32, block: u32) -> impl Fn(&mut Cpu, &MainStorage) {
    move |cpu, mem| {
        storage(cpu, mem);
        cpu.gpr[15] = PROGRAM;
        cpu.gpr[0] = size;
        cpu.gpr[1] = block;
    }
}

#[test]
fn the_vmsp_freex_and_fretx_are_ce_s() {
    // A block from its subpool, and what both leave to CP (an empty
    // subpool; a FRET twice).
    for (program, size, block) in [(&FREEX[..], 2, 0), (&FREEX, 4, 0), (&FRETX_R5, 3, 0xE018)] {
        as_with_cp_assist(program, |cpu, mem| {
            r5_fret(size, block)(cpu, mem);
            put(mem, 0x400, &[0x04]);
        });
    }
}

#[test]
fn the_vmsp_fretx_leaves_r15_dmkfrtt() {
    // A block back on its subpool as CE's FRETX gives it back, but R15:
    // R5's FRET is DMKFRT's DMKFRTT, which the L R15 after the E615
    // reaches, and whose STM and LM leave its address in R15 and at
    // FREESAVE + X'3C'.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        r5_fret(3, 0x8000_E030)(cpu, mem);
        put(mem, 0x400, &[0x04]);
    };
    let (mut sp, mem_sp) = vmsp(&FRETX_R5, setup);
    let (mut ce, mem_ce) = cp(&FRETX_R5, true, setup);
    assert_eq!(sp.step(&mem_sp), Step::Executed);
    assert_eq!(ce.step(&mem_ce), Step::Executed);
    assert_eq!((sp.psw, sp.gpr[15]), (ce.psw, DMKFRTT));
    assert_eq!(ce.gpr[15], PROGRAM);
    assert_eq!(
        (word(&mem_sp, 0x2BC), word(&mem_ce, 0x2BC)),
        (DMKFRTT, PROGRAM)
    );
    assert_eq!((*sp.gpr)[..15], (*ce.gpr)[..15]);
    put(&mem_sp, 0x2BC, &PROGRAM.to_be_bytes());
    put(&mem_sp, TRACSVCR, &[0; 4]);
    assert_eq!(read(&mem_sp, 0, 64 * 1024), read(&mem_ce, 0, 64 * 1024));
    // Through another base and an index register too.
    let (mut sp, mem_sp) = vmsp(&FRETX_R5, |cpu, mem| {
        setup(cpu, mem);
        put(mem, PROGRAM + 6, &[0x58, 0xF2, 0xC0, 0x08]);
        cpu.gpr[2] = 8;
        cpu.gpr[12] = PROGRAM;
    });
    assert_eq!(sp.step(&mem_sp), Step::Executed);
    assert_eq!((sp.gpr[15], word(&mem_sp, 0x2BC)), (DMKFRTT, DMKFRTT));
    // Not an L of R15 after the E615: CP's own path, a no-op.
    for next in [[0x00, 0x00, 0x00, 0x00], [0x58, 0xE0, 0xF0, 0x10]] {
        vmsp_declines(&FRETX_R5, |cpu, mem| {
            setup(cpu, mem);
            put(mem, PROGRAM + 6, &next);
        });
    }
}

#[test]
fn the_vmsp_fretx_tests_no_low_bound() {
    // DMKFRETL's word +8 is DMKFRELO in R5's CP, and its DMKFRTT tests no
    // bound there: a block below it goes back on its subpool.
    let (mut cpu, mem) = vmsp(&FRETX_R5, |cpu, mem| {
        r5_fret(3, 0xE030)(cpu, mem);
        words(mem, FRETL + 8, &[0xE100]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, CALLER);
    assert_eq!((word(&mem, SUBTABLE), word(&mem, 0xE030)), (0xE030, 0xE000));
}

#[test]
fn the_two_cp_assists_exclude_each_other() {
    let e =
        ferrite_arch_s370::facilities(&["cp-assist".into(), "cp-assist-vmsp".into()]).unwrap_err();
    assert!(e.contains("cannot be installed together"), "{e}");
    let i = ferrite_arch_s370::facilities(&["cp-assist-vmsp".into()]).unwrap();
    assert!(i.set.contains(cp_assist_vmsp()));
}

// ---------------------------------------------------------------------
// LINK
// ---------------------------------------------------------------------

/// SVC 8.
const LINK: [u8; 2] = [0x0A, 0x08];

/// The caller's registers: R12 its base, R13 its save area, R15 the
/// module.
fn caller(cpu: &mut Cpu) {
    cpu.gpr[12] = PROGRAM;
    cpu.gpr[13] = CALLER_SAVE;
    cpu.gpr[15] = MODULE;
    cpu.gpr[0] = 0x1234_5678;
}

#[test]
fn link_calls_a_resident_module_with_a_free_save_area() {
    let (cpu, mem, step) = once(&LINK, |cpu, _| caller(cpu));
    assert_eq!(step, Step::Executed);
    // The module, with R12 its base, R13 the save area, R14 the next free
    // one (as CP's code leaves it), R15 and R0 as they were.
    assert_eq!(cpu.psw.address, MODULE);
    assert_eq!(
        [
            cpu.gpr[12],
            cpu.gpr[13],
            cpu.gpr[14],
            cpu.gpr[15],
            cpu.gpr[0]
        ],
        [MODULE, SAVE1, SAVE2, MODULE, 0x1234_5678]
    );
    // The save area: the return address, the caller's R12 and R13; the
    // chain goes on with the next one.
    assert_eq!(
        [
            word(&mem, SAVE1),
            word(&mem, SAVE1 + 4),
            word(&mem, SAVE1 + 8)
        ],
        [PROGRAM + 2, PROGRAM, CALLER_SAVE]
    );
    assert_eq!(word(&mem, SVCLIST), SAVE2);
    // cc 1, as CP's code leaves it; the PSW otherwise unchanged; nothing
    // at X'20' or X'88'; CP's tracing off, its table untouched.
    assert_eq!((cpu.psw.cc, cpu.psw.ec, cpu.psw.problem), (1, true, false));
    assert_eq!(read(&mem, 0x20, 8), [0; 8]);
    assert_eq!(read(&mem, 0x88, 4), [0; 4]);
    assert_eq!(
        (read(&mem, TRACE, 16), word(&mem, 0x14)),
        (vec![0; 16], TRACE)
    );
}

#[test]
fn link_keeps_the_save_area_pointers_as_cp_has_them() {
    // CP's pointers to its save areas have X'FF' in byte 0: R13 and the
    // chain get the words as they are.
    let (cpu, mem, _) = once(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, SVCLIST, &(0xFF00_0000 | SAVE1).to_be_bytes());
        put(mem, SAVE1, &(0xFF00_0000 | SAVE2).to_be_bytes());
    });
    assert_eq!(cpu.psw.address, MODULE);
    assert_eq!(
        [cpu.gpr[13], cpu.gpr[14], word(&mem, SVCLIST)],
        [
            0xFF00_0000 | SAVE1,
            0xFF00_0000 | SAVE2,
            0xFF00_0000 | SAVE2
        ]
    );
    assert_eq!(word(&mem, SAVE1), PROGRAM + 2);
}

#[test]
fn link_and_return_use_cp_s_prefixed_psa() {
    // CP's PSA at the prefix X'E000' (as in SPMODE, where CP runs with a
    // prefix of its own), absolute page 0 something else.
    let prefixed = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.prefix = 0xE000;
        put(mem, 0xE000, &read(mem, 0, 0x1000));
        put(mem, 0, &[0xEE; 0x1000]);
        put(mem, 0xE400, &[0x40]);
    };
    let (cpu, mem, step) = once(&LINK, |cpu, mem| {
        caller(cpu);
        prefixed(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, MODULE));
    assert_eq!(word(&mem, 0xE014), TRACE + 16);
    assert_eq!(read(&mem, 0x14, 4), [0xEE; 4]);
    let (cpu, _, step) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        prefixed(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, PROGRAM + 2));
}

#[test]
fn a_field_across_a_4k_boundary_is_left_to_cp() {
    // SVCLIST's first word across X'2000'.
    passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, 0x3E4, &0x1FFEu32.to_be_bytes());
        put(mem, 0x1FFE, &SAVE1.to_be_bytes());
    });
}

#[test]
fn link_needs_the_facility() {
    let (mut cpu, mem) = cp(&LINK, false, |cpu, _| caller(cpu));
    assert_eq!(cpu.step(&mem), Step::SupervisorCall(8));
    assert_eq!(word(&mem, SVCLIST), SAVE1);
}

#[test]
fn link_leaves_it_to_cp() {
    // No free save area; a pageable module (not below APAGCP, logically);
    // R15 with the affinity bit.
    passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, SVCLIST, &0u32.to_be_bytes());
    });
    passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        put(mem, 0x3D0, &MODULE.to_be_bytes());
    });
    passes_on(&LINK, |cpu, _| {
        caller(cpu);
        cpu.gpr[15] = 0x8000_0000 | MODULE;
    });
    // CR6 bit 6 off; the real PER mask on; the problem state.
    passes_on(&LINK, |cpu, _| {
        caller(cpu);
        cpu.cr[6] = 0;
    });
    passes_on(&LINK, |cpu, _| {
        caller(cpu);
        cpu.psw.system_mask = 0x40;
    });
    passes_on(&LINK, |cpu, _| {
        caller(cpu);
        cpu.psw.problem = true;
    });
    // SVC 8 as the target of EXECUTE.
    passes_on(&[0x44, 0x00, 0x0F, 0x00], |cpu, mem| {
        caller(cpu);
        put(mem, 0xF00, &LINK);
    });
    // Another SVC.
    passes_on(&[0x0A, 0x09], |cpu, _| caller(cpu));
}

// ---------------------------------------------------------------------
// RETURN
// ---------------------------------------------------------------------

/// SVC 12.
const RETURN: [u8; 2] = [0x0A, 0x0C];

/// The module returning: R12 its base, R13 its save area SAVE1, which
/// holds the return address X'1002' and the caller's R12 and R13; SAVE2
/// the first free one.
fn callee(cpu: &mut Cpu, mem: &MainStorage) {
    cpu.gpr[12] = MODULE;
    cpu.gpr[13] = SAVE1;
    cpu.gpr[15] = 0x0000_0004;
    for (i, w) in [PROGRAM + 2, PROGRAM, CALLER_SAVE].iter().enumerate() {
        put(mem, SAVE1 + 4 * i as u32, &w.to_be_bytes());
    }
    put(mem, SVCLIST, &SAVE2.to_be_bytes());
}

#[test]
fn return_goes_back_to_the_caller() {
    let (cpu, mem, step) = once(&RETURN, callee);
    assert_eq!(step, Step::Executed);
    // At the return address with the caller's R12 and R13; R14 the
    // previous first free save area (CP's code); R15 and the condition
    // code as the callee left them.
    assert_eq!(cpu.psw.address, PROGRAM + 2);
    assert_eq!(
        [cpu.gpr[12], cpu.gpr[13], cpu.gpr[14], cpu.gpr[15]],
        [PROGRAM, CALLER_SAVE, SAVE2, 4]
    );
    assert_eq!(cpu.psw.cc, 2);
    // The save area first on the chain again.
    assert_eq!((word(&mem, SVCLIST), word(&mem, SAVE1)), (SAVE1, SAVE2));
}

#[test]
fn return_leaves_it_to_cp() {
    // The save area with an affinity (SAVEPROC); a pageable module
    // returning.
    passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SAVE1, &(0x0100_0000 | (PROGRAM + 2)).to_be_bytes());
    });
    passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, 0x3D0, &MODULE.to_be_bytes());
    });
    // A save area in the dynamic paging area (above the low bound, below
    // the high one).
    passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SVCLIST + 12, &(SAVE1 - 0x60).to_be_bytes());
    });
    // A V=R area: a module below its end (the save area above the
    // dynamic paging area), or a save area below its end.
    passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SVCLIST + 4, &(MODULE + 0x100).to_be_bytes());
        put(mem, SVCLIST + 8, &0x2000u32.to_be_bytes());
    });
    passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        cpu.gpr[12] = 0x9000;
        put(mem, SVCLIST + 4, &(SAVE1 + 0x100).to_be_bytes());
        put(mem, SVCLIST + 8, &0xA000u32.to_be_bytes());
    });
}

#[test]
fn return_with_the_save_area_above_the_dynamic_paging_area() {
    let (cpu, _, step) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SVCLIST + 8, &0x2000u32.to_be_bytes());
        put(mem, SVCLIST + 12, &0x1000u32.to_be_bytes());
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, PROGRAM + 2));
}

#[test]
fn return_keeps_the_save_area_pointer_as_cp_has_it() {
    // R13 with X'FF' in byte 0, its address in the dynamic paging area:
    // CP compares the whole register, which is above the area's high
    // bound, and puts it on the chain as it is.
    let (cpu, mem, step) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        cpu.gpr[13] = 0xFF00_0000 | SAVE1;
        put(mem, SVCLIST + 12, &(SAVE1 - 0x60).to_be_bytes());
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, PROGRAM + 2));
    assert_eq!(word(&mem, SVCLIST), 0xFF00_0000 | SAVE1);
}

#[test]
fn return_with_the_save_area_at_a_bound_of_the_dynamic_paging_area() {
    // At the high bound (CP's BNL) or the low one (CP's BH), the other
    // bound beyond it: assisted.
    for (high, low) in [(SAVE1, SAVE1 - 0x60), (SAVE1 + 0x60, SAVE1)] {
        let (cpu, _, step) = once(&RETURN, |cpu, mem| {
            callee(cpu, mem);
            words(mem, SVCLIST + 8, &[high, low]);
        });
        assert_eq!((step, cpu.psw.address), (Step::Executed, PROGRAM + 2));
    }
}

#[test]
fn return_with_a_v_r_area_below_both() {
    // The module and the save area above the V=R area's end: assisted.
    let (cpu, _, step) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        put(mem, SVCLIST + 4, &0x2000u32.to_be_bytes());
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, PROGRAM + 2));
}

#[test]
fn link_and_return_round_trip() {
    // LINK to a module that returns at once.
    let (mut cpu, mem) = cp(&LINK, true, |cpu, mem| {
        caller(cpu);
        put(mem, MODULE, &RETURN);
    });
    let before = (cpu.gpr[12], cpu.gpr[13], word(&mem, SVCLIST));
    assert_eq!(cpu.step(&mem), Step::Executed);
    cpu.gpr[12] = MODULE;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, PROGRAM + 2);
    assert_eq!((cpu.gpr[12], cpu.gpr[13], word(&mem, SVCLIST)), before);
}

// ---------------------------------------------------------------------
// CP's trace
// ---------------------------------------------------------------------

#[test]
fn link_and_return_trace_as_cp_does() {
    let tracing = |mem: &MainStorage| put(mem, 0x400, &[0x40]);
    let (cpu, mem, _) = once(&LINK, |cpu, mem| {
        caller(cpu);
        tracing(mem);
    });
    // X'82' (CP's X'02' with the first bit of an entry of ECPS,
    // LY20-0892-4 p. 419), R15; the SVC interruption code as X'88' would
    // hold it; the SVC old PSW (the address after the SVC).
    let mut psw = Psw::from_bytes([0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x02]);
    psw.ilc = 1;
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            [0x82, 0x00, 0x50, 0x00, 0x00, 0x02, 0x00, 0x08].as_slice(),
            &psw.to_bytes()
        ]
        .concat()
    );
    assert_eq!(word(&mem, 0x14), TRACE + 16);
    let _ = cpu;
    // RETURN: the return address; the table wraps where its next entry
    // is its end exactly.
    let (_, mem, _) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        tracing(mem);
        put(mem, 0x14, &(TRACE + 48).to_be_bytes());
    });
    assert_eq!(
        read(&mem, TRACE + 48, 8),
        [0x82, 0x00, 0x10, 0x02, 0x00, 0x02, 0x00, 0x0C]
    );
    assert_eq!(word(&mem, 0x14), TRACE);
    // Past the end without meeting it exactly: no wrap.
    let (_, mem, _) = once(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        tracing(mem);
        put(mem, 0x14, &(TRACE + 56).to_be_bytes());
    });
    assert_eq!(word(&mem, 0x14), TRACE + 72);
}

// ---------------------------------------------------------------------
// The CCW translation: TRANBRNG, TRANLOCK, DECCW1, DECCW0, CCWGENRL
// ---------------------------------------------------------------------

/// The machine's tables (CR0 4K pages, 64K segments; CR1): its page 0 at
/// real X'A000', page 1 at X'B000', page 2 at X'C000', the others of
/// segment 0 invalid; segment 1 invalid.
const SEGMENTS: u32 = 0x8000;
const PAGES: u32 = 0x8040;
/// The core table (ACORETBL, X'3CC'): 16 bytes per frame.
const CORE: u32 = 0x9000;
/// The VMBLOK; its device blocks (VMDVSTRT) and the device's.
const VMBLOK: u32 = 0x4000;
const VDEV: u32 = 0x4440;
/// DMKCCW's save area (R13), its task block, the device table, the
/// IOBLOK, the table of dialed lines.
const CCWSAVE: u32 = 0x4800;
const TASK: u32 = 0x4A00;
const DEVICES: u32 = 0x4B00;
const IOB: u32 = 0x4C40;
const DIALTBL: u32 = 0x4C00;
/// The operands: CCWDATA and CCWEXITS of DECCW, GENDATA and GENEXITS of
/// CCWGENRL; CCWGENRL's address.
const CCWDATA: u32 = 0x800;
const CCWEXITS: u32 = 0x810;
const GENDATA: u32 = 0x830;
const GENEXITS: u32 = 0x840;
const GENRL: u32 = 0x1800;
/// The machine's channel program at its X'100': a read of X'50' bytes
/// into X'200' with chain command (byte 5 not zero), then a write of
/// X'20' bytes from X'300'.
const CCW0: [u8; 8] = [0x02, 0x00, 0x02, 0x00, 0x60, 0x33, 0x00, 0x50];
const CCW1: [u8; 8] = [0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x20];
/// DMKCCW's caller: the return address, its R12 and R13.
const BACK: u32 = 0x1F00;
const CALLER12: u32 = 0x1E00;

/// The `n`-th exit of DECCW and of CCWGENRL.
fn ccw_exit(n: u32) -> u32 {
    0x1100 + 0x10 * n
}

fn gen_exit(n: u32) -> u32 {
    0x1400 + 0x10 * n
}

fn byte(mem: &MainStorage, addr: u32) -> u8 {
    mem.read_u8(u64::from(addr)).unwrap()
}

fn words(mem: &MainStorage, addr: u32, w: &[u32]) {
    for (i, v) in w.iter().enumerate() {
        put(mem, addr + 4 * i as u32, &v.to_be_bytes());
    }
}

/// CP in DMKCCW (R12 its base X'1000', R13 its save area, R11 the
/// VMBLOK) translating the machine's channel program: R9 its first CCW,
/// R6 the task block's first real CCW, R7 the end of its eight. The
/// device: a DASD, not dedicated. The save area: the device block's
/// offset (SAVER8), the IOBLOK (SAVER10), the other registers of the
/// caller X'C0DE000r'; the return address and the caller's R12 and R13.
/// The device table's offsets X'200' + X'10' times the low four bits of
/// the command. At DECCW's sixth exit, NGCCW, after its TRANBRNG a BAL R14
/// to the subroutine at X'200'(12), whose first instruction is
/// ST R14,SAVREG14(R13).
fn channel(cpu: &mut Cpu, mem: &MainStorage) {
    cpu.cr[0] = 0x0080_0000;
    cpu.cr[1] = SEGMENTS;
    put(mem, SEGMENTS, &(0xF000_0000 | PAGES).to_be_bytes());
    put(mem, SEGMENTS + 4, &1u32.to_be_bytes());
    for p in 0..16u32 {
        let pte: u16 = match p {
            0..=2 => 0x00A0 + 0x10 * p as u16,
            _ => 0x0008,
        };
        put(mem, PAGES + 2 * p, &pte.to_be_bytes());
    }
    put(mem, 0x3CC, &CORE.to_be_bytes());
    words(mem, CCWDATA, &[CORE, GENRL]);
    words(mem, GENDATA, &[CORE, DIALTBL]);
    for n in 0..6 {
        words(mem, CCWEXITS + 4 * n, &[ccw_exit(n)]);
    }
    put(mem, ccw_exit(5) + 6, &[0x45, 0xE0, 0xC2, 0x00]);
    put(mem, PROGRAM + 0x200, &[0x50, 0xE0, 0xD0, 0x5C]);
    for n in 0..13 {
        words(mem, GENEXITS + 4 * n, &[gen_exit(n)]);
    }
    words(mem, VMBLOK + 0x20, &[0x4400]);
    let saved: Vec<u32> = (0..12)
        .map(|r| match r {
            8 => VDEV - 0x4400,
            10 => IOB,
            _ => 0xC0DE_0000 | r,
        })
        .collect();
    words(mem, CCWSAVE, &[BACK, CALLER12, CALLER_SAVE]);
    words(mem, CCWSAVE + 0x10, &saved);
    words(mem, CCWSAVE + 0x44, &[TASK]);
    words(mem, CCWSAVE + 0x50, &[DEVICES]);
    words(mem, CCWSAVE + 0x58, &[TASK]);
    for i in 0..16u32 {
        put(
            mem,
            DEVICES + 2 * i,
            &(0x200 + 0x10 * i as u16).to_be_bytes(),
        );
    }
    words(mem, TASK + 4, &[0x100]);
    put(mem, VDEV + 4, &[0x04, 0x00, 0x00, 0x00]);
    words(mem, IOB + 0x20, &[0x3000_0000]);
    put(mem, 0xA100, &CCW0);
    put(mem, 0xA108, &CCW1);
    cpu.gpr[6] = TASK + 0x10;
    cpu.gpr[7] = TASK + 0x50;
    cpu.gpr[9] = 0x100;
    cpu.gpr[11] = VMBLOK;
    cpu.gpr[12] = PROGRAM;
    cpu.gpr[13] = CCWSAVE;
}

/// One step that completes, from `setup` after [`dmkccw_site`].
fn assisted(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(program, |cpu, mem| {
        dmkccw_site(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(step, Step::Executed);
    (cpu, mem)
}

/// The instruction is a no-op, from `setup` after [`dmkccw_site`]: CP's own
/// code after it runs, nothing changed.
fn declines(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut cpu, mem) = cp(program, true, |cpu, mem| {
        dmkccw_site(cpu, mem);
        setup(cpu, mem);
    });
    let (gpr, cc, before) = (*cpu.gpr, cpu.psw.cc, read(&mem, 0, 64 * 1024));
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, PROGRAM + 6);
    assert_eq!((*cpu.gpr, cpu.psw.cc), (gpr, cc));
    assert!(read(&mem, 0, 64 * 1024) == before, "storage changed");
}

/// TRANBRNG and TRANLOCK ACORETBL,X'100'(12).
const TRANBRNG: [u8; 6] = [0xE6, 0x08, 0x03, 0xCC, 0xC1, 0x00];
const TRANLOCK: [u8; 6] = [0xE6, 0x09, 0x03, 0xCC, 0xC1, 0x00];

#[test]
fn tranbrng_gives_the_real_address_at_its_exit() {
    let (cpu, mem) = assisted(&TRANBRNG, |cpu, _| {
        cpu.gpr[1] = 0xFF00_1234;
        cpu.gpr[15] = 0x77;
        cpu.psw.cc = 3;
        cpu.psw.program_mask = 5;
    });
    // The machine's X'1234' at real X'B234'; on at the exit, past CP's
    // BAL to its subroutine and the caller's test, with cc 0 and R14 the
    // BAL's link word (ILC 2, the cc and program mask before, the address
    // after the BAL; also in SAVREG14), as the subroutine leaves them; R15
    // as it was, and not at TEMPR15 without a shared system. No frame
    // locked.
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.psw.cc),
        (PROGRAM + 0x100, 0xB234, 0)
    );
    let link = 0xB500_0000 | (PROGRAM + 10);
    assert_eq!(
        (cpu.gpr[14], word(&mem, CCWSAVE + 0x5C), cpu.gpr[15]),
        (link, link, 0x77)
    );
    assert_eq!(word(&mem, 0x23C), 0);
    assert_eq!(read(&mem, CORE + 0xB0, 16), [0; 16]);
    assert_eq!(read(&mem, 0x248, 16), [0; 16]);
}

#[test]
fn tranlock_also_locks_the_frame() {
    let regs = |cpu: &mut Cpu| {
        cpu.gpr[1] = 0x1234;
        cpu.gpr[3] = 0x3333_3333;
        cpu.gpr[4] = 0x4444_4444;
        cpu.gpr[5] = 0x5555_5555;
    };
    // Not locked (a count left from before): count 1, the lock flag on;
    // R2-R5 at BALR2, R15 zero, cc 0, as DMKPTRLK leaves them.
    let (cpu, mem) = assisted(&TRANLOCK, |cpu, mem| {
        regs(cpu);
        cpu.gpr[15] = 0x77;
        words(mem, CORE + 0xB4, &[7]);
        put(mem, CORE + 0xB8, &[0x02]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.gpr[15], cpu.psw.cc),
        (PROGRAM + 0x100, 0xB234, 0, 0)
    );
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)),
        (1, 0x82)
    );
    assert_eq!(
        [
            word(&mem, 0x248),
            word(&mem, 0x24C),
            word(&mem, 0x250),
            word(&mem, 0x254)
        ],
        [0xB234, 0x3333_3333, 0x4444_4444, 0x5555_5555]
    );
    assert_eq!(
        (cpu.gpr[14], word(&mem, 0x23C)),
        (0xA000_0000 | (PROGRAM + 10), 0)
    );
    // Locked already: one more.
    let (_, mem) = assisted(&TRANLOCK, |cpu, mem| {
        regs(cpu);
        words(mem, CORE + 0xB4, &[3]);
        put(mem, CORE + 0xB8, &[0x80]);
    });
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)),
        (4, 0x80)
    );
}

#[test]
fn tranbrng_with_a_shared_system_and_a_private_frame() {
    // VMSHR on, the frame not shared (CP's CCWCHKSH keeps R15 at
    // TEMPR15); or a shared frame without VMSHR.
    let (cpu, mem) = assisted(&TRANBRNG, |cpu, mem| {
        cpu.gpr[1] = 0x1234;
        cpu.gpr[15] = 0x77;
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CORE + 0xB8, &[0xF7]);
    });
    assert_eq!(cpu.psw.address, PROGRAM + 0x100);
    assert_eq!((word(&mem, 0x23C), cpu.gpr[15]), (0x77, 0x77));
    let (cpu, _) = assisted(&TRANLOCK, |cpu, mem| {
        cpu.gpr[1] = 0x1234;
        put(mem, VMBLOK + 0x5A, &[0xBF]);
        put(mem, CORE + 0xB8, &[0x08]);
    });
    assert_eq!(cpu.psw.address, PROGRAM + 0x100);
    // TRANLOCK calls CCWCHKSH after DMKPTRLK, which leaves R15 zero: zero
    // at TEMPR15 and in R15.
    let (cpu, mem) = assisted(&TRANLOCK, |cpu, mem| {
        cpu.gpr[1] = 0x1234;
        cpu.gpr[15] = 0x77;
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CORE + 0xB8, &[0xF7]);
    });
    assert_eq!(
        (cpu.psw.address, word(&mem, 0x23C), cpu.gpr[15]),
        (PROGRAM + 0x100, 0, 0)
    );
}

/// The site of TRANBRNG and TRANLOCK in DMKCCW, VM/370 CE's and the VM/SP
/// line's, after [`channel`]: a BAL R14 to its subroutine at X'200'(12).
fn dmkccw_site(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    put(mem, PROGRAM + 6, &[0x45, 0xE0, 0xC2, 0x00]);
}

/// BALR15, the PSA's byte that DMKPTRLK's first lines set on the VM/SP
/// line.
const BALR15: u32 = 0x27C;

#[test]
fn the_vmsp_tranbrng_and_tranlock_are_ce_s_at_dmkccw_s_sites() {
    let regs = |cpu: &mut Cpu| {
        cpu.gpr[1] = 0xFF00_1234;
        cpu.gpr[3] = 0x3333_3333;
        cpu.gpr[15] = 0x77;
        cpu.psw.cc = 3;
        cpu.psw.program_mask = 5;
    };
    // Without and with a shared system (VMSHR), a private and a shared
    // frame; pages not resident, which are CP's.
    let cases = [
        (0x1234, 0x00, 0x00),
        (0x1234, 0x00, 0x80),
        (0x1234, 0x40, 0xF5),
        (0x1234, 0xBF, 0x08),
        (0x1234, 0x40, 0x08),
        (0x3000, 0x00, 0x00),
        (0x1_0000, 0x00, 0x00),
    ];
    for (address, vmshr, flags) in cases {
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            dmkccw_site(cpu, mem);
            regs(cpu);
            cpu.gpr[1] = 0xFF00_0000 | address;
            put(mem, VMBLOK + 0x5A, &[vmshr]);
            put(mem, CORE + 0xB8, &[flags]);
        };
        as_with_cp_assist(&TRANBRNG, setup);
        // TRANLOCK with DMKPTRLK's first lines as well: BALR15 zero for
        // the frame below APAGCP, X'FF' for one at or above it.
        for (apagcp, balr15) in [(0x00FF_FFFFu32, 0x00), (0xB235, 0x00), (0xB234, 0xFF)] {
            compared(
                &TRANLOCK,
                |cpu, mem| {
                    setup(cpu, mem);
                    put(mem, 0x3D0, &apagcp.to_be_bytes());
                },
                |_, mem| {
                    let locked = word(mem, CORE + 0xB4) != 0;
                    assert_eq!(byte(mem, BALR15), if locked { balr15 } else { 0 });
                    put(mem, BALR15, &[0]);
                },
            );
        }
    }
}

#[test]
fn the_vmsp_tranlock_does_not_lock_a_frame_cp_owns_below_apagcp() {
    // CORCP below APAGCP, which DMKPTRLK's first lines take round the
    // lock to PTRLKXIT: nothing locked, R2-R5 at BALR2, BALR15 zero, R15
    // zero, and on as after a lock.
    let (mut cpu, mem) = vmsp(&TRANLOCK, |cpu, mem| {
        dmkccw_site(cpu, mem);
        cpu.gpr[1] = 0x1234;
        cpu.gpr[3] = 0x3333_3333;
        cpu.gpr[15] = 0x77;
        put(mem, BALR15, &[0xEE]);
        words(mem, CORE + 0xB4, &[7]);
        put(mem, CORE + 0xB8, &[0x02]);
        put(mem, VMBLOK + 0x5A, &[0x40]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.gpr[15], cpu.psw.cc),
        (PROGRAM + 0x100, 0xB234, 0, 0)
    );
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)),
        (7, 0x02)
    );
    assert_eq!(
        (word(&mem, 0x248), word(&mem, 0x24C), byte(&mem, BALR15)),
        (0xB234, 0x3333_3333, 0)
    );
    // With a shared system, CCWCHKSH's TEMPR15 zero too.
    assert_eq!(word(&mem, 0x23C), 0);
    // At or above APAGCP the flag is not looked at.
    let (mut cpu, mem) = vmsp(&TRANLOCK, |cpu, mem| {
        dmkccw_site(cpu, mem);
        cpu.gpr[1] = 0x1234;
        put(mem, 0x3D0, &0xB000u32.to_be_bytes());
        put(mem, CORE + 0xB8, &[0x02]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.address, byte(&mem, CORE + 0xB8), byte(&mem, BALR15)),
        (PROGRAM + 0x100, 0x82, 0xFF)
    );
}

#[test]
fn tranbrng_and_tranlock_leave_sites_that_are_not_dmkccw_s_to_cp() {
    // As the VM/SP line's CPs have them in DMKDGD and DMKDGF: a BAL R5
    // after the instruction; a BAL R14 to a subroutine that keeps R14 in a
    // word of its module; no BAL. R13 is no save area there but any
    // address, here one of the machine's: nothing is stored from it, with
    // either assist (`declines` compares all of storage).
    let sites = [
        ([0x45, 0x50, 0xC2, 0x00], [0x50, 0xE0, 0xD0, 0x5C]),
        ([0x45, 0xE0, 0xC2, 0x00], [0x50, 0xE0, 0xC3, 0x00]),
        ([0x47, 0xF0, 0xC2, 0x00], [0x50, 0xE0, 0xD0, 0x5C]),
    ];
    for program in [TRANBRNG, TRANLOCK] {
        for (bal, first) in sites {
            let setup = |cpu: &mut Cpu, mem: &MainStorage| {
                channel(cpu, mem);
                cpu.gpr[1] = 0x1234;
                cpu.gpr[13] = 0x3580;
                put(mem, PROGRAM + 6, &bal);
                put(mem, PROGRAM + 0x200, &first);
            };
            declines(&program, setup);
            vmsp_declines(&program, setup);
        }
    }
}

#[test]
fn tranbrng_and_tranlock_leave_it_to_cp() {
    for program in [TRANBRNG, TRANLOCK] {
        // The page not resident; the segment invalid; beyond the segment
        // table.
        for address in [0x3000, 0x1_0000, 0x10_0000] {
            declines(&program, |cpu, _| cpu.gpr[1] = address);
        }
        // A shared system and a shared frame.
        declines(&program, |cpu, mem| {
            cpu.gpr[1] = 0x1234;
            put(mem, VMBLOK + 0x5A, &[0x40]);
            put(mem, CORE + 0xB8, &[0x08]);
        });
        // The page in a frame above 16M (extended real addressing; the
        // frame 32M above X'B000').
        declines(&program, |cpu, mem| {
            cpu.gpr[1] = 0x1234;
            put(mem, PAGES + 2, &[0x00, 0xB4]);
        });
        // The real PER mask on; CR6 bit 6 off.
        declines(&program, |cpu, _| {
            cpu.gpr[1] = 0x1234;
            cpu.psw.system_mask = 0x40;
        });
        declines(&program, |cpu, _| {
            cpu.gpr[1] = 0x1234;
            cpu.cr[6] = 0;
        });
    }
}

/// DECCW1 and DECCW0 CCWDATA,CCWEXITS.
const DECCW1: [u8; 6] = [0xE6, 0x0C, 0x08, 0x00, 0x08, 0x10];
const DECCW0: [u8; 6] = [0xE6, 0x04, 0x08, 0x00, 0x08, 0x10];

#[test]
fn deccw1_decodes_the_first_ccw() {
    let (cpu, mem) = assisted(&DECCW1, |_, _| {});
    // On at DMKCCW's base plus the device table's offset for a read:
    // R1 the data address, R2 CCWGENRL, R3 the CCW's first word, R4 the
    // count less one, R8 the device block, R14 twice the command's low
    // four bits, R15 the offset; R6 and R9 as they were.
    assert_eq!(cpu.psw.address, PROGRAM + 0x220);
    assert_eq!(
        [1, 2, 3, 4, 6, 8, 9, 14, 15].map(|r| cpu.gpr[r]),
        [
            0x200,
            GENRL,
            0x0200_0200,
            0x4F,
            TASK + 0x10,
            VDEV,
            0x100,
            4,
            0x220
        ]
    );
    // The real CCW, CP's marks (byte 5) zero; the current command and
    // flags (chain data and chain command only).
    assert_eq!(
        read(&mem, TASK + 0x10, 8),
        [0x02, 0x00, 0x02, 0x00, 0x60, 0x00, 0x00, 0x50]
    );
    assert_eq!(read(&mem, CCWSAVE + 0x0C, 4), [0, 0, 0x02, 0x40]);
    // cc 1 (CP's N of the count); CP's TRANBRNG at the sixth exit left the
    // link of its BAL in SAVREG14 (the cc before), R15 not at TEMPR15
    // without a shared system.
    assert_eq!(cpu.psw.cc, 1);
    assert_eq!(word(&mem, CCWSAVE + 0x5C), 0xA000_0000 | (ccw_exit(5) + 10));
    assert_eq!(word(&mem, 0x23C), 0);
}

#[test]
fn deccw_whose_tranbrng_is_not_at_dmkccw_s_site_is_left_to_cp() {
    // The link word DECCW stores for the TRANBRNG at its sixth exit, and
    // DECCW's own fields from R13: nothing is stored where no BAL R14
    // follows it, or its subroutine does not keep R14 in the save area.
    for program in [DECCW1, DECCW0] {
        for (bal, first) in [
            ([0x45, 0x50, 0xC2, 0x00], [0x50, 0xE0, 0xD0, 0x5C]),
            ([0x45, 0xE0, 0xC2, 0x00], [0x50, 0xE0, 0xC3, 0x00]),
        ] {
            let setup = |cpu: &mut Cpu, mem: &MainStorage| {
                channel(cpu, mem);
                put(mem, ccw_exit(5) + 6, &bal);
                put(mem, PROGRAM + 0x200, &first);
            };
            declines(&program, setup);
            vmsp_declines(&program, setup);
        }
    }
}

#[test]
fn deccw_with_a_negative_device_table_offset() {
    // CP's LH: the offset sign-extended, the branch before DMKCCW's base.
    let (cpu, _) = assisted(&DECCW1, |_, mem| {
        put(mem, DEVICES + 4, &0xFF00u16.to_be_bytes());
    });
    assert_eq!(
        (cpu.gpr[15], cpu.psw.address),
        (0xFFFF_FF00, PROGRAM - 0x100)
    );
}

#[test]
fn deccw0_decodes_the_next_ccw() {
    let (cpu, mem) = assisted(&DECCW0, |_, mem| {
        put(mem, CCWSAVE + 0x0C, &[0xEE, 0xEE, 0x02, 0x40]);
    });
    // R9 and R6 on by 8; the current command and flags became the
    // previous ones; a write.
    assert_eq!(
        [cpu.gpr[9], cpu.gpr[6], cpu.gpr[1], cpu.gpr[4]],
        [0x108, TASK + 0x18, 0x300, 0x1F]
    );
    assert_eq!(read(&mem, CCWSAVE + 0x0C, 4), [0x02, 0x40, 0x01, 0x00]);
    assert_eq!(read(&mem, TASK + 0x18, 8), CCW1);
    assert_eq!(cpu.psw.address, PROGRAM + 0x210);
    // The link in SAVREG14 with the cc of CP's CLR of R6 + 8 with R7.
    assert_eq!(word(&mem, CCWSAVE + 0x5C), 0x9000_0000 | (ccw_exit(5) + 10));
}

#[test]
fn deccw0_without_room_in_the_task_block() {
    // The next real CCW would end beyond R7: the second exit, R6 and R9
    // on by 8, R1 as it was; R14 R6 + 8, R15 the current command and
    // flags (CP's LH), cc 2 (its CLR).
    let (cpu, mem) = assisted(&DECCW0, |cpu, mem| {
        cpu.gpr[1] = 0x1111;
        cpu.gpr[7] = TASK + 0x1F;
        put(mem, CCWSAVE + 0x0E, &[0x82, 0x40]);
    });
    assert_eq!(
        [cpu.psw.address, cpu.gpr[6], cpu.gpr[9], cpu.gpr[1]],
        [ccw_exit(1), TASK + 0x18, 0x108, 0x1111]
    );
    assert_eq!(
        (cpu.gpr[14], cpu.gpr[15], cpu.psw.cc),
        (TASK + 0x20, 0xFFFF_8240, 2)
    );
    assert_eq!(read(&mem, TASK + 0x18, 8), [0; 8]);
    // Ending at R7 exactly fits (cc 0 in the link).
    let (cpu, mem) = assisted(&DECCW0, |cpu, _| cpu.gpr[7] = TASK + 0x20);
    assert_eq!(cpu.psw.address, PROGRAM + 0x210);
    assert_eq!(word(&mem, CCWSAVE + 0x5C), 0x8000_0000 | (ccw_exit(5) + 10));
}

#[test]
fn deccw_after_chain_data() {
    let chained = |mem: &MainStorage| put(mem, CCWSAVE + 0x0C, &[0x0A, 0x80, 0x02, 0x40]);
    // A TIC: command X'18' in the real CCW, the third exit; the current
    // command and flags as they were.
    let (cpu, mem) = assisted(&DECCW1, |_, mem| {
        chained(mem);
        put(mem, 0xA100, &[0x48, 0x00, 0x01, 0x10, 0, 0, 0, 0]);
    });
    assert_eq!(
        [cpu.psw.address, cpu.gpr[1], cpu.gpr[2], cpu.gpr[4]],
        [ccw_exit(2), 0x110, GENRL, 0]
    );
    // R14 the command's low four bits, cc 0 (CP's CL with 8).
    assert_eq!((cpu.gpr[14], cpu.psw.cc), (8, 0));
    assert_eq!(byte(&mem, TASK + 0x10), 0x18);
    assert_eq!(read(&mem, CCWSAVE + 0x0E, 2), [0x02, 0x40]);
    // Another CCW in the task block's first slot: the previous command;
    // the current one stays, and with it the device table's offset.
    let (cpu, mem) = assisted(&DECCW1, |_, mem| {
        chained(mem);
        put(mem, 0xA100, &CCW1);
    });
    assert_eq!(byte(&mem, TASK + 0x10), 0x0A);
    assert_eq!(cpu.gpr[3], 0x0A00_0300);
    assert_eq!(read(&mem, CCWSAVE + 0x0E, 2), [0x02, 0x00]);
    assert_eq!(cpu.psw.address, PROGRAM + 0x220);
    // In a later slot: command zero.
    let (cpu, mem) = assisted(&DECCW1, |cpu, mem| {
        chained(mem);
        put(mem, 0xA100, &CCW1);
        cpu.gpr[6] = TASK + 0x18;
    });
    assert_eq!((byte(&mem, TASK + 0x18), cpu.gpr[3]), (0, 0x0000_0300));
}

#[test]
fn deccw_when_the_ccw_s_page_is_not_resident_or_shared() {
    // The CCW's page not resident, its segment invalid, beyond the
    // segment table: the sixth exit (CP's TRANBRNG site), R1 = R9, R14,
    // R15 and the cc as they were.
    for address in [0x3000, 0x1_0000, 0x10_0000] {
        let (cpu, mem) = assisted(&DECCW1, |cpu, _| {
            cpu.gpr[9] = address;
            cpu.gpr[14] = 0x1414;
            cpu.gpr[15] = 0x1515;
        });
        assert_eq!((cpu.psw.address, cpu.gpr[1]), (ccw_exit(5), address));
        assert_eq!((cpu.gpr[14], cpu.gpr[15], cpu.psw.cc), (0x1414, 0x1515, 2));
        assert_eq!(read(&mem, TASK + 0x10, 8), [0; 8]);
    }
    let (cpu, _) = assisted(&DECCW1, |_, mem| {
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CORE + 0xA8, &[0x08]);
    });
    assert_eq!(cpu.psw.address, ccw_exit(5));
    // A shared frame without a shared system: on.
    let (cpu, _) = assisted(&DECCW1, |_, mem| put(mem, CORE + 0xA8, &[0x08]));
    assert_eq!(cpu.psw.address, PROGRAM + 0x220);
    // A shared system, the page private: on, R15 kept at TEMPR15.
    let (cpu, mem) = assisted(&DECCW1, |cpu, mem| {
        cpu.gpr[15] = 0x1515;
        put(mem, VMBLOK + 0x5A, &[0x40]);
    });
    assert_eq!(cpu.psw.address, PROGRAM + 0x220);
    assert_eq!(word(&mem, 0x23C), 0x1515);
}

#[test]
fn deccw_with_a_data_address_that_cannot_be_translated() {
    // Its segment invalid or beyond the table: the fourth exit, R14 as
    // LRA leaves it. Its page invalid: on as usual (CCWGENRL's case).
    let data = |address: u32| {
        move |_: &mut Cpu, mem: &MainStorage| {
            let mut ccw = CCW0;
            ccw[1..4].copy_from_slice(&address.to_be_bytes()[1..]);
            put(mem, 0xA100, &ccw);
        }
    };
    let (cpu, _) = assisted(&DECCW1, data(0x1_0000));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[14], cpu.psw.cc),
        (ccw_exit(3), SEGMENTS + 4, 1)
    );
    let (cpu, _) = assisted(&DECCW1, data(0x20_0000));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (ccw_exit(3), 3));
    // After chain data, R15 the task block's first real CCW (CP's
    // CHOOSEOP).
    let (cpu, _) = assisted(&DECCW1, |cpu, mem| {
        data(0x1_0000)(cpu, mem);
        put(mem, CCWSAVE + 0x0D, &[0x80]);
    });
    assert_eq!((cpu.psw.address, cpu.gpr[15]), (ccw_exit(3), TASK + 0x10));
    let (cpu, _) = assisted(&DECCW1, data(0x3000));
    assert_eq!((cpu.psw.address, cpu.gpr[1]), (PROGRAM + 0x220, 0x3000));
}

#[test]
fn deccw_with_a_count_of_zero() {
    // A TIC: the fifth exit (cc 0 of CP's CL of R14 with 16); another
    // command: the first, cc 1 or 2 by it. R15 the device table's offset.
    let (cpu, _) = assisted(&DECCW1, |_, mem| {
        put(mem, 0xA100, &[0x08, 0x00, 0x01, 0x10, 0, 0, 0, 0]);
    });
    assert_eq!(
        (
            cpu.psw.address,
            cpu.gpr[4],
            cpu.gpr[14],
            cpu.gpr[15],
            cpu.psw.cc
        ),
        (ccw_exit(4), 0xFFFF_FFFF, 16, 0x280, 0)
    );
    let (cpu, _) = assisted(&DECCW1, |_, mem| {
        put(mem, 0xA100, &[0x02, 0x00, 0x02, 0x00, 0, 0, 0, 0]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.gpr[1], cpu.psw.cc),
        (ccw_exit(0), 0x200, 1)
    );
    let (cpu, _) = assisted(&DECCW1, |_, mem| {
        put(mem, 0xA100, &[0x0E, 0x00, 0x02, 0x00, 0, 0, 0, 0]);
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (ccw_exit(0), 2));
}

/// CCWGENRL GENDATA,GENEXITS.
const CCWGENRL: [u8; 6] = [0xE6, 0x0F, 0x08, 0x30, 0x08, 0x40];

/// The read decoded: R1 its data address, R4 the count less one, R6 the
/// real CCW (no IDA, CP's marks zero), R9 the virtual CCW; no chaining.
fn generic(cpu: &mut Cpu, mem: &MainStorage) {
    cpu.gpr[1] = 0x200;
    cpu.gpr[4] = 0x4F;
    put(
        mem,
        TASK + 0x10,
        &[0x02, 0x00, 0x02, 0x00, 0x20, 0x00, 0x00, 0x50],
    );
}

fn general(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    assisted(&CCWGENRL, |cpu, mem| {
        generic(cpu, mem);
        setup(cpu, mem);
    })
}

#[test]
fn ccwgenrl_ends_the_translation_with_dmkccw_s_exit() {
    let (cpu, mem) = general(|_, _| {});
    // The data area's frame locked; its real address and RCWIO in the
    // real CCW; DMKPTRLK's R2-R5 at BALR2.
    assert_eq!(
        (word(&mem, CORE + 0xA4), byte(&mem, CORE + 0xA8)),
        (1, 0x80)
    );
    assert_eq!(
        read(&mem, TASK + 0x10, 8),
        [0x02, 0x00, 0xA2, 0x00, 0x20, 0x80, 0x00, 0x50]
    );
    assert_eq!(word(&mem, 0x248), 0xA200);
    // The task block's counts of virtual and real CCWs; the IOBLOK's CAW
    // at its first real CCW, its key kept.
    assert_eq!(read(&mem, TASK + 8, 4), [0, 1, 0, 1]);
    assert_eq!(word(&mem, IOB + 0x20), 0x3000_0000 | (TASK + 0x10));
    // DMKCCW's EXIT: R0-R11 from its save area, RETURN to its caller
    // with its R12 and R13, the save area free again; R15 the first real
    // CCW's address, cc 0 (a DASD without an ISAM read), as CP's path has
    // them at its SVC 12; CP's CCWCHKSH kept R15 (zero from DMKPTRLK) at
    // TEMPR15.
    assert_eq!(cpu.psw.address, BACK);
    for r in [0, 1, 2, 3, 4, 5, 6, 7, 9, 11] {
        assert_eq!(cpu.gpr[r], 0xC0DE_0000 | r as u32);
    }
    assert_eq!(
        [8, 10, 12, 13, 14, 15].map(|r| cpu.gpr[r]),
        [
            VDEV - 0x4400,
            IOB,
            CALLER12,
            CALLER_SAVE,
            SAVE1,
            TASK + 0x10
        ]
    );
    assert_eq!(word(&mem, 0x23C), 0);
    assert_eq!((word(&mem, SVCLIST), word(&mem, CCWSAVE)), (CCWSAVE, SAVE1));
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn ccwgenrl_traces_its_return_as_cp_s_exit() {
    let (_, mem) = general(|_, mem| put(mem, 0x400, &[0x40]));
    // The SVC 12 at the EXIT's LM + 4: its old PSW at the EXIT + 6, cc 0.
    let mut psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0, 0]);
    psw.address = gen_exit(10) + 6;
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            [0x82, 0x00, 0x1F, 0x00, 0x00, 0x02, 0x00, 0x0C].as_slice(),
            &psw.to_bytes()
        ]
        .concat()
    );
}

#[test]
fn ccwgenrl_cc_at_the_exit_by_the_device_class() {
    // A dedicated 3277 or 3278: cc 2, by the class compared with a DASD's;
    // a special device: cc 1.
    for (class, cc) in [(0x40, 2), (0x80, 2), (0x08, 2), (0x02, 1)] {
        let (cpu, _) = general(|_, mem| put(mem, VDEV + 4, &[class, 0x04, 0x01]));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (BACK, cc), "{class:02X}");
    }
    let (cpu, _) = general(|_, mem| put(mem, VDEV + 4, &[0x40, 0x01, 0x01]));
    assert_eq!(cpu.psw.address, BACK);
}

#[test]
fn ccwgenrl_where_the_data_area_needs_cp() {
    // IDA: the first exit (cc 3, CP's TM), nothing locked, R14 as it was.
    let (cpu, mem) = general(|cpu, mem| {
        cpu.gpr[14] = 0x1414;
        put(mem, TASK + 0x14, &[0x04]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, cpu.gpr[14]),
        (gen_exit(0), 3, 0x1414)
    );
    assert_eq!(word(&mem, CORE + 0xA4), 0);
    // The data area crosses a page (also where its end wraps in 24
    // bits): the second exit, R0 and R2 the two pages, the cc of CP's
    // CLR of them.
    let (cpu, _) = general(|cpu, _| cpu.gpr[1] = 0xFF0);
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[0],
            cpu.gpr[2],
            u32::from(cpu.psw.cc)
        ],
        [gen_exit(1), 0, 0x1000, 1]
    );
    let (cpu, _) = general(|cpu, _| cpu.gpr[1] = 0xFF_FFF0);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(1), 2));
    // Its page not resident: the third exit, R2 and the cc as LRA leaves
    // them.
    let (cpu, mem) = general(|cpu, _| {
        cpu.gpr[1] = 0x3000;
        cpu.psw.cc = 0;
    });
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.psw.cc),
        (gen_exit(2), PAGES + 6, 2)
    );
    let (cpu, _) = general(|cpu, _| cpu.gpr[1] = 0x1_0000);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(2), 1));
    assert_eq!(read(&mem, CORE + 0xA0, 16), [0; 16]);
    // A shared page: the fourth exit, locked and stored; R14 the link of
    // CP's BAL to CCWCHKSH (E60F + X'4C', cc 1, the program mask).
    let (cpu, mem) = general(|cpu, mem| {
        cpu.psw.program_mask = 0xC;
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CORE + 0xA8, &[0x08]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.psw.cc),
        (gen_exit(3), 0xA200, 3)
    );
    assert_eq!(cpu.gpr[14], 0x9C00_0000 | (PROGRAM + 0x4C));
    assert_eq!(read(&mem, TASK + 0x11, 5), [0x00, 0xA2, 0x00, 0x20, 0x80]);
    assert_eq!(byte(&mem, CORE + 0xA8), 0x88);
    // A shared real CCW: RCWIO off again.
    let (cpu, mem) = general(|_, mem| put(mem, TASK + 0x15, &[0x01]));
    assert_eq!((cpu.psw.address, byte(&mem, TASK + 0x15)), (BACK, 0x01));
}

#[test]
fn ccwgenrl_where_the_ccw_needs_cp() {
    // Sense bytes to present: the fifth exit, CP's BAL R10 to its
    // CLRSENSE, with R8 and R10 as they were, cc 0 (or 1 where CP's NI
    // took RCWIO off a shared real CCW).
    let regs = |cpu: &mut Cpu| {
        cpu.gpr[8] = 0x8888;
        cpu.gpr[10] = 0x1010;
    };
    let (cpu, _) = general(|cpu, mem| {
        regs(cpu);
        put(mem, VDEV + 7, &[0x01]);
    });
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[8],
            cpu.gpr[10],
            u32::from(cpu.psw.cc)
        ],
        [gen_exit(4), 0x8888, 0x1010, 0]
    );
    let (cpu, _) = general(|_, mem| {
        put(mem, VDEV + 7, &[0x01]);
        put(mem, TASK + 0x15, &[0x01]);
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(4), 1));
    // A shared system (the frame private): the twelfth, CP's BAL R10 to
    // CCSHRSEG, after CLRSENSE: R8 the device block, R10 its link, cc 0;
    // R15 (zero) kept at TEMPR15 by CCWCHKSH.
    let (cpu, mem) = general(|cpu, mem| {
        regs(cpu);
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, TASK + 0x15, &[0x01]);
        put(mem, 0x23C, &[0xEE; 4]);
    });
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[8],
            cpu.gpr[10],
            u32::from(cpu.psw.cc)
        ],
        [gen_exit(11), VDEV, 0x9000_0000 | (gen_exit(4) + 4), 0]
    );
    assert_eq!((cpu.gpr[15], word(&mem, 0x23C)), (0, 0));
    // Chaining, a forward TIC or a suppressed command before: the sixth,
    // with the cc of CP's TM of the pair of flags (1 one of them, 3 both).
    for (at, flag, cc) in [
        (0x0F, 0x40, 1),
        (0x0F, 0x80, 1),
        (0x0F, 0xC1, 3),
        (0x0D, 0x01, 1),
        (0x0D, 0x04, 1),
        (0x0D, 0x05, 3),
    ] {
        let (cpu, mem) = general(|_, mem| put(mem, CCWSAVE + at, &[flag]));
        assert_eq!(
            (cpu.psw.address, cpu.psw.cc),
            (gen_exit(5), cc),
            "{at:X} {flag:02X}"
        );
        // R10 the link of CP's BAL to CCSHRSEG, R14 that to CCWCHKSH.
        assert_eq!(
            [cpu.gpr[10], cpu.gpr[14], cpu.gpr[15]],
            [
                0x8000_0000 | (gen_exit(11) + 4),
                0x9000_0000 | (PROGRAM + 0x4C),
                0
            ]
        );
        assert_eq!(read(&mem, TASK + 8, 4), [0; 4]);
    }
    let (cpu, _) = general(|_, mem| put(mem, CCWSAVE + 0x0D, &[0x3A]));
    assert_eq!(cpu.psw.address, BACK);
    // A new task block, a TIC to process: the seventh and eighth, after
    // the counts, R10 the task block.
    let (cpu, mem) = general(|_, mem| put(mem, CCWSAVE + 0x42, &[0x40]));
    assert_eq!((cpu.psw.address, cpu.gpr[10]), (gen_exit(6), TASK));
    // R14 the first real CCW's address, R15 the count of real ones; cc 3
    // (CP's TM of the single bit).
    assert_eq!((cpu.gpr[14], cpu.gpr[15], cpu.psw.cc), (TASK + 0x10, 1, 3));
    assert_eq!(read(&mem, TASK + 8, 4), [0, 1, 0, 1]);
    assert_eq!(word(&mem, IOB + 0x20), 0x3000_0000);
    let (cpu, _) = general(|_, mem| put(mem, CCWSAVE + 0x41, &[0x02]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(7), 3));
}

#[test]
fn ccwgenrl_where_the_device_needs_cp() {
    // A dialed line (the device table of dialed lines): the ninth exit,
    // after the CAW.
    let (cpu, mem) = general(|_, mem| words(mem, CCWSAVE + 0x50, &[DIALTBL]));
    assert_eq!((cpu.psw.address, cpu.gpr[10]), (gen_exit(8), IOB));
    assert_eq!(
        (cpu.gpr[14], cpu.gpr[15], cpu.psw.cc),
        (TASK + 0x10, TASK + 0x10, 0)
    );
    assert_eq!(word(&mem, IOB + 0x20), 0x3000_0000 | (TASK + 0x10));
    // A display other than a 3277 or 3278: the end without the RETURN
    // assist, cc 0; a 3270 not dedicated: the ninth.
    let (cpu, _) = general(|_, mem| put(mem, VDEV + 4, &[0x40, 0x02, 0x01]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(10), 0));
    let (cpu, _) = general(|_, mem| put(mem, VDEV + 4, &[0x40, 0x04, 0x00]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(8), 0));
    // A DASD with reserve and release: the thirteenth (cc 3).
    let (cpu, _) = general(|_, mem| put(mem, VDEV + 0x38, &[0x80]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(12), 3));
    // An ISAM read: dedicated, or without VDEVRELN, the tenth; with it,
    // the end without RETURN, R15's left half VDEVRELN (its right half
    // that of the first real CCW's address), cc by its sign.
    let isam = |dedicated: u8, reln: u16| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            cpu.gpr[15] = 0x1234_5678;
            put(mem, CCWSAVE + 0x41, &[0x01]);
            put(mem, VDEV + 6, &[dedicated]);
            put(mem, VDEV + 0x10, &reln.to_be_bytes());
        }
    };
    let (cpu, _) = general(isam(0x01, 0x8001));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[15], cpu.psw.cc),
        (gen_exit(9), TASK + 0x10, 3)
    );
    let (cpu, _) = general(isam(0x00, 0));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[15], cpu.psw.cc),
        (gen_exit(9), 0x4A10, 0)
    );
    let (cpu, _) = general(isam(0x00, 0x8001));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[15], cpu.psw.cc),
        (gen_exit(10), 0x8001_4A10, 1)
    );
    let (cpu, _) = general(isam(0x00, 0x0001));
    assert_eq!((cpu.gpr[15], cpu.psw.cc), (0x0001_4A10, 2));
}

#[test]
fn ccwgenrl_without_the_return_assist() {
    // The save area with an affinity: the end without RETURN, nothing of
    // the EXIT done, the rest as usual.
    let (cpu, mem) = general(|_, mem| words(mem, CCWSAVE, &[0x0100_0000 | BACK]));
    assert_eq!(cpu.psw.address, gen_exit(10));
    assert_eq!(
        [cpu.gpr[12], cpu.gpr[13], word(&mem, SVCLIST)],
        [PROGRAM, CCWSAVE, SAVE1]
    );
    assert_eq!(cpu.gpr[0], 0);
    assert_eq!(word(&mem, CORE + 0xA4), 1);
}

/// A setup of a test's CPU and storage.
type Setup = fn(&mut Cpu, &MainStorage);

/// DECCW0's and DECCW1's cases with [`channel`], each `setup` after it.
fn deccw_cases() -> Vec<(&'static [u8], Setup)> {
    vec![
        (&DECCW1, |_, _| {}),
        (&DECCW0, |_, mem| {
            put(mem, CCWSAVE + 0x0C, &[0xEE, 0xEE, 0x02, 0x40]);
        }),
        (&DECCW0, |cpu, _| cpu.gpr[7] = TASK + 0x1F),
        (&DECCW0, |cpu, _| cpu.gpr[7] = TASK + 0x20),
        (&DECCW0, |cpu, _| cpu.gpr[6] = 0x00FF_FFEF),
        (&DECCW1, |_, mem| {
            put(mem, CCWSAVE + 0x0C, &[0x0A, 0x80, 0x02, 0x40]);
            put(mem, 0xA100, &[0x48, 0x00, 0x01, 0x10, 0, 0, 0, 0]);
        }),
        (&DECCW1, |cpu, _| cpu.gpr[9] = 0x3000),
        (&DECCW1, |_, mem| {
            put(mem, VMBLOK + 0x5A, &[0x40]);
            put(mem, CORE + 0xA8, &[0x08]);
        }),
        (&DECCW1, |cpu, mem| {
            cpu.gpr[15] = 0x1515;
            put(mem, VMBLOK + 0x5A, &[0x40]);
        }),
        (&DECCW1, |_, mem| {
            put(mem, 0xA100, &[0x02, 0x01, 0x00, 0x00, 0, 0, 0, 0x10]);
        }),
        (&DECCW1, |_, mem| {
            put(mem, 0xA100, &[0x08, 0x00, 0x01, 0x10, 0, 0, 0, 0]);
        }),
        (&DECCW1, |_, mem| {
            put(mem, 0xA100, &[0x0E, 0x00, 0x02, 0x00, 0, 0, 0, 0]);
        }),
    ]
}

#[test]
fn the_vmsp_deccw0_and_deccw1_are_ce_s_but_for_r2() {
    // On to the device table's offset, and each exit: no room, a TIC
    // after chain data, the CCW's page not resident or shared, the data
    // address not valid, a count of zero. Past TRANBRNG's site (all but
    // no room and the sixth exit) R2 is the virtual CCW's real address,
    // as TRANBRNG's LRA left it in R5's and VM/ESA 370's DMKCCW, where
    // CE's has CCWGENRL's; its page is the frame X'A000'.
    for (program, setup) in deccw_cases() {
        compared(
            program,
            |cpu, mem| {
                channel(cpu, mem);
                setup(cpu, mem);
            },
            |cpu, _| {
                if ![ccw_exit(1), ccw_exit(5)].contains(&cpu.psw.address) {
                    assert_eq!(cpu.gpr[2], 0xA000 | cpu.gpr[9] & 0xFFF);
                    cpu.gpr[2] = GENRL;
                }
            },
        );
    }
}

#[test]
fn the_vmsp_deccw0_leaves_r6_beyond_24_bits_to_cp() {
    // R5's AL R6,F8 and AL R14,F8 against CE's LA: they differ where R6
    // + 16 carries out of 24 bits, or R6's byte 0 is not zero.
    for r6 in [0x0100_4A10, 0x8000_4A10] {
        vmsp_declines(&DECCW0, |cpu, mem| {
            channel(cpu, mem);
            cpu.gpr[6] = r6;
        });
        let (cpu, _) = assisted(&DECCW0, |cpu, _| cpu.gpr[6] = r6);
        assert_eq!(cpu.psw.address, PROGRAM + 0x210, "{r6:08X}");
    }
    // With 16M of storage, R6 within 16 bytes of its end: CE's LA wraps
    // R14 (and R6) to the start of storage and goes on; R5's AL does not.
    for r6 in [0x00FF_FFF0, 0x00FF_FFF8] {
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            channel(cpu, mem);
            cpu.gpr[6] = r6;
        };
        let (mut sp, mem_sp) = cp_sized(16 << 20, &DECCW0, false, setup);
        sp.facilities.insert(cp_assist_vmsp());
        let (mut ce, mem_ce) = cp_sized(16 << 20, &DECCW0, true, setup);
        assert_eq!(sp.step(&mem_sp), Step::Executed);
        assert_eq!(ce.step(&mem_ce), Step::Executed);
        assert_eq!((sp.psw.address, sp.gpr[6]), (PROGRAM + 6, r6));
        assert_eq!(ce.psw.address, PROGRAM + 0x210, "{r6:08X}");
    }
}

/// [`channel`] and [`generic`], with R5's code before SHRDPAGE (the
/// fourth exit, at E60F + X'54'): the BAL R14 to CCWCHKSH at E60F +
/// X'48', a BZ, a B. CE's assist does not look at them.
fn r5_general(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    generic(cpu, mem);
    words(mem, GENEXITS + 12, &[PROGRAM + 0x54]);
    put(
        mem,
        PROGRAM + 0x48,
        &[
            0x45, 0xE0, 0xC3, 0x00, 0x47, 0x80, 0xC3, 0x10, 0x47, 0xF0, 0xC3, 0x20,
        ],
    );
}

/// CCWGENRL's cases, each `setup` after [`r5_general`], with APAGCP below
/// the frame.
fn ccwgenrl_cases() -> Vec<Setup> {
    vec![
        |_, _| {},
        |_, mem| put(mem, TASK + 0x14, &[0x04]),
        |cpu, _| cpu.gpr[1] = 0xFF0,
        |cpu, _| cpu.gpr[1] = 0x3000,
        |cpu, mem| {
            cpu.psw.program_mask = 0xC;
            put(mem, VMBLOK + 0x5A, &[0x40]);
            put(mem, CORE + 0xA8, &[0x08]);
        },
        |_, mem| put(mem, TASK + 0x15, &[0x01]),
        |_, mem| put(mem, VDEV + 7, &[0x01]),
        |_, mem| {
            put(mem, VMBLOK + 0x5A, &[0x40]);
            put(mem, 0x23C, &[0xEE; 4]);
        },
        |_, mem| put(mem, CCWSAVE + 0x42, &[0x40]),
        |_, mem| put(mem, CCWSAVE + 0x41, &[0x02]),
        |_, mem| words(mem, CCWSAVE + 0x50, &[DIALTBL]),
        |_, mem| put(mem, VDEV + 4, &[0x40, 0x02, 0x01]),
        |_, mem| put(mem, VDEV + 4, &[0x40, 0x04, 0x00]),
        |_, mem| put(mem, VDEV + 0x38, &[0x80]),
        |_, mem| {
            put(mem, CCWSAVE + 0x41, &[0x01]);
            put(mem, VDEV + 0x10, &0x8001u16.to_be_bytes());
        },
        |_, mem| {
            words(mem, CORE + 0xA4, &[3]);
            put(mem, CORE + 0xA8, &[0x82]);
        },
    ]
}

#[test]
fn the_vmsp_ccwgenrl_is_ce_s_but_for_balr15() {
    // The end at DMKCCW's EXIT and every exit but the sixth, a DASD; the
    // save area with an affinity, so that the EXIT's RETURN, R5's own, is
    // CP's. DMKPTRLK's first lines set BALR15 for the frame above APAGCP
    // (X'A000'), where its CORCP is not looked at.
    for setup in ccwgenrl_cases() {
        compared(
            &CCWGENRL,
            |cpu, mem| {
                r5_general(cpu, mem);
                put(mem, 0x3D0, &0xA000u32.to_be_bytes());
                words(mem, CCWSAVE, &[0x0100_0000 | BACK]);
                setup(cpu, mem);
            },
            |_, mem| {
                let locked = byte(mem, CORE + 0xA8) & 0x80 != 0;
                assert_eq!(byte(mem, BALR15), if locked { 0xFF } else { 0 });
                put(mem, BALR15, &[0]);
            },
        );
    }
}

#[test]
fn the_vmsp_ccwgenrl_links_to_ccwchksh_before_shrdpage() {
    // VM/ESA 370's BAL is 8 bytes further on (E60F + X'50'): the link is
    // SHRDPAGE - 8 all the same, here at the fourth exit (a shared page).
    let (mut cpu, mem) = vmsp(&CCWGENRL, |cpu, mem| {
        r5_general(cpu, mem);
        words(mem, GENEXITS + 12, &[PROGRAM + 0x5C]);
        put(
            mem,
            PROGRAM + 0x50,
            &[
                0x45, 0xE0, 0xC3, 0x00, 0x47, 0x80, 0xC3, 0x10, 0x47, 0xF0, 0xC3, 0x20,
            ],
        );
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CORE + 0xA8, &[0x08]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.address, cpu.gpr[14]),
        (PROGRAM + 0x5C, 0x9000_0000 | (PROGRAM + 0x54))
    );
    // Without R5's BAL, BZ and B before SHRDPAGE: CP's own code.
    for (at, code) in [
        (0x48, [0x45, 0xD0]),
        (0x4C, [0x47, 0x70]),
        (0x50, [0x47, 0xE0]),
    ] {
        vmsp_declines(&CCWGENRL, |cpu, mem| {
            r5_general(cpu, mem);
            put(mem, PROGRAM + at, &code);
        });
    }
}

#[test]
fn the_vmsp_ccwgenrl_has_r10_the_ioblok_at_its_sixth_exit() {
    // R5's L R10,SAVER10 after CCSHRSEG: the word whole, where CE's R10
    // is the link of its BAL to CCSHRSEG.
    let (mut cpu, mem) = vmsp(&CCWGENRL, |cpu, mem| {
        r5_general(cpu, mem);
        put(mem, CCWSAVE + 0x0F, &[0x40]);
        words(mem, CCWSAVE + 0x38, &[0x8000_0000 | IOB]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.address, cpu.gpr[10], cpu.psw.cc),
        (gen_exit(5), 0x8000_0000 | IOB, 1)
    );
    assert_eq!(cpu.gpr[14], 0x9000_0000 | (PROGRAM + 0x4C));
}

#[test]
fn the_vmsp_ccwgenrl_takes_an_fba_device_the_dasd_s_way() {
    // R5's TM of CLASDASD+CLASFBA at CCWNXT19: an FBA device with
    // reserve and release the thirteenth exit; else the EXIT with cc 0,
    // as for a DASD; any other class the EXIT with the TM's cc 0, a
    // dedicated 3277 too.
    let class = |class: u8, typ: u8| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            r5_general(cpu, mem);
            put(mem, VDEV + 4, &[class, typ, 0x01]);
        }
    };
    let (mut cpu, mem) = vmsp(&CCWGENRL, |cpu, mem| {
        class(0x01, 0x00)(cpu, mem);
        put(mem, VDEV + 0x38, &[0x80]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(12), 3));
    let (mut cpu, mem) = vmsp(&CCWGENRL, |cpu, mem| {
        class(0x01, 0x00)(cpu, mem);
        put(mem, CCWSAVE + 0x41, &[0x01]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (gen_exit(9), 3));
    // (R15 ASVCLIST's word: R5's RETURN.)
    for (c, typ) in [
        (0x01, 0x00),
        (0x04, 0x00),
        (0x40, 0x04),
        (0x80, 0x00),
        (0x08, 0x00),
        (0x02, 0x00),
    ] {
        let (mut cpu, mem) = vmsp(&CCWGENRL, class(c, typ));
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            (cpu.psw.address, cpu.psw.cc, cpu.gpr[15]),
            (BACK, 0, SVCLIST),
            "{c:02X}"
        );
    }
}

#[test]
fn the_vmsp_ccwgenrl_does_not_lock_a_frame_cp_owns_below_apagcp() {
    // DMKPTRLK's first lines: no lock (the count and flags as they were),
    // BALR15 zero, R15 zero; CP turns RCWIO on and stores the real
    // address all the same, and ends the translation.
    let (mut cpu, mem) = vmsp(&CCWGENRL, |cpu, mem| {
        r5_general(cpu, mem);
        put(mem, BALR15, &[0xEE]);
        words(mem, CORE + 0xA4, &[5]);
        put(mem, CORE + 0xA8, &[0x02]);
        put(mem, VMBLOK + 0x5A, &[0x40]);
        put(mem, CCWSAVE + 0x0F, &[0x40]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (
            word(&mem, CORE + 0xA4),
            byte(&mem, CORE + 0xA8),
            byte(&mem, BALR15)
        ),
        (5, 0x02, 0)
    );
    assert_eq!(
        read(&mem, TASK + 0x10, 8),
        [0x02, 0x00, 0xA2, 0x00, 0x20, 0x80, 0x00, 0x50]
    );
    // A shared system: CCSHRSEG's exit, TEMPR15 R15's zero.
    assert_eq!(
        (cpu.psw.address, cpu.gpr[15], word(&mem, 0x23C)),
        (gen_exit(11), 0, 0)
    );
}

// ---------------------------------------------------------------------
// SCNRU, SCNVU: device addresses to their blocks
// ---------------------------------------------------------------------

/// CP's real I/O blocks: the channel index table and the first RCHBLOK,
/// RCUBLOK and RDEVBLOK (ARIOCT at X'3B0'); every table halfword X'FFFF'
/// (none) but channel 1 at X'40', its control unit X'30' (slot X'0C') at
/// X'20', that unit's devices 1 and 9 at 3 and 5 (units of 8 bytes).
const RIOCT: u32 = 0x5800;
const RCH0: u32 = 0x5900;
const RCU0: u32 = 0x5A00;
const RDV0: u32 = 0x5C00;
/// The caller's return address (R14).
const CALLER: u32 = 0x1700;

fn halves(mem: &MainStorage, at: u32, n: u32, v: u16) {
    for i in 0..n {
        put(mem, at + 2 * i, &v.to_be_bytes());
    }
}

fn real_io(cpu: &mut Cpu, mem: &MainStorage) {
    words(mem, 0x3B0, &[RIOCT, RCH0, RCU0, RDV0]);
    halves(mem, RIOCT, 16, 0xFFFF);
    put(mem, RIOCT + 2, &0x0040u16.to_be_bytes());
    halves(mem, RCH0 + 0x40 + 0x20, 32, 0xFFFF);
    put(mem, RCH0 + 0x40 + 0x20 + 0x0C, &0x0020u16.to_be_bytes());
    halves(mem, RCU0 + 0x20 + 0x28, 16, 0xFFFF);
    put(mem, RCU0 + 0x20 + 0x28 + 2, &0x0003u16.to_be_bytes());
    put(mem, RCU0 + 0x20 + 0x28 + 18, &0x0005u16.to_be_bytes());
    cpu.gpr[14] = 0x4000_0000 | CALLER;
    cpu.gpr[15] = 0x1515;
}

/// SCNRU 0(1),ARIOCT.
const SCNRU: [u8; 6] = [0xE6, 0x0E, 0x10, 0x00, 0x03, 0xB0];

fn scnru(device: u32, setup: impl Fn(&mut Cpu, &MainStorage)) -> Cpu {
    let (cpu, _, step) = once(&SCNRU, |cpu, mem| {
        real_io(cpu, mem);
        cpu.gpr[1] = device;
        setup(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, CALLER));
    cpu
}

#[test]
fn scnru_finds_the_real_blocks() {
    // Back through R14 with R6-R8 the blocks, R15 zero, cc 0.
    let cpu = scnru(0x131, |_, _| {});
    assert_eq!(
        [6, 7, 8, 15].map(|r| cpu.gpr[r]),
        [RCH0 + 0x40, RCU0 + 0x20, RDV0 + 24, 0]
    );
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn scnru_where_a_block_is_missing() {
    // A channel: cc 1, R6-R8 its halfword; R15 as it was.
    let cpu = scnru(0x231, |_, mem| {
        put(mem, RIOCT + 4, &0xFFFEu16.to_be_bytes())
    });
    assert_eq!(
        [6, 7, 8, 15].map(|r| cpu.gpr[r]),
        [0xFFFF_FFFE, 0xFFFF_FFFE, 0xFFFF_FFFE, 0x1515]
    );
    assert_eq!(cpu.psw.cc, 1);
    // A control unit, also as the alternate one (its number's low bit
    // off): cc 2, R7 and R8 the alternate's halfword.
    let cpu = scnru(0x141, |_, mem| {
        put(mem, RCH0 + 0x40 + 0x20 + 0x10, &0x8000u16.to_be_bytes());
    });
    assert_eq!(
        [6, 7, 8, 15].map(|r| cpu.gpr[r]),
        [RCH0 + 0x40, 0xFFFF_8000, 0xFFFF_8000, 0x1515]
    );
    assert_eq!(cpu.psw.cc, 2);
    // A device: cc 3, R8 its halfword.
    let cpu = scnru(0x132, |_, _| {});
    assert_eq!(
        [6, 7, 8, 15].map(|r| cpu.gpr[r]),
        [RCH0 + 0x40, RCU0 + 0x20, 0xFFFF_FFFF, 0x1515]
    );
    assert_eq!(cpu.psw.cc, 3);
}

#[test]
fn scnru_with_offsets_of_zero_and_an_odd_control_unit() {
    // Channel 0 at the first RCHBLOK (offset 0); control unit X'39'
    // defined in its own slot (X'0E'), at X'40'.
    let cpu = scnru(0x039, |_, mem| {
        put(mem, RIOCT, &0u16.to_be_bytes());
        halves(mem, RCH0 + 0x20, 32, 0xFFFF);
        put(mem, RCH0 + 0x20 + 0x0E, &0x0040u16.to_be_bytes());
        halves(mem, RCU0 + 0x40 + 0x28, 16, 0xFFFF);
        put(mem, RCU0 + 0x40 + 0x28 + 18, &0u16.to_be_bytes());
    });
    assert_eq!(
        ([6, 7, 8].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([RCH0, RCU0 + 0x40, RDV0], 0)
    );
}

#[test]
fn scnru_with_the_alternate_and_a_subordinate_control_unit() {
    // X'39' is not defined, X'38' is: the alternate's blocks.
    let cpu = scnru(0x139, |_, _| {});
    assert_eq!(
        [6, 7, 8].map(|r| cpu.gpr[r]),
        [RCH0 + 0x40, RCU0 + 0x20, RDV0 + 40]
    );
    // A subordinate control unit stands for its prime one, the device
    // from its own table; also where the device is missing.
    let sub = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, RCU0 + 0x20 + 5, &[0x40]);
        words(mem, RCU0 + 0x20 + 0x10, &[RCU0 + 0x60]);
    };
    let cpu = scnru(0x131, sub);
    assert_eq!([7, 8, 15].map(|r| cpu.gpr[r]), [RCU0 + 0x60, RDV0 + 24, 0]);
    let cpu = scnru(0x132, sub);
    assert_eq!((cpu.gpr[7], cpu.psw.cc), (RCU0 + 0x60, 3));
}

/// The machine's blocks: the VMBLOK's first VCHBLOK, VCUBLOK and
/// VDEVBLOK (VMCHSTRT) and channel table (VMCHTBL); every halfword X'FFFF'
/// but channel 1 at X'10', its control unit X'9' at X'20', that unit's
/// device 1 at X'40' (byte offsets).
const VCH0: u32 = 0x6800;
const VCU0: u32 = 0x6900;
const VDV0: u32 = 0x6A00;

fn virtual_io(cpu: &mut Cpu, mem: &MainStorage) {
    words(mem, VMBLOK + 0x18, &[VCH0, VCU0, VDV0]);
    halves(mem, VMBLOK + 0x38, 16, 0xFFFF);
    put(mem, VMBLOK + 0x38 + 2, &0x0010u16.to_be_bytes());
    halves(mem, VCH0 + 0x10 + 8, 16, 0xFFFF);
    put(mem, VCH0 + 0x10 + 8 + 0x12, &0x0020u16.to_be_bytes());
    halves(mem, VCU0 + 0x20 + 8, 16, 0xFFFF);
    put(mem, VCU0 + 0x20 + 8 + 2, &0x0040u16.to_be_bytes());
    cpu.gpr[11] = VMBLOK;
    cpu.gpr[14] = 0x4000_0000 | CALLER;
    cpu.gpr[15] = 0x1515;
}

/// SCNVU VMCHTBL(11),VMCHSTRT(11).
const SCNVU: [u8; 6] = [0xE6, 0x06, 0xB0, 0x38, 0xB0, 0x18];

fn scnvu(device: u32, setup: impl Fn(&mut Cpu, &MainStorage)) -> Cpu {
    let (cpu, _, step) = once(&SCNVU, |cpu, mem| {
        virtual_io(cpu, mem);
        cpu.gpr[1] = device;
        setup(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, CALLER));
    cpu
}

#[test]
fn scnvu_finds_the_machine_s_blocks() {
    let cpu = scnvu(0x191, |_, _| {});
    assert_eq!(
        [6, 7, 8, 15].map(|r| cpu.gpr[r]),
        [VCH0 + 0x10, VCU0 + 0x20, VDV0 + 0x40, 0]
    );
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn scnvu_where_a_block_is_missing() {
    // A channel (cc 1), a control unit (cc 2), a device (cc 3): the
    // registers from there on its halfword; R15 as it was.
    let cpu = scnvu(0x291, |_, mem| {
        put(mem, VMBLOK + 0x38 + 4, &0xFFFEu16.to_be_bytes());
    });
    assert_eq!(
        ([6, 7, 8, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([0xFFFF_FFFE, 0xFFFF_FFFE, 0xFFFF_FFFE, 0x1515], 1)
    );
    let cpu = scnvu(0x1A1, |_, _| {});
    assert_eq!(
        ([6, 7, 8, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([VCH0 + 0x10, 0xFFFF_FFFF, 0xFFFF_FFFF, 0x1515], 2)
    );
    let cpu = scnvu(0x192, |_, _| {});
    assert_eq!(
        ([6, 7, 8, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([VCH0 + 0x10, VCU0 + 0x20, 0xFFFF_FFFF, 0x1515], 3)
    );
    // A device being detached: cc 3, R8 X'FFFFFFFF'.
    let cpu = scnvu(0x191, |_, mem| put(mem, VDV0 + 0x40 + 7, &[0x04]));
    assert_eq!(
        ([6, 7, 8, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([VCH0 + 0x10, VCU0 + 0x20, 0xFFFF_FFFF, 0x1515], 3)
    );
}

/// A 3990's string as R5's and VM/ESA 370's RCTLUNIT build it with a
/// FEATURE of 32 devices, on channel 1 of [`real_io`]: the prime control
/// unit X'140' at X'50' after the first RCUBLOK (type X'24'), in the even
/// slot of its group of 8 only, with all 16 of its devices; the
/// subordinate X'150' at X'A0' (type X'64', RCUPRIME the prime), its own
/// devices; and an FBA control unit X'168' at X'F0' (type X'00'), which
/// ends in 8: its devices in the table's last 8 halfwords.
fn string_3990(cpu: &mut Cpu, mem: &MainStorage) {
    real_io(cpu, mem);
    let slots = RCH0 + 0x40 + 0x20;
    put(mem, slots + 0x10, &0x0050u16.to_be_bytes());
    put(mem, slots + 0x14, &0x00A0u16.to_be_bytes());
    put(mem, slots + 0x1A, &0x00F0u16.to_be_bytes());
    for (cu, kind, first) in [(0x50, 0x24, 0x10), (0xA0, 0x64, 0x20), (0xF0, 0x00, 0x30)] {
        put(mem, RCU0 + cu + 5, &[kind]);
        for d in 0..16u16 {
            let v = if cu == 0xF0 && d < 8 {
                0xFFFF
            } else {
                first + 2 * d
            };
            put(mem, RCU0 + cu + 0x28 + 2 * u32::from(d), &v.to_be_bytes());
        }
    }
    words(mem, RCU0 + 0xA0 + 0x10, &[RCU0 + 0x50]);
}

#[test]
fn the_vmsp_scnru_and_scnvu_are_ce_s() {
    // SCNRU and SCNVU on the VM/SP line do what they do with `cp-assist`
    // (D122's G1): every case of the tests above, the same step, PSW,
    // registers and storage.
    let ru = |device: u32, more: fn(&mut Cpu, &MainStorage)| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            real_io(cpu, mem);
            cpu.gpr[1] = device;
            more(cpu, mem);
        }
    };
    let none = |_: &mut Cpu, _: &MainStorage| {};
    for device in [0x131, 0x139, 0x132, 0x141, 0x231, 0x039, 0x631] {
        assert_eq!(as_with_cp_assist(&SCNRU, ru(device, none)), Step::Executed);
    }
    let vu = |device: u32| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            virtual_io(cpu, mem);
            cpu.gpr[1] = device;
        }
    };
    for device in [0x191, 0x291, 0x1A1, 0x192] {
        assert_eq!(as_with_cp_assist(&SCNVU, vu(device)), Step::Executed);
    }
    // A device being detached.
    let detached = |cpu: &mut Cpu, mem: &MainStorage| {
        vu(0x191)(cpu, mem);
        put(mem, VDV0 + 0x40 + 7, &[0x04]);
    };
    assert_eq!(as_with_cp_assist(&SCNVU, detached), Step::Executed);
}

#[test]
fn the_vmsp_scnru_finds_a_3990_s_string_and_an_fba_unit() {
    // X'14B': its group's odd slot is empty, the even one the prime's.
    // X'15C': the subordinate's slot, R7 the prime, the device from the
    // subordinate's table. X'16A': the FBA unit's last 8. X'161': no
    // control unit (the group X'160' to X'167', tried twice), cc 2.
    let cases = [
        (0x14B, [RCU0 + 0x50, RDV0 + (0x10 + 22) * 8], 0),
        (0x15C, [RCU0 + 0x50, RDV0 + (0x20 + 24) * 8], 0),
        (0x16A, [RCU0 + 0xF0, RDV0 + (0x30 + 20) * 8], 0),
        (0x161, [0xFFFF_FFFF, 0xFFFF_FFFF], 2),
    ];
    for (device, [r7, r8], cc) in cases {
        let setup = move |cpu: &mut Cpu, mem: &MainStorage| {
            string_3990(cpu, mem);
            cpu.gpr[1] = device;
        };
        assert_eq!(as_with_cp_assist(&SCNRU, setup), Step::Executed);
        let (mut cpu, mem) = vmsp(&SCNRU, setup);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            ([6, 7, 8].map(|r| cpu.gpr[r]), cpu.psw.cc, cpu.psw.address),
            ([RCH0 + 0x40, r7, r8], cc, CALLER),
            "{device:03X}"
        );
        assert_eq!(cpu.gpr[15], if cc == 0 { 0 } else { 0x1515 });
    }
}

// ---------------------------------------------------------------------
// UNTRN: the CSW back to the machine's channel program
// ---------------------------------------------------------------------

/// UNTRN VDEVCSW(8).
const UNTRN: [u8; 6] = [0xE6, 0x10, 0x80, 0x08, 0x00, 0x00];

/// A task block at X'4A00' (the machine's CAW X'100'), its real CCWs:
/// the machine's, one CP generated, the machine's, the CSW after the
/// third (key X'30'); R8 the device block, R0-R4 X'0000000r'.
fn csw(cpu: &mut Cpu, mem: &MainStorage) {
    words(mem, TASK, &[0, 0x100, 0x0003_0003, 0xFFFF_0003]);
    for (i, ctl) in [0x80u8, 0x40, 0x81].iter().enumerate() {
        put(mem, TASK + 0x10 + 8 * i as u32 + 5, &[*ctl]);
    }
    words(mem, VDEV + 8, &[0x3000_0000 | (TASK + 0x28), 0x0C00_0000]);
    cpu.gpr[8] = VDEV;
    for r in 0..5 {
        cpu.gpr[r] = r as u32;
    }
    cpu.gpr[14] = CALLER;
}

fn untrn(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(&UNTRN, |cpu, mem| {
        csw(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, CALLER));
    (cpu, mem)
}

#[test]
fn untrn_gives_the_csw_the_machine_s_address() {
    // Two of the machine's CCWs executed: its CAW + 16, the key and the
    // rest of the CSW kept; registers unchanged, R0-R4 at BALRSAVE; cc 1
    // (CP's ALR).
    let (cpu, mem) = untrn(|_, _| {});
    assert_eq!(
        read(&mem, VDEV + 8, 8),
        [0x30, 0, 0x01, 0x10, 0x0C, 0, 0, 0]
    );
    assert_eq!(
        [0, 1, 2, 3, 4, 8].map(|r| cpu.gpr[r]),
        [0, 1, 2, 3, 4, VDEV]
    );
    assert_eq!(
        read(&mem, 0x240, 20),
        [0u32, 1, 2, 3, 4]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect::<Vec<u8>>()
    );
    assert_eq!(cpu.psw.cc, 1);
}

#[test]
fn untrn_cc_by_the_last_add() {
    // A carry: cc 3; a zero sum with a carry: cc 2.
    let (cpu, mem) = untrn(|_, mem| words(mem, TASK + 4, &[0xFFFF_FFF8]));
    assert_eq!((cpu.psw.cc, read(&mem, VDEV + 9, 3)), (3, vec![0, 0, 8]));
    let (cpu, _) = untrn(|_, mem| words(mem, TASK + 4, &[0xFFFF_FFF0]));
    assert_eq!(cpu.psw.cc, 2);
}

#[test]
fn untrn_with_a_csw_address_below_8() {
    // Left as it is, cc 1; R0-R4 at BALRSAVE all the same.
    let (cpu, mem) = untrn(|_, mem| words(mem, VDEV + 8, &[0x3000_0007]));
    assert_eq!((word(&mem, VDEV + 8), cpu.psw.cc), (0x3000_0007, 1));
    assert_eq!(word(&mem, 0x250), 4);
}

#[test]
fn untrn_leaves_it_to_cp_where_the_walk_leaves_storage() {
    // No header below the CSW's address: CP's own code.
    declines(&UNTRN, |cpu, mem| {
        csw(cpu, mem);
        put(mem, TASK + 0x0C, &[0, 0]);
    });
    // At 8: the walk starts at real 0 and runs out below it.
    declines(&UNTRN, |cpu, mem| {
        csw(cpu, mem);
        words(mem, VDEV + 8, &[0x3000_0008]);
    });
}

#[test]
fn the_vmsp_untrn_is_ce_s() {
    // The CSW's address back, the cc of the last add, an address below
    // 8, and the walks CE's leaves to CP.
    let cases: [Setup; 5] = [
        |_, _| {},
        |_, mem| words(mem, TASK + 4, &[0xFFFF_FFF8]),
        |_, mem| words(mem, VDEV + 8, &[0x3000_0007]),
        |_, mem| put(mem, TASK + 0x0C, &[0, 0]),
        |_, mem| words(mem, VDEV + 8, &[0x3000_0008]),
    ];
    for setup in cases {
        as_with_cp_assist(&UNTRN, |cpu, mem| {
            csw(cpu, mem);
            setup(cpu, mem);
        });
    }
}

// ---------------------------------------------------------------------
// DSP0: the dispatcher's entry
// ---------------------------------------------------------------------

/// DSP0 DSP0LIST,DSP0EXIT: the list (+0 the count, +4 DMKDSPC4) at X'800',
/// the ten exits at X'810' (X'1B00' + X'10' each; the ninth, RUNTIME, at
/// X'1B80').
const DSP0: [u8; 6] = [0xE6, 0x0D, 0x08, 0x00, 0x08, 0x10];
const DSP0LIST: u32 = 0x800;
const DMKDSPC4: u32 = 0x1A00;
/// The VMBLOK charged and running; another VMBLOK; its ECBLOK.
const USER: u32 = 0x4000;
const OTHER: u32 = 0x4400;
const ECBLOK: u32 = 0x4C00;

fn dsp_exit(n: u32) -> u32 {
    0x1B00 + 0x10 * n
}

/// CP entering its dispatcher for a stacked request (CPSTATUS 0) with R11
/// the running user: the user runnable, nothing pending, its PSW (EC, at
/// X'A8') enabled and not waiting; its tables as `channel` has them (its
/// location 80 at real X'A050'); the count 7. For RUNTIME: the CPU timer
/// X'00000123 45678900', the user's VMTTIME above its VMTMINQ, the
/// interval timer at X'50' X'1000', QUANTUM X'800', QUANTUMR X'300', the
/// machine's timer (VMTLEVEL X'80') X'2000' at its location 80, the
/// problem-state time to bring up to date.
fn dispatcher(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    words(mem, DSP0LIST, &[7, DMKDSPC4]);
    for n in 0..10 {
        words(mem, DSP0LIST + 0x10 + 4 * n, &[dsp_exit(n)]);
    }
    words(mem, 0x338, &[USER]);
    put(mem, USER + 0x10, &SEGMENTS.to_be_bytes());
    put(mem, USER + 0x58, &[0x11, 0x00, 0x00, 0x00]);
    put(mem, USER + 0x5D, &[0x08]);
    put(mem, USER + 0x62, &[0x80]);
    put(mem, USER + 0xA8, &[0x07, 0x0D, 0, 0, 0, 0, 0x30, 0x00]);
    put(mem, USER + 0x78, &0x0000_0100_0000_0000u64.to_be_bytes());
    put(mem, USER + 0x80, &0x0000_0200_0000_0000u64.to_be_bytes());
    put(mem, USER + 0x88, &0x0000_0100_0000_0000u64.to_be_bytes());
    put(mem, 0x6A8, &0x0000_0100_0000_4000u64.to_be_bytes());
    put(mem, 0x328, &0x0000_0000_0010_0000u64.to_be_bytes());
    words(mem, 0x4C, &[0x300, 0x1000, 0x800]);
    words(mem, 0xA050, &[0x2000]);
    cpu.cpu_timer = 0x0000_0123_4567_8900;
    cpu.gpr[11] = USER;
    // CP's own CR1 until RUNTIME loads VMSEG.
    cpu.cr[1] = 0x0000_9F00;
}

fn dispatched(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(step, Step::Executed);
    (cpu, mem)
}

fn running(_: &mut Cpu, mem: &MainStorage) {
    put(mem, 0x348, &[0x40]);
}

#[test]
fn dsp0_with_cp_in_its_wait() {
    // The count, R9 = it, cc 3; nothing else changed.
    let (cpu, mem) = dispatched(|_, mem| put(mem, 0x348, &[0x80]));
    assert_eq!(
        (
            cpu.psw.address,
            cpu.gpr[9],
            cpu.psw.cc,
            word(&mem, DSP0LIST)
        ),
        (dsp_exit(1), 8, 3, 8)
    );
    assert_eq!(byte(&mem, USER + 0x58), 0x11);
}

#[test]
fn dsp0_dispatches_after_a_stacked_request() {
    // The user's CP wait bits off (CKWAIT), cc 0, on at DISPATCH.
    let (cpu, mem) = dispatched(|_, _| {});
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, cpu.gpr[9]),
        (dsp_exit(0), 0, 8)
    );
    assert_eq!(byte(&mem, USER + 0x58), 0x00);
    // Its PSW in a wait: VMPSWAIT on, cc 1, CKWAITST.
    let (cpu, mem) = dispatched(|_, mem| put(mem, USER + 0xA9, &[0x0F]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp_exit(7), 1));
    assert_eq!(byte(&mem, USER + 0x58), 0x10);
}

#[test]
fn dsp0_sends_a_user_not_runnable_to_dispatch() {
    // The manual's exit, the cc of CP's TM of VMRSTAT with X'EE'; nothing
    // stored but the count.
    for (rstat, cc) in [(0x20, 1), (0xEE, 3)] {
        let (cpu, mem) = dispatched(|_, mem| put(mem, USER + 0x58, &[rstat]));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp_exit(3), cc));
        assert_eq!(byte(&mem, USER + 0x58), rstat);
    }
}

#[test]
fn dsp0_with_a_per_event_or_a_pseudo_page_fault_pending() {
    for (pend, cc) in [(0x40, 1), (0x08, 1), (0x48, 3)] {
        let (cpu, _) = dispatched(|_, mem| put(mem, USER + 0x63, &[pend]));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp_exit(4), cc));
    }
}

/// Two external interruptions queued at X'5000' and X'5010', masks X'0040'
/// and X'0080'; the machine's CR0 (VMVCR0) X'00000080'.
fn externals(_: &mut Cpu, mem: &MainStorage) {
    words(mem, USER + 0x184, &[0x5000]);
    words(mem, 0x5000, &[0x5010, 0, 0x0000_0040]);
    words(mem, 0x5010, &[0, 0, 0x0000_0080]);
    words(mem, USER + 0x0C, &[0x0000_0080]);
}

#[test]
fn dsp0_with_an_external_interruption_the_machine_takes() {
    // The second element: R3 the CR0, R4 mask AND CR0, R5 the element
    // before, R6 this one, cc 1.
    let (cpu, _) = dispatched(externals);
    assert_eq!(
        (
            [3, 4, 5, 6].map(|r| cpu.gpr[r]),
            cpu.psw.address,
            cpu.psw.cc
        ),
        ([0x80, 0x80, 0x5000, 0x5010], dsp_exit(5), 1)
    );
    // With the machine's own DAT, its CR0 from the ECBLOK; the first.
    let (cpu, _) = dispatched(|cpu, mem| {
        externals(cpu, mem);
        put(mem, USER + 0x5C, &[0x40]);
        words(mem, USER + 0x0C, &[ECBLOK]);
        words(mem, ECBLOK, &[0x40]);
    });
    assert_eq!(
        ([3, 4, 5, 6].map(|r| cpu.gpr[r]), cpu.psw.address),
        ([0x40, 0x40, USER + 0x184, 0x5000], dsp_exit(5))
    );
    // CP's LH of a mask: its sign bit reaches CR0's bit 0.
    let (cpu, _) = dispatched(|cpu, mem| {
        externals(cpu, mem);
        words(mem, 0x5008, &[0x0000_8000]);
        words(mem, USER + 0x0C, &[0x8000_0000]);
    });
    assert_eq!(
        (cpu.gpr[4], cpu.gpr[6], cpu.psw.address),
        (0x8000_0000, 0x5000, dsp_exit(5))
    );
    // None enabled: the walk to the end, then dispatched (R5 the last
    // element, R4 zero, R6 from UNSTIO); masked off: not walked.
    let (cpu, _) = dispatched(|cpu, mem| {
        externals(cpu, mem);
        words(mem, USER + 0x0C, &[0x01]);
    });
    assert_eq!(
        ([3, 4, 5, 6].map(|r| cpu.gpr[r]), cpu.psw.address),
        ([0x01, 0, 0x5010, 0], dsp_exit(0))
    );
    let (cpu, _) = dispatched(|cpu, mem| {
        externals(cpu, mem);
        put(mem, USER + 0xA8, &[0x06]);
    });
    assert_eq!((cpu.psw.address, cpu.gpr[5]), (dsp_exit(0), 0));
}

#[test]
fn dsp0_with_an_io_interruption_the_machine_takes() {
    // EC: channel 0 pending, CR2 (the ECBLOK's) enabling it; R1 the
    // ECBLOK, R6 the pending bits, R7 the enabled ones, cc 1.
    let io = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, USER + 0x6A, &0x8000u16.to_be_bytes());
        words(mem, USER + 0x0C, &[ECBLOK]);
        words(mem, ECBLOK + 8, &[0xC000_0000]);
    };
    let (cpu, _) = dispatched(io);
    assert_eq!(
        ([1, 6, 7].map(|r| cpu.gpr[r]), cpu.psw.address, cpu.psw.cc),
        ([ECBLOK, 0x8000_0000, 0x8000_0000], dsp_exit(6), 1)
    );
    // The I/O mask off: dispatched; CR2 not enabling it: dispatched.
    let (cpu, _) = dispatched(|cpu, mem| {
        io(cpu, mem);
        put(mem, USER + 0xA8, &[0x05]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
    let (cpu, _) = dispatched(|cpu, mem| {
        io(cpu, mem);
        words(mem, ECBLOK + 8, &[0x4000_0000]);
    });
    assert_eq!((cpu.psw.address, cpu.gpr[7]), (dsp_exit(0), 0));
    // BC: the PSW's channel masks, and for a machine with its own DAT and
    // the I/O mask on, CR2's higher channels.
    let bc = |cpu: &mut Cpu, mem: &MainStorage| {
        io(cpu, mem);
        put(mem, USER + 0x5D, &[0x00]);
        put(mem, USER + 0xA8, &[0x80, 0x05, 0, 0]);
    };
    let (cpu, _) = dispatched(bc);
    assert_eq!(
        ([6, 7].map(|r| cpu.gpr[r]), cpu.psw.address),
        ([0x8000_0000, 0x8000_0000], dsp_exit(6))
    );
    // The BC PSW's bits 6 and 7 are not channel masks; without its own
    // DAT the machine's CR2 does not count.
    let (cpu, _) = dispatched(|cpu, mem| {
        bc(cpu, mem);
        put(mem, USER + 0x6A, &0x0200u16.to_be_bytes());
        put(mem, USER + 0xA8, &[0x03]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
    let (cpu, _) = dispatched(|cpu, mem| {
        bc(cpu, mem);
        put(mem, USER + 0x6A, &0x0040u16.to_be_bytes());
        put(mem, USER + 0xA8, &[0x02]);
        words(mem, ECBLOK + 8, &[0xFFC0_0000]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
    let (cpu, _) = dispatched(|cpu, mem| {
        bc(cpu, mem);
        put(mem, USER + 0x6A, &0x0040u16.to_be_bytes());
        put(mem, USER + 0x5C, &[0x40]);
        put(mem, USER + 0xA8, &[0x02]);
        words(mem, ECBLOK + 8, &[0xFFC0_0000]);
    });
    assert_eq!(
        ([1, 7, 15].map(|r| cpu.gpr[r]), cpu.psw.address),
        ([ECBLOK, 0x0040_0000, 0x03C0_0000], dsp_exit(6))
    );
}

#[test]
fn dsp0_charges_the_running_user() {
    let (cpu, mem) = dispatched(running);
    // CPSTATUS CP running supervisor; the CPU timer into VMTTIME (CHARGE
    // STOP); R1 the interval timer, stored as QUANTUM, R0 the old QUANTUM
    // less QUANTUMR; the problem-state time less the time since it
    // started (R2-R5); the machine's timer at its location 80 less R0
    // (R2 its real address, R5 the new value); CR1 VMSEG; R8 the link of
    // CP's BAL to INCPROBT (cc 2, VMTTIME above VMTMINQ), R9 that of its
    // BAL to RUNTIME (cc 3). Then dispatched.
    assert_eq!(byte(&mem, 0x348), 0x28);
    assert_eq!(
        read(&mem, USER + 0x80, 8),
        0x0000_0123_4567_8900u64.to_be_bytes()
    );
    assert_eq!(word(&mem, 0x54), 0x1000);
    assert_eq!(read(&mem, 0x328, 8), 0x0000_0000_000F_C000u64.to_be_bytes());
    assert_eq!(word(&mem, 0xA050), 0x2000 - 0x500);
    assert_eq!(
        [0, 1, 2, 3, 4, 5, 8, 9].map(|r| cpu.gpr[r]),
        [
            0x500,
            0x1000,
            0xA050,
            0x000F_C000,
            0,
            0x2000 - 0x500,
            0xA000_0000 | (dsp_exit(8) + 0x4C),
            0xB000_0000 | DMKDSPC4
        ]
    );
    assert_eq!((cpu.cr[1], cpu.psw.address), (SEGMENTS, dsp_exit(0)));
}

#[test]
fn dsp0_switches_the_charge_to_the_running_user() {
    // R11 another user: the CPU timer into its VMTTIME, R11 the running
    // user, the CPU timer from its VMTTIME, R1 QUANTUMR.
    let (cpu, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        cpu.gpr[11] = OTHER;
    });
    assert_eq!(
        read(&mem, OTHER + 0x80, 8),
        0x0000_0123_4567_8900u64.to_be_bytes()
    );
    assert_eq!(
        read(&mem, USER + 0x80, 8),
        0x0000_0200_0000_0000u64.to_be_bytes()
    );
    // The CPU timer set (less the instruction's own time).
    assert_eq!(cpu.gpr[11], USER);
    assert!((0x0000_01FF_0000_0000..=0x0000_0200_0000_0000).contains(&cpu.cpu_timer));
    assert_eq!((cpu.gpr[1], word(&mem, 0x54)), (0x300, 0x300));
}

#[test]
fn dsp0_ends_the_time_slice_and_the_queue_s_allowance() {
    // The interval timer not positive: VMDSP off, VMTSEND on; VMTTIME not
    // above VMTMINQ: VMQSEND on, and cc 1 in R8's link.
    let (cpu, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0x50, &[0]);
        put(mem, USER + 0x59, &[0x80]);
        put(mem, USER + 0x88, &0x0000_0200_0000_0000u64.to_be_bytes());
        cpu.cpu_timer = 0x0000_0123_0000_0000;
    });
    assert_eq!(byte(&mem, USER + 0x59), 0x60);
    assert_eq!(cpu.gpr[8] >> 24, 0x90);
    // VMTTIME equal to it is not above it.
    let (cpu, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, USER + 0x59, &[0x80]);
        put(mem, USER + 0x88, &0x0000_0123_4500_0000u64.to_be_bytes());
        cpu.cpu_timer = 0x0000_0123_4500_0000;
    });
    assert_eq!((byte(&mem, USER + 0x59), cpu.gpr[8] >> 24), (0x20, 0x90));
    // VMTTIME above it (cc 2), the timer positive: VMDSTAT as it was.
    let (_, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, USER + 0x59, &[0x80]);
    });
    assert_eq!(byte(&mem, USER + 0x59), 0x80);
}

#[test]
fn dsp0_where_the_machine_s_interval_timer_is_not_cp_s() {
    // The VM assist keeps it (VMMCR6 X'81'), or there is none
    // (VMTLEVEL): back, CR1 as it was, the timer untouched. Then
    // dispatched.
    for (at, v) in [(0x17C, 0x81), (0x62, 0x00)] {
        let (cpu, mem) = dispatched(|cpu, mem| {
            running(cpu, mem);
            put(mem, USER + at, &[v]);
        });
        assert_eq!((word(&mem, 0xA050), cpu.cr[1]), (0x2000, 0x9F00));
        assert_eq!(cpu.psw.address, dsp_exit(0));
        assert_eq!(cpu.gpr[0], 0x800);
    }
    // Only one of VMMCR6's two bits: CP's timer after all.
    let (_, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, USER + 0x17C, &[0x80]);
    });
    assert_eq!(word(&mem, 0xA050), 0x2000 - 0x500);
    // Location 80 not resident: the timer in the VMBLOK (VMTIMER).
    let (cpu, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, PAGES, &0x0008u16.to_be_bytes());
        words(mem, USER + 0x6C, &[0x900]);
    });
    assert_eq!((cpu.gpr[2], word(&mem, USER + 0x6C)), (USER + 0x6C, 0x400));
}

#[test]
fn dsp0_queues_the_timer_interruption_below_zero() {
    // The timer less R0 below zero: XINTQUE, R3 0, R4 the code and mask
    // X'00800080', VMDSP off, cc by VMDSTAT.
    let (cpu, mem) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0xA050, &[0x100]);
        put(mem, USER + 0x59, &[0x88]);
    });
    assert_eq!(
        ([3, 4, 5].map(|r| cpu.gpr[r]), cpu.psw.address, cpu.psw.cc),
        ([0, 0x0080_0080, 0xFFFF_FC00], dsp_exit(2), 1)
    );
    assert_eq!(byte(&mem, USER + 0x59), 0x08);
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0xA050, &[0x100]);
        put(mem, USER + 0x59, &[0x80]);
    });
    assert_eq!(cpu.psw.cc, 0);
    // Exactly zero is no borrow.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0xA050, &[0x500]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
}

#[test]
fn dsp0_unlocks_after_an_io_interruption_of_the_running_machine() {
    // DMKDSPC4: the I/O old PSW's X'04' and VMDSP on: UNLOCK, cc 3.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, 0x38, &[0x04]);
        put(mem, USER + 0x59, &[0x80]);
        put(mem, USER + 0x62, &[0x00]);
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp_exit(9), 3));
    // VMDSP on alone: on as usual.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, USER + 0x59, &[0x80]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
    // VMDSP off: on as usual.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        put(mem, 0x38, &[0x04]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(0));
}

#[test]
fn dsp0_leaves_hrc006dk_s_case_to_cp() {
    // QUANTUM below QUANTUMR, the machine's timer CP's: before anything
    // changes, CP's own code.
    declines(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        running(cpu, mem);
        words(mem, 0x54, &[0x200]);
    });
    // With one of VMMCR6's two bits only: CP's own code too.
    declines(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        running(cpu, mem);
        words(mem, 0x54, &[0x200]);
        put(mem, USER + 0x17C, &[0x80]);
    });
    // An overflow with a negative result is not negative for CP's BNM.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0x54, &[0x7FFF_FFFF]);
        words(mem, 0x4C, &[0xFFFF_FFFF]);
    });
    assert_eq!(cpu.gpr[0], 0x8000_0000);
    // Not with the timer kept by the assist, or none, or an overflow.
    for (at, v) in [(USER + 0x17C, 0x81u8), (USER + 0x62, 0x00)] {
        let (cpu, _) = dispatched(|cpu, mem| {
            running(cpu, mem);
            words(mem, 0x54, &[0x200]);
            put(mem, at, &[v]);
        });
        assert_eq!(cpu.psw.address, dsp_exit(0));
    }
    // An overflow is not negative for CP's BNM: on with R0 X'7FFFFFFF',
    // the timer below zero.
    let (cpu, _) = dispatched(|cpu, mem| {
        running(cpu, mem);
        words(mem, 0x54, &[0x8000_0000]);
        words(mem, 0x4C, &[1]);
    });
    assert_eq!((cpu.gpr[0], cpu.psw.address), (0x7FFF_FFFF, dsp_exit(2)));
}

// ---------------------------------------------------------------------
// DSP0 for the VM/SP line (D121)
// ---------------------------------------------------------------------

/// DSP0 with `cp-assist-vmsp`, after [`dispatcher`] and `setup`: one step
/// that completes.
fn vmsp_dispatched(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (mut cpu, mem) = vmsp(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    (cpu, mem)
}

/// With `cp-assist-vmsp` the instruction is a no-op: CP's own code after
/// it runs, nothing changed.
fn vmsp_declines(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut cpu, mem) = vmsp(program, setup);
    let (gpr, cc, before) = (*cpu.gpr, cpu.psw.cc, read(&mem, 0, 64 * 1024));
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, PROGRAM + 6);
    assert_eq!((*cpu.gpr, cpu.psw.cc), (gpr, cc));
    assert!(read(&mem, 0, 64 * 1024) == before, "storage changed");
}

#[test]
fn the_vmsp_dsp0_is_ce_s_where_runtime_does_not_run() {
    // CP in its wait, a stacked request, a user not runnable, a PER event
    // pending, an external and an I/O interruption the machine takes.
    let cases: [fn(&mut Cpu, &MainStorage); 6] = [
        |_, mem| put(mem, 0x348, &[0x80]),
        |_, _| {},
        |_, mem| put(mem, USER + 0x58, &[0x20]),
        |_, mem| put(mem, USER + 0x63, &[0x40]),
        externals,
        |_, mem| {
            put(mem, USER + 0x6A, &0x8000u16.to_be_bytes());
            words(mem, USER + 0x0C, &[ECBLOK]);
            words(mem, ECBLOK + 8, &[0xC000_0000]);
        },
    ];
    for setup in cases {
        let step = as_with_cp_assist(&DSP0, |cpu, mem| {
            dispatcher(cpu, mem);
            setup(cpu, mem);
        });
        assert_eq!(step, Step::Executed);
    }
}

#[test]
fn the_vmsp_dsp0_runtime_is_r5_s() {
    // R5's RUNTIME: R10 R13 + F4096 (X'4CC'); R8's link X'52' after
    // RUNTIME's start; location 80 at VMVP0 (X'1F8') + X'50', CR1 as it
    // was. Storage and the other registers as CE's.
    let r5 = |cpu: &mut Cpu, mem: &MainStorage| {
        dispatcher(cpu, mem);
        running(cpu, mem);
        words(mem, 0x4CC, &[0x1000]);
        words(mem, USER + 0x1F8, &[0xA000]);
        cpu.gpr[10] = 0xEEEE_EEEE;
    };
    let (mut sp, mem_sp) = vmsp(&DSP0, r5);
    let (mut ce, mem_ce) = cp(&DSP0, true, r5);
    assert_eq!(sp.step(&mem_sp), Step::Executed);
    assert_eq!(ce.step(&mem_ce), Step::Executed);
    assert_eq!(
        [2, 8, 10].map(|r| sp.gpr[r]),
        [0xA050, 0xA000_0000 | (dsp_exit(8) + 0x52), CCWSAVE + 0x1000]
    );
    assert_eq!((sp.cr[1], sp.psw.address), (0x9F00, dsp_exit(0)));
    assert_eq!(word(&mem_sp, 0xA050), 0x2000 - 0x500);
    assert_eq!(read(&mem_sp, 0, 64 * 1024), read(&mem_ce, 0, 64 * 1024));
    let others = |cpu: &Cpu| {
        (0..16)
            .filter(|r| !matches!(r, 8 | 10))
            .map(|r| cpu.gpr[r])
            .collect::<Vec<_>>()
    };
    assert_eq!((others(&sp), sp.psw.cc), (others(&ce), ce.psw.cc));
    // VMVP0 zero: the timer in the VMBLOK (VMTIMER).
    let (cpu, mem) = vmsp_dispatched(|cpu, mem| {
        r5(cpu, mem);
        words(mem, USER + 0x1F8, &[0]);
        words(mem, USER + 0x6C, &[0x900]);
    });
    assert_eq!(
        (cpu.gpr[2], word(&mem, USER + 0x6C), word(&mem, 0xA050)),
        (USER + 0x6C, 0x400, 0x2000)
    );
    // VMVP0 alone counts, not the machine's page table; LA keeps 24 bits.
    let (cpu, mem) = vmsp_dispatched(|cpu, mem| {
        r5(cpu, mem);
        put(mem, PAGES, &0x0008u16.to_be_bytes());
        words(mem, USER + 0x1F8, &[0xFF00_A000]);
    });
    assert_eq!((cpu.gpr[2], word(&mem, 0xA050)), (0xA050, 0x1B00));
    // HRC006DK's case: CP's own code, as with CE's.
    vmsp_declines(&DSP0, |cpu, mem| {
        r5(cpu, mem);
        words(mem, 0x54, &[0x200]);
    });
}

#[test]
fn the_vmsp_dsp0_keeps_a_mask_s_16_bits() {
    // R5's N with XRIGHT16: a mask's bit 0 does not reach CR0's bit 0, as
    // CE's LH has it. None enabled: dispatched (R4 zero, R5 the last
    // element, R6 from UNSTIO).
    let (cpu, _) = vmsp_dispatched(|cpu, mem| {
        externals(cpu, mem);
        words(mem, 0x5008, &[0x0000_8000]);
        words(mem, USER + 0x0C, &[0x8000_0000]);
    });
    assert_eq!(
        ([4, 5, 6].map(|r| cpu.gpr[r]), cpu.psw.address),
        ([0, 0x5010, 0], dsp_exit(0))
    );
    // CR0's bit 16 enables it.
    let (cpu, _) = vmsp_dispatched(|cpu, mem| {
        externals(cpu, mem);
        words(mem, 0x5008, &[0x0000_8000]);
        words(mem, USER + 0x0C, &[0x8000_8000]);
    });
    assert_eq!(
        (cpu.gpr[4], cpu.gpr[6], cpu.psw.address),
        (0x8000, 0x5000, dsp_exit(5))
    );
}

#[test]
fn the_vmsp_dsp0_leaves_the_v_r_user_s_io_to_cp() {
    // UNSTIO with R11 the V=R user (AVMREAL, X'3A0'): R5's CP looks at
    // its QVM interruptions first; CP's own code.
    vmsp_declines(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        words(mem, 0x3A0, &[USER]);
    });
    // R11 switched to the running user by RUNTIME.
    vmsp_declines(&DSP0, |cpu, mem| {
        dispatcher(cpu, mem);
        running(cpu, mem);
        words(mem, 0x3A0, &[USER]);
        words(mem, USER + 0x1F8, &[0xA000]);
        cpu.gpr[11] = OTHER;
    });
    // An exit before UNSTIO, another V=R user: assisted.
    let (cpu, _) = vmsp_dispatched(|_, mem| {
        words(mem, 0x3A0, &[USER]);
        put(mem, USER + 0x63, &[0x40]);
    });
    assert_eq!(cpu.psw.address, dsp_exit(4));
    let (cpu, _) = vmsp_dispatched(|_, mem| words(mem, 0x3A0, &[OTHER]));
    assert_eq!(cpu.psw.address, dsp_exit(0));
    // CE's code has no such test.
    let (cpu, _) = dispatched(|_, mem| words(mem, 0x3A0, &[USER]));
    assert_eq!(cpu.psw.address, dsp_exit(0));
}

// ---------------------------------------------------------------------
// PTRLK, PTRUL: a frame locked and unlocked for I/O
// ---------------------------------------------------------------------

/// PTRLK LOCKLIST,0(2) and PTRUL DMKPTRPL,0(2): LOCKLIST at X'880' (the
/// core table's address), DMKPTRPL at X'890' (the real storage size
/// X'10000', the core table's address).
const PTRLK: [u8; 6] = [0xE6, 0x02, 0x08, 0x80, 0x20, 0x00];
const PTRUL: [u8; 6] = [0xE6, 0x03, 0x08, 0x90, 0x20, 0x00];

/// The frame at real X'B000' (R2 X'B234'), R0-R5 X'0000000r', R14 the
/// caller.
fn frame(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    words(mem, 0x880, &[CORE]);
    words(mem, 0x890, &[0x1_0000, CORE]);
    for r in 0..6 {
        cpu.gpr[r] = r as u32;
    }
    cpu.gpr[2] = 0xB234;
    cpu.gpr[14] = 0x4000_0000 | CALLER;
    cpu.gpr[15] = 0x1515;
}

fn locks(program: &[u8], count: u32, flags: u8) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(program, |cpu, mem| {
        frame(cpu, mem);
        words(mem, CORE + 0xB4, &[count]);
        put(mem, CORE + 0xB8, &[flags]);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, CALLER));
    (cpu, mem)
}

#[test]
fn ptrlk_locks_the_frame() {
    // Not locked: count 1, the flag on; locked: one more. R2-R5 at
    // BALR2, R15 zero, cc 0, the rest as it was.
    let (cpu, mem) = locks(&PTRLK, 9, 0x02);
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)),
        (1, 0x82)
    );
    assert_eq!(
        [0x248, 0x24C, 0x250, 0x254].map(|a| word(&mem, a)),
        [0xB234, 3, 4, 5]
    );
    assert_eq!(
        ([0, 1, 2, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([0, 1, 0xB234, 0], 0)
    );
    let (_, mem) = locks(&PTRLK, 9, 0x80);
    assert_eq!(word(&mem, CORE + 0xB4), 10);
}

#[test]
fn ptrul_unlocks_the_frame_once() {
    // Still locked: count one less, cc 2; R0-R4 at BALRSAVE, registers
    // as they were.
    let (cpu, mem) = locks(&PTRUL, 3, 0x82);
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)),
        (2, 0x82)
    );
    assert_eq!(
        [0x240, 0x244, 0x248, 0x24C, 0x250].map(|a| word(&mem, a)),
        [0, 1, 0xB234, 3, 4]
    );
    assert_eq!(
        ([0, 2, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([0, 0xB234, 0x1515], 2)
    );
    // At zero: the I/O and CP lock flags off, cc of CP's NI.
    let (cpu, mem) = locks(&PTRUL, 1, 0x8A);
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8), cpu.psw.cc),
        (0, 0x08, 1)
    );
    let (cpu, mem) = locks(&PTRUL, 1, 0x82);
    assert_eq!((byte(&mem, CORE + 0xB8), cpu.psw.cc), (0, 0));
    // A count of X'80000000' less one overflows: not negative for CP's
    // BNM, and not positive for its BP.
    let (cpu, mem) = locks(&PTRUL, 0x8000_0000, 0x82);
    assert_eq!(
        (word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8), cpu.psw.cc),
        (0x7FFF_FFFF, 0, 0)
    );
}

#[test]
fn ptrul_leaves_cp_s_abends_to_cp() {
    // The address not below the real storage size (R2 compared whole),
    // the frame not locked, the count at zero.
    for (r2, count, flags) in [
        (0x1_0000, 1, 0x80),
        (0x0100_B234, 1, 0x80),
        (0xB234, 1, 0x02),
        (0xB234, 0, 0x80),
    ] {
        declines(&PTRUL, |cpu, mem| {
            frame(cpu, mem);
            cpu.gpr[2] = r2;
            // The entry of the frame R2 names, whichever it is.
            let entry = CORE + ((r2 & 0x00FF_F000) >> 8);
            words(mem, entry + 4, &[count]);
            put(mem, entry + 8, &[flags]);
        });
    }
    // A frame above 16M (extended real addressing, a real storage size
    // of 64M) is CP's.
    declines(&PTRUL, |cpu, mem| {
        frame(cpu, mem);
        words(mem, 0x890, &[0x0400_0000]);
        cpu.gpr[2] = 0x0100_B234;
        words(mem, CORE + 0xB4, &[1]);
        put(mem, CORE + 0xB8, &[0x80]);
    });
    // Just below the size: unlocked.
    let (_, mem, _) = once(&PTRUL, |cpu, mem| {
        frame(cpu, mem);
        cpu.gpr[2] = 0xFFFF;
        words(mem, CORE + 0xF4, &[2]);
        put(mem, CORE + 0xF8, &[0x80]);
    });
    assert_eq!(word(&mem, CORE + 0xF4), 1);
}

#[test]
fn ptrlk_leaves_a_frame_above_16m_to_cp() {
    // R2 whole: VM/ESA 370 locks frames above 16M, which the operand's
    // 24 bits would take for the frame 16M lower (D122).
    declines(&PTRLK, |cpu, mem| {
        frame(cpu, mem);
        cpu.gpr[2] = 0x0100_B234;
        words(mem, CORE + 0xB4, &[1]);
        put(mem, CORE + 0xB8, &[0x80]);
    });
}

#[test]
fn the_vmsp_ptrlk_and_ptrul_are_ce_s() {
    // DMKPTRLK's first lines are CP's, before the instruction; the rest,
    // and PTRUL with the cases it leaves to CP, are CE's.
    for program in [PTRLK, PTRUL] {
        for (r2, count, flags) in [
            (0xB234, 9, 0x02),
            (0xB234, 9, 0x80),
            (0xB234, 3, 0x82),
            (0xB234, 1, 0x8A),
            (0xB234, 1, 0x02),
            (0xB234, 0, 0x80),
            (0x1_0000, 1, 0x80),
            (0x0100_B234, 1, 0x80),
        ] {
            as_with_cp_assist(&program, |cpu, mem| {
                frame(cpu, mem);
                cpu.gpr[2] = r2;
                let entry = CORE + ((r2 & 0x00FF_F000) >> 8);
                words(mem, entry + 4, &[count]);
                put(mem, entry + 8, &[flags]);
            });
        }
    }
}

// ---------------------------------------------------------------------
// ZAPPAGE, ZAPSEGS: shadow tables invalidated
// ---------------------------------------------------------------------

/// ZAPPAGE ARCHTECT,0(9) and ZAPSEGS ARCHTECT,EXTSHCR1(10): DMKVAT's
/// architecture table at X'A00' (rows of 32 bytes; row X'40' 2K pages,
/// PINVBIT X'04', PAGTLEN 64; row X'80' 4K pages, X'08', 32).
const ZAPPAGE: [u8; 6] = [0xE6, 0x0B, 0x0A, 0x00, 0x90, 0x00];
const ZAPSEGS: [u8; 6] = [0xE6, 0x0A, 0x0A, 0x00, 0xA0, 0x44];
const ARCHTECT: u32 = 0xA00;
/// The shadow segment table, of 16 entries (EXTSHLEN 64, the length code
/// in EXTSHCR1 zero), and the page tables of its first and its last entry.
const SHADOW: u32 = 0xD000;

fn shadows(cpu: &mut Cpu, mem: &MainStorage) {
    put(mem, ARCHTECT + 0x48, &[0x04]);
    put(mem, ARCHTECT + 0x52, &64u16.to_be_bytes());
    put(mem, ARCHTECT + 0x88, &[0x08]);
    put(mem, ARCHTECT + 0x92, &32u16.to_be_bytes());
    words(mem, SHADOW, &[0x0000_D101, 0x0000_0000]);
    words(mem, SHADOW + 60, &[0x0000_D141]);
    put(mem, 0xD100, &[0xEE; 0x80]);
    words(mem, ECBLOK + 0x44, &[SHADOW]);
    words(mem, ECBLOK + 0x48, &[0x0040_0040]);
    cpu.gpr[6] = SHADOW;
    cpu.gpr[9] = 0x80;
    cpu.gpr[10] = ECBLOK;
    cpu.gpr[1] = 0x1111;
    cpu.gpr[8] = 0x4000_0000 | CALLER;
    cpu.gpr[14] = 0x4000_0000 | CALLER;
}

#[test]
fn zappage_fills_the_page_table() {
    // The entry valid, its table X'08' bytes for PAGTLEN; R0 the table's
    // end, R1 zero, R14 the return without its byte 0, R15 the pad, cc 2
    // (CP's MVCL).
    let (cpu, mem, _) = once(&ZAPPAGE, shadows);
    assert_eq!(cpu.psw.address, CALLER);
    assert_eq!(word(&mem, SHADOW), 0xD100);
    assert_eq!(
        read(&mem, 0xD100, 33),
        [[0x08; 32].as_slice(), &[0xEE]].concat()
    );
    assert_eq!(
        ([0, 1, 14, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([0xD120, 0, CALLER, 0x0800_0000], 2)
    );
    // The 2K row: X'04' bytes, 64 of them.
    let (_, mem, _) = once(&ZAPPAGE, |cpu, mem| {
        shadows(cpu, mem);
        cpu.gpr[9] = 0x40;
    });
    assert_eq!(
        read(&mem, 0xD100, 65),
        [[0x04; 64].as_slice(), &[0xEE]].concat()
    );
    // A page table across a 4K boundary.
    let (cpu, mem, _) = once(&ZAPPAGE, |cpu, mem| {
        shadows(cpu, mem);
        words(mem, SHADOW, &[0x0000_BFF9]);
        put(mem, 0xBFF8, &[0xEE; 0x20]);
    });
    assert_eq!((cpu.psw.address, cpu.gpr[0]), (CALLER, 0xC018));
    assert_eq!(read(&mem, 0xBFF8, 32), [0x08; 32]);
    // No page table: nothing done, R0 zero, cc 0, R14 as it was.
    let (cpu, mem, _) = once(&ZAPPAGE, |cpu, mem| {
        shadows(cpu, mem);
        cpu.gpr[6] = SHADOW + 4;
        words(mem, SHADOW + 4, &[0x0000_0001]);
    });
    assert_eq!(
        (cpu.gpr[0], cpu.gpr[14], cpu.psw.cc, word(&mem, SHADOW + 4)),
        (0, 0x4000_0000 | CALLER, 0, 1)
    );
}

#[test]
fn zapsegs_invalidates_the_shadow_segment_table() {
    // Every entry invalid, then valid with its pages invalid where it has
    // a table; the PTLB request; R4 4, R5 the last entry, R6 after it, R15
    // PREFIXB, cc 1, back through R8; R0, R1, R14 of the last ZAPPAGE.
    let (cpu, mem, _) = once(&ZAPSEGS, shadows);
    assert_eq!(cpu.psw.address, CALLER);
    assert_eq!(
        [SHADOW, SHADOW + 4, SHADOW + 60, SHADOW + 64].map(|a| word(&mem, a)),
        [0xD100, 0x0000_0001, 0xD140, 0]
    );
    assert_eq!(
        read(&mem, 0xD100, 0x61),
        [[0x08; 0x20], [0xEE; 0x20], [0x08; 0x20]].concat()[..]
            .iter()
            .chain(&[0xEE])
            .copied()
            .collect::<Vec<u8>>()
    );
    assert_eq!(byte(&mem, 0x69B), 0x02);
    assert_eq!(
        ([0, 1, 4, 5, 6, 14, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        (
            [0xD160, 0, 4, SHADOW + 63, SHADOW + 64, PROGRAM + 0x22, 0],
            1
        )
    );
    // The last entry without a table: R14 the link of CP's BAL (cc 1),
    // R0 zero; the other CPU's request through PREFIXB.
    let (cpu, mem, _) = once(&ZAPSEGS, |cpu, mem| {
        shadows(cpu, mem);
        words(mem, SHADOW + 60, &[0]);
        words(mem, 0x664, &[0xE000]);
    });
    assert_eq!(
        [0, 6, 14, 15].map(|r| cpu.gpr[r]),
        [0, SHADOW + 64, 0x9000_0000 | (PROGRAM + 0x22), 0xE000]
    );
    assert_eq!((byte(&mem, 0x69B), byte(&mem, 0xE69B)), (0x02, 0x02));
    // A table of 32 entries of which 16 are in use (a machine that has
    // set a smaller length in its control register 1): all of them.
    let (cpu, mem, _) = once(&ZAPSEGS, |cpu, mem| {
        shadows(cpu, mem);
        words(mem, ECBLOK + 0x48, &[0x0080_0040]);
    });
    assert_eq!(cpu.psw.address, CALLER);
    assert_eq!(
        [SHADOW + 60, SHADOW + 124, SHADOW + 128].map(|a| word(&mem, a)),
        [0xD140, 1, 0]
    );
    // EXTSHCR1 with a length code in byte 0: 32 entries in use.
    let (cpu, mem, _) = once(&ZAPSEGS, |cpu, mem| {
        shadows(cpu, mem);
        words(mem, ECBLOK + 0x44, &[0x0100_0000 | SHADOW]);
        words(mem, ECBLOK + 0x48, &[0x0080_0080]);
    });
    assert_eq!(cpu.psw.address, CALLER);
    assert_eq!(
        [SHADOW + 60, SHADOW + 124, SHADOW + 128].map(|a| word(&mem, a)),
        [0xD140, 1, 0]
    );
}

#[test]
fn zapsegs_without_the_table_s_lengths_is_left_to_cp() {
    // An address, as the VM/SP line's ECBLOK has there; the length in use
    // not that of EXTSHCR1's code; the whole table shorter than the part
    // in use, or no multiple of 64 bytes. After the table a word that
    // would be an entry, whose page table would be filled.
    let lengths = [
        (0x00u32, 0x007F_5000u32),
        (0x00, 0x0012_0008),
        (0x0F, 0x0400_0040),
        (0x01, 0x0040_0080),
        (0x00, 0x0000_0040),
        (0x00, 0x0050_0040),
    ];
    for (code, len) in lengths {
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            shadows(cpu, mem);
            words(mem, SHADOW + 64, &[0x0000_E000]);
            words(mem, ECBLOK + 0x44, &[code << 24 | SHADOW]);
            words(mem, ECBLOK + 0x48, &[len]);
        };
        let (mut with, mem_with) = cp(&ZAPSEGS, true, setup);
        let (off, mem_off) = cp(&ZAPSEGS, true, setup);
        assert_eq!(with.step(&mem_with), Step::Executed);
        assert_eq!(with.psw.address, PROGRAM + 6);
        assert_eq!((&with.gpr, with.psw.cc), (&off.gpr, off.psw.cc));
        assert!(
            read(&mem_with, 0, 64 * 1024) == read(&mem_off, 0, 64 * 1024),
            "{code:02X} {len:04X}"
        );
    }
}

#[test]
fn the_vmsp_zappage_is_ce_s() {
    // DMKVATZP and DMKVAUZP are CE's code with CE's table, in R5 and in
    // VM/ESA 370 (D122 G4): a page table filled (the 4K and the 2K row,
    // and across a 4K boundary), no page table (cc 0), and a row of
    // length zero.
    let cases: [Setup; 5] = [
        shadows,
        |cpu, mem| {
            shadows(cpu, mem);
            cpu.gpr[9] = 0x40;
        },
        |cpu, mem| {
            shadows(cpu, mem);
            words(mem, SHADOW, &[0x0000_BFF9]);
            put(mem, 0xBFF8, &[0xEE; 0x20]);
        },
        |cpu, mem| {
            shadows(cpu, mem);
            cpu.gpr[6] = SHADOW + 4;
            words(mem, SHADOW + 4, &[0x0000_0001]);
        },
        |cpu, mem| {
            shadows(cpu, mem);
            cpu.gpr[9] = 0x60;
        },
    ];
    for setup in cases {
        assert_eq!(as_with_cp_assist(&ZAPPAGE, setup), Step::Executed);
    }
    // The row of length zero (as DMKVAT's unused rows X'40' and X'60'):
    // cc 0 with a page table there, which CP's caller takes for none; the
    // entry valid, nothing filled, R0 the table, R15 the pad (zero).
    let (mut sp, mem) = vmsp(&ZAPPAGE, |cpu, mem| {
        shadows(cpu, mem);
        cpu.gpr[9] = 0x60;
    });
    assert_eq!(sp.step(&mem), Step::Executed);
    assert_eq!(
        (
            sp.psw.address,
            sp.psw.cc,
            word(&mem, SHADOW),
            byte(&mem, 0xD100)
        ),
        (CALLER, 0, 0xD100, 0xEE)
    );
    assert_eq!([0, 15].map(|r| sp.gpr[r]), [0xD100, 0]);
}

#[test]
fn the_vmsp_zapsegs_is_left_to_cp() {
    // The VM/SP line's CP does not issue it; where it were issued, CP's
    // own ZAPSEGS follows: a no-op, with X'48' of the ECBLOK EXTSTOF, the
    // first STOBLOK's address, and not CE's EXTSHLEN.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        shadows(cpu, mem);
        words(mem, ECBLOK + 0x48, &[0x0000_5000]);
    };
    let (mut with, mem_with) = vmsp(&ZAPSEGS, setup);
    let (mut off, mem_off) = vmsp(&ZAPSEGS, |cpu, mem| {
        setup(cpu, mem);
        cpu.cr[6] = 0;
    });
    assert_eq!(with.step(&mem_with), Step::Executed);
    assert_eq!(off.step(&mem_off), Step::Executed);
    assert_eq!(with.psw.address, PROGRAM + 6);
    assert_eq!((with.psw, &with.gpr), (off.psw, &off.gpr));
    assert_eq!(read(&mem_with, 0, 64 * 1024), read(&mem_off, 0, 64 * 1024));
}

// ---------------------------------------------------------------------
// SHARED: a shared system's pages unchanged
// ---------------------------------------------------------------------

/// SHARED 0(11).
const SHARED: [u8; 6] = [0xE6, 0x13, 0xB0, 0x00, 0x00, 0x00];

/// The machine (`channel`'s tables: segment 0 with pages 0-2 at real
/// X'A000'-X'C000') with a shared system: a VMABLOK at X'5000', its
/// SHRTABLE at X'5100' with one shared segment, 0. R0-R15 X'0000000r'.
fn sharing(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    words(mem, VMBLOK + 0x10, &[SEGMENTS]);
    words(mem, VMBLOK + 0x19C, &[0x5000]);
    words(mem, 0x5000, &[0, 0x5100]);
    words(mem, 0x5100 + 0x14, &[1, 0x0001_0203]);
    for r in 0..16 {
        cpu.gpr[r] = r as u32;
    }
    cpu.gpr[11] = VMBLOK;
    cpu.gpr[14] = CALLER;
    put(mem, 0x200, &[0xEE; 4]);
}

fn changed(mem: &MainStorage, abs: u64) {
    mem.set_key(abs, ferrite_mem::StorageKey::from_byte(0x02))
        .unwrap();
}

#[test]
fn shared_finds_the_shared_pages_unchanged() {
    // R0-R15 at BALRSAVE, TEMPR0 zero, back with cc 0, registers as they
    // were.
    let (cpu, mem, step) = once(&SHARED, sharing);
    assert_eq!(
        (step, cpu.psw.address, cpu.psw.cc),
        (Step::Executed, CALLER, 0)
    );
    assert_eq!(
        (0..16)
            .map(|r| word(&mem, 0x240 + 4 * r))
            .collect::<Vec<_>>(),
        (0..16)
            .map(|r| if r == 11 {
                VMBLOK
            } else if r == 14 {
                CALLER
            } else {
                r
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(word(&mem, 0x200), 0);
    assert_eq!(cpu.gpr[11], VMBLOK);
    // A change in an invalid page, or in a segment that is invalid: not
    // looked at.
    let (cpu, _, _) = once(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        put(mem, PAGES + 2, &0x00B8u16.to_be_bytes());
        changed(mem, 0xB800);
    });
    assert_eq!(cpu.psw.address, CALLER);
    let (cpu, _, _) = once(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        put(mem, SEGMENTS + 3, &[0x01]);
        changed(mem, 0xA000);
    });
    assert_eq!(cpu.psw.address, CALLER);
    // No shared system: done at once, BALRSAVE and TEMPR0 all the same.
    let (cpu, mem, _) = once(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        words(mem, VMBLOK + 0x19C, &[0]);
    });
    assert_eq!(
        (cpu.psw.address, word(&mem, 0x200), word(&mem, 0x27C)),
        (CALLER, 0, 15)
    );
}

#[test]
fn shared_leaves_a_changed_page_to_cp() {
    // Either 2K half of a valid page in the shared segment.
    for at in [0xA000, 0xA800, 0xB800, 0xC000] {
        declines(&SHARED, |cpu, mem| {
            sharing(cpu, mem);
            changed(mem, at);
        });
    }
    // Segment 0 reached through a second VMABLOK, segments last to
    // first, or a count of zero (CP's loop runs once, with the count's
    // own low byte, zero).
    declines(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        words(mem, 0x5100 + 0x18, &[0x0100_0000]);
        words(mem, 0x5000, &[0x5200, 0x5100]);
        words(mem, 0x5200, &[0, 0x5300]);
        words(mem, 0x5300 + 0x14, &[2, 0x0100_0000]);
        changed(mem, 0xA000);
    });
    declines(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        words(mem, 0x5100 + 0x14, &[0, 0x0101_0101]);
        changed(mem, 0xA000);
    });
    // Two segments, the changed one first in the list: found last.
    declines(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        words(mem, 0x5100 + 0x14, &[2, 0x0001_0000]);
        changed(mem, 0xA000);
    });
    // Segment 4 (its entry at VMSEG + 16), with a changed page.
    declines(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        words(mem, 0x5100 + 0x14, &[1, 0x0400_0000]);
        words(mem, SEGMENTS + 16, &[0xF000_0000 | PAGES]);
        changed(mem, 0xA000);
    });
    // The last of the segment's pages (the entry's length code + 1).
    declines(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        put(mem, SEGMENTS, &[0x20]);
        changed(mem, 0xC000);
    });
}

#[test]
fn the_vmsp_shared_is_ce_s() {
    // DMKVMASH is CE's code in R5 and in VM/ESA 370 (D122 G5): the pages
    // unchanged (cc 0), a change in the second 2K half of a frame only,
    // in the last of a segment's pages, through a second VMABLOK, and no
    // shared system.
    let cases: [Setup; 5] = [
        sharing,
        |cpu, mem| {
            sharing(cpu, mem);
            changed(mem, 0xA800);
        },
        |cpu, mem| {
            sharing(cpu, mem);
            put(mem, SEGMENTS, &[0x20]);
            changed(mem, 0xC800);
        },
        |cpu, mem| {
            sharing(cpu, mem);
            words(mem, 0x5100 + 0x18, &[0x0100_0000]);
            words(mem, 0x5000, &[0x5200, 0x5100]);
            words(mem, 0x5200, &[0, 0x5300]);
            words(mem, 0x5300 + 0x14, &[2, 0x0100_0000]);
            changed(mem, 0xB800);
        },
        |cpu, mem| {
            sharing(cpu, mem);
            words(mem, VMBLOK + 0x19C, &[0]);
            changed(mem, 0xA000);
        },
    ];
    for setup in cases {
        assert_eq!(as_with_cp_assist(&SHARED, setup), Step::Executed);
    }
    // Unchanged: back with cc 0, which DMKATS takes for "unshare
    // without a message"; a change in the second half only: CP's.
    let (mut sp, mem) = vmsp(&SHARED, sharing);
    assert_eq!(sp.step(&mem), Step::Executed);
    assert_eq!((sp.psw.address, sp.psw.cc), (CALLER, 0));
    let (mut sp, mem) = vmsp(&SHARED, |cpu, mem| {
        sharing(cpu, mem);
        changed(mem, 0xA800);
    });
    assert_eq!(sp.step(&mem), Step::Executed);
    assert_eq!(sp.psw.address, PROGRAM + 6);
}

#[test]
fn the_vmsp_shared_takes_a_frame_above_16m_as_vm_esa_370_does() {
    // A page table entry's bits 13 and 14 are bits 6 and 7 of the frame's
    // address (VM/ESA 370's DMKPTSAD, D122 G5): page 0 of the shared
    // segment at X'0100A000' (bit 14) or X'0200A000' (bit 13). Its change
    // there is CP's case, with the frame of the same low bits unchanged;
    // a change in that frame is not the page's. A frame beyond storage
    // (X'0300A000', both bits) is CP's case too.
    let run = |installed: bool, pte: u16, at: u64| {
        let (mut cpu, mem) = cp_sized(34 << 20, &SHARED, installed, |cpu, mem| {
            sharing(cpu, mem);
            put(mem, PAGES, &pte.to_be_bytes());
            changed(mem, at);
        });
        if !installed {
            cpu.facilities.insert(cp_assist_vmsp());
        }
        assert_eq!(cpu.step(&mem), Step::Executed);
        (cpu.psw.address, cpu.psw.cc)
    };
    assert_eq!(run(false, 0x00A2, 0x0100_A800).0, PROGRAM + 6);
    assert_eq!(run(false, 0x00A4, 0x0200_A000).0, PROGRAM + 6);
    assert_eq!(run(false, 0x00A2, 0xA000), (CALLER, 0));
    assert_eq!(run(false, 0x00A4, 0x0100_A000), (CALLER, 0));
    assert_eq!(run(false, 0x00A6, 0xC000).0, PROGRAM + 6);
    // CE's keeps the frame to 24 bits (D137): the frame below 16M.
    assert_eq!(run(true, 0x00A2, 0x0100_A800), (CALLER, 0));
    assert_eq!(run(true, 0x00A2, 0xA000).0, PROGRAM + 6);
}

// ---------------------------------------------------------------------
// FREEX, FRETX (FREE, FRET): CP's free storage
// ---------------------------------------------------------------------

/// FREEX MAXSIZE,BYTBL-1 and FRETX MAXSIZE,DMKFRETL; FREE and FRET with
/// SUBTABLE. MAXSIZE (30) at X'900', SUBTABLE after it; DMKFRETL at
/// X'950' (the core table, C'FREE', DMKFREHI X'E000', BYTBL).
const FREEX: [u8; 6] = [0xE6, 0x14, 0x09, 0x00, 0x09, 0x5B];
const FRETX: [u8; 6] = [0xE6, 0x15, 0x09, 0x00, 0x09, 0x50];
const FREE: [u8; 6] = [0xE6, 0x00, 0x09, 0x04, 0x09, 0x5B];
const FRET: [u8; 6] = [0xE6, 0x01, 0x09, 0x04, 0x09, 0x50];
const SUBTABLE: u32 = 0x904;
const FRETL: u32 = 0x950;

/// Free storage in the frame at X'E000' (its core-table entry marked
/// C'FREE'): the subpool of 1-3 doublewords holds X'E000', then X'E018';
/// that of 19-21 X'E100'. R0-R15 X'0000000r' but R11 the VMBLOK and R14
/// the caller's link.
fn storage(cpu: &mut Cpu, mem: &MainStorage) {
    channel(cpu, mem);
    words(mem, 0x900, &[30]);
    words(mem, FRETL, &[CORE, 0xC6D9_C5C5, 0xE000]);
    let bytbl: Vec<u8> = (0..30u8).map(|n| n / 3 * 4).collect();
    put(mem, FRETL + 0x0C, &bytbl);
    words(mem, CORE + 0xE0, &[0xC6D9_C5C5]);
    words(mem, SUBTABLE, &[0xE000]);
    words(mem, SUBTABLE + 24, &[0xE100]);
    words(mem, 0xE000, &[0xE018]);
    words(mem, 0xE018, &[0]);
    words(mem, 0xE100, &[0]);
    for r in 0..16 {
        cpu.gpr[r] = r as u32;
    }
    cpu.gpr[11] = VMBLOK;
    cpu.gpr[14] = 0x4000_0000 | CALLER;
}

fn freed(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(program, |cpu, mem| {
        storage(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, CALLER));
    (cpu, mem)
}

fn registers(mem: &MainStorage, at: u32) -> Vec<u32> {
    (0..16).map(|r| word(mem, at + 4 * r)).collect()
}

#[test]
fn freex_takes_the_subpool_s_first_block() {
    // R1 the block, the head its successor; R0-R15 at FREESAVE (the block
    // in R1's place), cc 1, the other registers as they were.
    let (cpu, mem) = freed(&FREEX, |cpu, _| cpu.gpr[0] = 2);
    assert_eq!(
        (cpu.gpr[1], word(&mem, SUBTABLE), cpu.psw.cc),
        (0xE000, 0xE018, 1)
    );
    let mut saved = *cpu.gpr;
    assert_eq!(saved[1], 0xE000);
    saved[1] = 0xE000;
    assert_eq!(registers(&mem, 0x280), saved.to_vec());
    assert_eq!([0, 2, 11, 15].map(|r| cpu.gpr[r]), [2, 2, VMBLOK, 15]);
    // CP's trace (TRAC67): X'86' (X'06' with the first bit of an entry of
    // ECPS), R11, R0, the block, R14.
    let (_, mem) = freed(&FREEX, |cpu, mem| {
        cpu.gpr[0] = 2;
        put(mem, 0x400, &[0x04]);
    });
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            [0x86, 0x00, 0x40, 0x00].as_slice(),
            &2u32.to_be_bytes(),
            &0xE000u32.to_be_bytes(),
            &(0x4000_0000 | CALLER).to_be_bytes()
        ]
        .concat()
    );
}

#[test]
fn freex_leaves_it_to_cp() {
    // R0 not positive, above MAXSIZE; an empty subpool (4 doublewords:
    // BYTBL's fourth byte).
    for size in [0, 0xFFFF_FFFF, 31, 4] {
        declines(&FREEX, |cpu, mem| {
            storage(cpu, mem);
            cpu.gpr[0] = size;
        });
    }
    // MAXSIZE smaller: above it.
    declines(&FREEX, |cpu, mem| {
        storage(cpu, mem);
        words(mem, 0x900, &[10]);
        cpu.gpr[0] = 20;
    });
}

#[test]
fn freex_at_maxsize() {
    // 30 doublewords exactly: the subpool of 28-30.
    let (cpu, _) = freed(&FREEX, |cpu, mem| {
        cpu.gpr[0] = 30;
        words(mem, SUBTABLE + 36, &[0xE200]);
        words(mem, 0xE200, &[0]);
    });
    assert_eq!(cpu.gpr[1], 0xE200);
}

#[test]
fn free_has_a_fixed_largest_size() {
    // FREE (levels 18, 19): 30 doublewords, whatever is before SUBTABLE.
    let (cpu, mem) = freed(&FREE, |cpu, mem| {
        words(mem, 0x900, &[10]);
        cpu.gpr[0] = 20;
    });
    assert_eq!((cpu.gpr[1], word(&mem, SUBTABLE + 24)), (0xE100, 0));
    declines(&FREE, |cpu, mem| {
        storage(cpu, mem);
        cpu.gpr[0] = 31;
    });
}

#[test]
fn fretx_puts_the_block_first_on_its_subpool() {
    // The block (R1's address bits) first, chained to the old first one;
    // R0-R15 at FREESAVE with R1 as passed; registers unchanged; cc 2,
    // the block above the old second one.
    let (cpu, mem) = freed(&FRETX, |cpu, _| {
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0x8000_E030;
    });
    assert_eq!((word(&mem, SUBTABLE), word(&mem, 0xE030)), (0xE030, 0xE000));
    assert_eq!(registers(&mem, 0x280)[1], 0x8000_E030);
    assert_eq!((cpu.gpr[1], cpu.psw.cc), (0x8000_E030, 2));
    // Below it: cc 1; an empty subpool (CP compares with real word 0).
    let (cpu, _) = freed(&FRETX, |cpu, _| {
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0xE008;
    });
    assert_eq!(cpu.psw.cc, 1);
    let (cpu, mem) = freed(&FRETX, |cpu, mem| {
        cpu.gpr[0] = 6;
        cpu.gpr[1] = 0xE040;
        words(mem, 0, &[0xE080]);
    });
    assert_eq!(
        (word(&mem, SUBTABLE + 4), word(&mem, 0xE040), cpu.psw.cc),
        (0xE040, 0, 1)
    );
    // CP's trace first: X'87' (X'07' with the first bit), R11, R0, R1 as
    // passed, R14.
    let (_, mem) = freed(&FRETX, |cpu, mem| {
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0x8000_E030;
        put(mem, 0x400, &[0x04]);
    });
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            [0x87, 0x00, 0x40, 0x00].as_slice(),
            &3u32.to_be_bytes(),
            &0x8000_E030u32.to_be_bytes(),
            &(0x4000_0000 | CALLER).to_be_bytes()
        ]
        .concat()
    );
}

#[test]
fn fretx_leaves_it_to_cp() {
    let fret = |size: u32, block: u32, more: fn(&MainStorage)| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            storage(cpu, mem);
            cpu.gpr[0] = size;
            cpu.gpr[1] = block;
            more(mem);
        }
    };
    // A frame not of free storage; R0 not positive or above MAXSIZE; the
    // block below DMKFREHI; the subpool's first or second block.
    declines(&FRETX, fret(3, 0xF030, |_| {}));
    declines(&FRETX, fret(0, 0xE030, |_| {}));
    declines(&FRETX, fret(31, 0xE030, |_| {}));
    declines(
        &FRETX,
        fret(3, 0xE030, |mem| words(mem, FRETL + 8, &[0xE100])),
    );
    declines(&FRETX, fret(3, 0xE000, |_| {}));
    declines(&FRETX, fret(3, 0xE018, |_| {}));
    // At DMKFREHI exactly: free storage.
    let (_, mem) = freed(&FRETX, |cpu, mem| {
        words(mem, FRETL + 8, &[0xE030]);
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0xE030;
    });
    assert_eq!(word(&mem, SUBTABLE), 0xE030);
    // FRET: the fixed largest size.
    let (_, mem) = freed(&FRET, |cpu, mem| {
        words(mem, 0x900, &[10]);
        cpu.gpr[0] = 20;
        cpu.gpr[1] = 0xE200;
    });
    assert_eq!(word(&mem, SUBTABLE + 24), 0xE200);
    declines(&FRET, fret(31, 0xE030, |_| {}));
}

// ---------------------------------------------------------------------
// UNTFR: a channel program's CCW storage given back
// ---------------------------------------------------------------------

/// UNTFR DMKUNTF1,DMKUNTF2: DMKUNTF1 at X'B40' (DMKPTRPL X'890', MAXSIZE's
/// address X'900', DMKFRETL X'950'); the seven exits at X'B00' (X'1600'
/// + X'10' each). DMKPTRUL is X'3E0' before DMKPTRPL: X'4B0'.
const UNTFR: [u8; 6] = [0xE6, 0x05, 0x0B, 0x40, 0x0B, 0x00];
const TASKB: u32 = 0xE300;
const AFRET_IS: u32 = 0x1E40;

fn untf_exit(n: u32) -> u32 {
    0x1600 + 0x10 * n
}

/// The IOBLOK's channel program: a task block at X'E300' (free storage,
/// 4 doublewords) with two real CCWs, the first locked for I/O (its data
/// at X'A200', the frame locked once), the second not; DMKUNTFR's save
/// area as DMKCCW's in `channel`; R10 the IOBLOK, R12 DMKUNTFR.
fn ccw_storage(cpu: &mut Cpu, mem: &MainStorage) {
    storage(cpu, mem);
    words(mem, 0x890, &[0x1_0000, CORE]);
    words(mem, 0xB40, &[0x890, 0x900, FRETL]);
    for n in 0..7 {
        words(mem, 0xB00 + 4 * n, &[untf_exit(n)]);
    }
    words(mem, 0x4EC, &[AFRET_IS]);
    words(mem, CCWSAVE, &[BACK, CALLER12, CALLER_SAVE]);
    words(mem, TASKB, &[0, 0x100, 0x0002_0002, 0xFFFF_0004]);
    put(
        mem,
        TASKB + 0x10,
        &[0x02, 0x00, 0xA2, 0x00, 0x00, 0x80, 0x00, 0x50],
    );
    put(
        mem,
        TASKB + 0x18,
        &[0x01, 0x00, 0xA3, 0x00, 0x00, 0x00, 0x00, 0x20],
    );
    words(mem, CORE + 0xA4, &[1]);
    put(mem, CORE + 0xA8, &[0x82]);
    words(mem, IOB + 0x20, &[0x3000_0000 | (TASKB + 0x10)]);
    cpu.gpr[10] = IOB;
    cpu.gpr[12] = PROGRAM;
    cpu.gpr[13] = CCWSAVE;
}

fn untfr(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(&UNTFR, |cpu, mem| {
        ccw_storage(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(step, Step::Executed);
    (cpu, mem)
}

#[test]
fn untfr_gives_back_the_ccw_storage() {
    let (cpu, mem) = untfr(|_, _| {});
    // The locked frame unlocked (count 0, its lock flags off); the task
    // block back on its subpool (4 doublewords: offset 4); the CAW zero.
    assert_eq!((word(&mem, CORE + 0xA4), byte(&mem, CORE + 0xA8)), (0, 0));
    assert_eq!((word(&mem, SUBTABLE + 4), word(&mem, TASKB)), (TASKB, 0));
    assert_eq!(word(&mem, IOB + 0x20), 0);
    // DMKUNTFR's EXIT through RETURN: R0-R11 as on entry (from
    // SAVEREGS), the caller's R12 and R13, R14 the old first free save
    // area, R15 DMKFRET's address from CP's last CALL, cc 0.
    assert_eq!(cpu.psw.address, BACK);
    assert_eq!(
        [0, 1, 4, 9, 10, 11, 12, 13, 14, 15].map(|r| cpu.gpr[r]),
        [
            0,
            1,
            4,
            9,
            IOB,
            VMBLOK,
            CALLER12,
            CALLER_SAVE,
            SAVE1,
            AFRET_IS
        ]
    );
    assert_eq!(cpu.psw.cc, 0);
    // DMKPTRUL's BALRSAVE (R0-R4 at its call) and DMKFRET's FREESAVE (the
    // registers at its call: R0 the size, R1 the block, R14 the link of
    // CP's BALR at UNTFRET + 6 with cc 0, R15 DMKFRET).
    assert_eq!(
        [0x240, 0x244, 0x248, 0x24C, 0x250].map(|a| word(&mem, a)),
        [0, 1, 0xA200, 3, TASKB]
    );
    let saved = registers(&mem, 0x280);
    assert_eq!(
        [0, 1, 4, 5, 6, 7, 9, 14, 15].map(|r| saved[r]),
        [
            4,
            TASKB,
            0,
            0x0200_A200,
            0,
            TASKB + 0x20,
            0x1_0000,
            0x4000_0000 | (untf_exit(1) + 6),
            AFRET_IS
        ]
    );
}

#[test]
fn untfr_traces_its_fret_and_return() {
    // CP's FRET entry (R14 the BALR's link) and the SVC 12 entry of the
    // EXIT (the old PSW at UNTFRXIT + 6).
    let (_, mem) = untfr(|_, mem| put(mem, 0x400, &[0x44]));
    assert_eq!(read(&mem, TRACE, 4), [0x87, 0x00, 0x40, 0x00]);
    assert_eq!(word(&mem, TRACE + 8), TASKB);
    assert_eq!(word(&mem, TRACE + 12), 0x4000_0000 | (untf_exit(1) + 6));
    assert_eq!(read(&mem, TRACE + 16, 4), [0x82, 0x00, 0x1F, 0x00]);
    assert_eq!(word(&mem, TRACE + 28), untf_exit(3) + 6);
}

#[test]
fn untfr_with_idaws() {
    // A locked CCW with IDA, 4096 bytes from X'B000' (two 2K IDAWs, both
    // in the frame at X'B000', locked twice): both unlocked.
    let ida = |command: u8| {
        move |_: &mut Cpu, mem: &MainStorage| {
            put(
                mem,
                TASKB + 0x10,
                &[command, 0x00, 0xA8, 0x00, 0x04, 0x80, 0x10, 0x00],
            );
            words(mem, 0xA800, &[0xB000, 0xB800]);
            words(mem, CORE + 0xB4, &[2]);
            put(mem, CORE + 0xB8, &[0x80]);
        }
    };
    let (cpu, mem) = untfr(ida(0x02));
    assert_eq!((word(&mem, CORE + 0xB4), byte(&mem, CORE + 0xB8)), (0, 0));
    assert_eq!(cpu.psw.address, BACK);
    // Read backward (command X'0C'): from the first IDAW downward, three
    // 2K blocks (X'B800' less X'FFF' lies in the block at X'A800'): the
    // third in the frame at X'A000'.
    let (cpu, mem) = untfr(|cpu, mem| {
        ida(0x0C)(cpu, mem);
        words(mem, 0xA800, &[0xB800, 0xB000, 0xA800]);
    });
    assert_eq!(cpu.psw.address, BACK);
    assert_eq!((word(&mem, CORE + 0xB4), word(&mem, CORE + 0xA4)), (0, 0));
    // An IDAW at or beyond the real storage size (DMKPTRPL's) ends the
    // CCW.
    for beyond in [0xF000, 0xF800] {
        let (cpu, mem) = untfr(|cpu, mem| {
            ida(0x02)(cpu, mem);
            words(mem, 0x890, &[0xF000]);
            words(mem, 0xA800, &[0xB000, beyond]);
        });
        assert_eq!((cpu.psw.address, word(&mem, CORE + 0xB4)), (BACK, 1));
    }
}

#[test]
fn untfr_s_exits_to_cp() {
    // A CCW shared but not locked: exit +16 with the state at that CCW
    // (R7 it, R6 the count left, cc of CP's LTR).
    let (cpu, mem) = untfr(|_, mem| put(mem, TASKB + 0x15, &[0x01]));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[6], cpu.gpr[7], cpu.psw.cc),
        (untf_exit(4), 2, TASKB + 0x10, 2)
    );
    assert_eq!(word(&mem, CCWSAVE + 0x10 + 4 * 5), 5);
    // The second CCW so: after the first one's PTRUL (R14 its link).
    let (cpu, _) = untfr(|_, mem| put(mem, TASKB + 0x1D, &[0x01]));
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[6],
            cpu.gpr[7],
            cpu.gpr[14],
            cpu.gpr[15]
        ],
        [
            untf_exit(4),
            1,
            TASKB + 0x18,
            0x7000_0000 | (untf_exit(5) + 6),
            0x4B0
        ]
    );
    // PTRUL would abend (the frame not locked): exit +20, cc 3, R2 the
    // address, R14 and R15 as before.
    let (cpu, mem) = untfr(|_, mem| put(mem, CORE + 0xA8, &[0x00]));
    assert_eq!(
        (cpu.psw.address, cpu.gpr[2], cpu.gpr[14], cpu.psw.cc),
        (untf_exit(5), 0xA200, 0x4000_0000 | CALLER, 3)
    );
    assert_eq!(word(&mem, 0x240), 0);
    // IDA with a reserve or release to undo (X'20' or X'04'): exit +0.
    for marks in [0xA0, 0x84] {
        let (cpu, _) = untfr(|_, mem| {
            put(mem, TASKB + 0x14, &[0x04, marks]);
            words(mem, TASKB + 0x10, &[0x0200_A800]);
            words(mem, 0xA800, &[0xB000]);
        });
        assert_eq!((cpu.psw.address, cpu.psw.cc), (untf_exit(0), 1));
    }
    // DMKFRET's case (the task block not free storage): exit +4 with
    // FRETRCW's registers; CP's trace entry not written.
    let (cpu, mem) = untfr(|_, mem| {
        put(mem, 0x400, &[0x04]);
        words(mem, CORE + 0xE0, &[0]);
    });
    assert_eq!(
        [cpu.psw.address, cpu.gpr[0], cpu.gpr[1], cpu.gpr[4]],
        [untf_exit(1), 4, TASKB, 0]
    );
    assert_eq!((word(&mem, 0x14), word(&mem, 0x284)), (TRACE, 0));
    // A release to do: exit +24, the CAW cleared; with IOBCLN, the EXIT
    // with cc 3.
    let (cpu, mem) = untfr(|_, mem| put(mem, IOB + 0x39, &[0x20]));
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, word(&mem, IOB + 0x20)),
        (untf_exit(6), 0, 0)
    );
    let (cpu, _) = untfr(|_, mem| put(mem, IOB + 0x39, &[0x60]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (BACK, 3));
    // RETURN not assisted: exit +12, R4 zero, nothing of the EXIT done.
    let (cpu, mem) = untfr(|_, mem| words(mem, CCWSAVE, &[0x0100_0000 | BACK]));
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[4],
            cpu.gpr[12],
            word(&mem, SVCLIST)
        ],
        [untf_exit(3), 0, PROGRAM, SAVE1]
    );
}

#[test]
fn untfr_s_fret_with_the_cc_and_size_cp_has() {
    // One CCW, its frame still locked after: CP's BALR to DMKFRET has
    // PTRUL's cc 2 in its link.
    let (_, mem) = untfr(|_, mem| {
        put(mem, TASKB + 0x0A, &1u16.to_be_bytes());
        words(mem, CORE + 0xA4, &[2]);
    });
    assert_eq!(word(&mem, 0x280 + 4 * 14), 0x6000_0000 | (untf_exit(1) + 6));
    // A second CCW without marks after it: CP's TM gives cc 0 again.
    let (_, mem) = untfr(|_, mem| words(mem, CORE + 0xA4, &[2]));
    assert_eq!(word(&mem, 0x280 + 4 * 14), 0x4000_0000 | (untf_exit(1) + 6));
    // A task block of 30 doublewords: MAXSIZE's subpool.
    let (cpu, mem) = untfr(|_, mem| put(mem, TASKB + 0x0E, &30u16.to_be_bytes()));
    assert_eq!((cpu.psw.address, word(&mem, SUBTABLE + 36)), (BACK, TASKB));
}

#[test]
fn untfr_gives_back_every_task_block() {
    // A second task block chained to the first (X'E340', 3 doublewords,
    // no CCWs): both back.
    let (cpu, mem) = untfr(|_, mem| {
        words(mem, TASKB, &[0xE340]);
        words(mem, 0xE340, &[0, 0, 0, 0xFFFF_0003]);
    });
    assert_eq!(cpu.psw.address, BACK);
    assert_eq!(
        (word(&mem, SUBTABLE + 4), word(&mem, SUBTABLE)),
        (TASKB, 0xE340)
    );
}

/// [`ccw_storage`] with R5's code where the VM/SP line's UNTFR looks: L
/// R4,IOBCAW at E605 + X'12'; at PTRUL2 and PTRUL1 (the third and sixth
/// exits) CP's CALL, L R15,X'300'(,R12) and BALR R14,R15, the word there
/// DMKPTRUL's address, as CE's ([`UNTFR`]); after DMKFRET's E615 the L
/// R15 that finds DMKFRET's address again, CE's R15. APAGCP X'00FFFFFF'.
fn r5_ccw_storage(cpu: &mut Cpu, mem: &MainStorage) {
    ccw_storage(cpu, mem);
    put(mem, PROGRAM + 0x12, &[0x58, 0x40, 0xA0, 0x20]);
    for exit in [2, 5] {
        put(mem, untf_exit(exit), &[0x58, 0xF0, 0xC3, 0x00, 0x05, 0xEF]);
    }
    words(mem, PROGRAM + 0x300, &[0x4B0]);
    put(mem, AFRET_IS + 6, &[0x58, 0xF0, 0xF0, 0x10]);
    words(mem, AFRET_IS + 0x10, &[AFRET_IS]);
}

/// UNTFR's cases, each `setup` after [`r5_ccw_storage`], with what VM/SP's
/// leaves in BALR15.
fn untfr_cases() -> Vec<(Setup, u8)> {
    vec![
        (|_, _| {}, 0xFF),
        (|_, mem| put(mem, 0x400, &[0x44]), 0xFF),
        (|_, mem| put(mem, TASKB + 0x15, &[0x01]), 0x00),
        (|_, mem| put(mem, TASKB + 0x1D, &[0x01]), 0xFF),
        (|_, mem| put(mem, CORE + 0xA8, &[0x00]), 0x00),
        (|_, mem| words(mem, 0x890, &[0xA000]), 0x00),
        (
            |_, mem| {
                put(mem, TASKB + 0x14, &[0x04, 0xA0]);
                words(mem, TASKB + 0x10, &[0x0200_A800]);
                words(mem, 0xA800, &[0xB000]);
            },
            0x00,
        ),
        (
            |_, mem| {
                put(mem, 0x400, &[0x04]);
                words(mem, CORE + 0xE0, &[0]);
            },
            0xFF,
        ),
        (|_, mem| put(mem, IOB + 0x39, &[0x20]), 0xFF),
        (|_, mem| put(mem, IOB + 0x39, &[0x60]), 0xFF),
        (|_, mem| words(mem, CCWSAVE, &[0x0100_0000 | BACK]), 0xFF),
        (|_, mem| words(mem, CORE + 0xA4, &[2]), 0xFF),
        (|_, mem| put(mem, TASKB + 0x0E, &30u16.to_be_bytes()), 0xFF),
        (
            |_, mem| {
                words(mem, TASKB, &[0xE340]);
                words(mem, 0xE340, &[0, 0, 0, 0xFFFF_0003]);
            },
            0xFF,
        ),
        (ida_case, 0xFF),
        (
            |cpu, mem| {
                ida_case(cpu, mem);
                put(mem, TASKB + 0x10, &[0x0C]);
                words(mem, 0xA800, &[0xB800, 0xB000, 0xA800]);
            },
            0xFF,
        ),
        (
            |cpu, mem| {
                ida_case(cpu, mem);
                words(mem, 0x890, &[0xF000]);
                words(mem, 0xA800, &[0xB000, 0xF800]);
            },
            0xFF,
        ),
        (
            |cpu, mem| {
                ida_case(cpu, mem);
                put(mem, CORE + 0xB8, &[0x00]);
            },
            0x00,
        ),
    ]
}

/// A locked CCW with IDA, 4096 bytes from X'B000': two 2K IDAWs in the
/// frame at X'B000', locked twice.
fn ida_case(_: &mut Cpu, mem: &MainStorage) {
    put(
        mem,
        TASKB + 0x10,
        &[0x02, 0x00, 0xA8, 0x00, 0x04, 0x80, 0x10, 0x00],
    );
    words(mem, 0xA800, &[0xB000, 0xB800]);
    words(mem, CORE + 0xB4, &[2]);
    put(mem, CORE + 0xB8, &[0x80]);
}

#[test]
fn the_vmsp_untfr_is_ce_s_above_apagcp() {
    // Every frame at or above APAGCP (zero): DMKPTRUL's first lines set
    // BALR15 X'FF' in each CALL that goes through, and test the real
    // storage size as CE's DMKPTRUL does.
    for (setup, balr15) in untfr_cases() {
        compared(
            &UNTFR,
            |cpu, mem| {
                r5_ccw_storage(cpu, mem);
                put(mem, 0x3D0, &[0; 4]);
                setup(cpu, mem);
            },
            |_, mem| {
                assert_eq!(byte(mem, BALR15), balr15);
                put(mem, BALR15, &[0]);
            },
        );
    }
}

#[test]
fn the_vmsp_untfr_unlocks_below_apagcp_as_dmkptrul_s_first_lines() {
    // Below APAGCP a frame CP owns is not unlocked (UNLOKXIT): the count
    // and flags as they were, cc 3 from CP's TM, BALR15 zero, R0-R4 at
    // BALRSAVE; here seen at the second CCW, shared but not locked (exit
    // +16), with R14 the CALL's link and R15 DMKPTRUL's address.
    let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
        r5_ccw_storage(cpu, mem);
        put(mem, BALR15, &[0xEE]);
        put(mem, TASKB + 0x1D, &[0x01]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        [
            cpu.psw.address,
            cpu.gpr[14],
            cpu.gpr[15],
            u32::from(cpu.psw.cc)
        ],
        [untf_exit(4), 0x7000_0000 | (untf_exit(5) + 6), 0x4B0, 3]
    );
    assert_eq!(
        (
            word(&mem, CORE + 0xA4),
            byte(&mem, CORE + 0xA8),
            byte(&mem, BALR15)
        ),
        (1, 0x82, 0)
    );
    assert_eq!(
        [0x240, 0x244, 0x248, 0x24C, 0x250].map(|a| word(&mem, a)),
        [0, 1, 0xA200, 3, TASKB]
    );
    // A frame CP does not own: unlocked, without the test of the real
    // storage size (here below the frame), which CE's DMKPTRUL abends on.
    let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
        r5_ccw_storage(cpu, mem);
        words(mem, 0x890, &[0xA000]);
        put(mem, CORE + 0xA8, &[0x80]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (
            cpu.psw.address,
            word(&mem, CORE + 0xA4),
            byte(&mem, CORE + 0xA8)
        ),
        (BACK, 0, 0)
    );
    let (cpu, _) = untfr(|_, mem| {
        words(mem, 0x890, &[0xA000]);
        put(mem, CORE + 0xA8, &[0x80]);
    });
    assert_eq!(cpu.psw.address, untf_exit(5));
    // An IDAW's frame CP owns, below APAGCP: not unlocked either.
    let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
        r5_ccw_storage(cpu, mem);
        ida_case(cpu, mem);
        put(mem, CORE + 0xB8, &[0x82]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (
            cpu.psw.address,
            word(&mem, CORE + 0xB4),
            byte(&mem, CORE + 0xB8)
        ),
        (BACK, 2, 0x82)
    );
}

#[test]
fn the_vmsp_untfr_finds_dmkptrul_by_the_call_s_l_r15() {
    // R15 after a CALL of DMKPTRUL is the word its L R15 loads, at any
    // distance from DMKPTRPL.
    let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
        r5_ccw_storage(cpu, mem);
        words(mem, PROGRAM + 0x300, &[0x0002_5F00]);
        put(mem, TASKB + 0x1D, &[0x01]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.address, cpu.gpr[15]), (untf_exit(4), 0x0002_5F00));
    // Other code at the label (not an L of R15, no BALR R14,R15 after
    // it): CP's own path from there, the state at the label, nothing
    // unlocked; at PTRUL1, and at PTRUL2 for an IDAW.
    for code in [
        [0x58, 0xE0, 0xC3, 0x00, 0x05, 0xEF],
        [0x58, 0xF0, 0xC3, 0x00, 0x05, 0xEE],
        [0x41, 0xF0, 0xC3, 0x00, 0x05, 0xEF],
    ] {
        let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
            r5_ccw_storage(cpu, mem);
            put(mem, untf_exit(5), &code);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            (cpu.psw.address, cpu.gpr[2], cpu.gpr[15], cpu.psw.cc),
            (untf_exit(5), 0xA200, 15, 3)
        );
        assert_eq!((word(&mem, CORE + 0xA4), byte(&mem, BALR15)), (1, 0));
        let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
            r5_ccw_storage(cpu, mem);
            ida_case(cpu, mem);
            put(mem, untf_exit(2), &code);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            (cpu.psw.address, cpu.gpr[2], word(&mem, CORE + 0xB4)),
            (untf_exit(2), 0xB000, 2)
        );
    }
}

#[test]
fn the_vmsp_untfr_leaves_vm_esa_370_s_own_path_to_cp() {
    // VM/ESA 370's L R5,=A(DMKSYSRV) at E605 + X'12' (DMKSYSRV at X'BC0',
    // RMSIZE its first word): with RMSIZE at or above the real storage
    // size, R5's path, R5 a CCW's first word or reloaded at the EXIT.
    let esa = |rmsize: u32| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            r5_ccw_storage(cpu, mem);
            put(mem, PROGRAM + 0x12, &[0x58, 0x50, 0xC3, 0x04]);
            words(mem, PROGRAM + 0x304, &[0xBC0]);
            words(mem, 0xBC0, &[rmsize]);
        }
    };
    for rmsize in [0x1_0000, 0x2_0000, 0xFFFF_FFFF] {
        let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
            esa(rmsize)(cpu, mem);
            ida_case(cpu, mem);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            (cpu.psw.address, cpu.gpr[5], word(&mem, CORE + 0xB4)),
            (BACK, 5, 0),
            "{rmsize:X}"
        );
    }
    let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
        esa(0x1_0000)(cpu, mem);
        put(mem, TASKB + 0x1D, &[0x01]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.address, cpu.gpr[5]), (untf_exit(4), 0x0200_A200));
    // CP's: RMSIZE below the real storage size, where an IDAW at or above
    // RMSIZE ends VM/ESA 370's loop; an exit while its R5 is DMKSYSRV's
    // address (before any locked CCW: a CCW shared but not locked,
    // DMKFRET's case, a release to do, RETURN not assisted).
    vmsp_declines(&UNTFR, |cpu, mem| {
        esa(0xB800)(cpu, mem);
        ida_case(cpu, mem);
    });
    let early: [Setup; 4] = [
        |_, mem| put(mem, TASKB + 0x15, &[0x01]),
        |_, mem| {
            put(mem, 0x400, &[0x04]);
            words(mem, CORE + 0xE0, &[0]);
        },
        |_, mem| put(mem, IOB + 0x39, &[0x20]),
        |_, mem| words(mem, CCWSAVE, &[0x0100_0000 | BACK]),
    ];
    for (i, setup) in early.into_iter().enumerate() {
        vmsp_declines(&UNTFR, |cpu, mem| {
            esa(0x1_0000)(cpu, mem);
            put(mem, TASKB + 0x15, &[0x00]);
            setup(cpu, mem);
        });
        if i == 0 {
            continue;
        }
        // With a locked CCW first, R5's path.
        let (mut cpu, mem) = vmsp(&UNTFR, |cpu, mem| {
            esa(0x1_0000)(cpu, mem);
            setup(cpu, mem);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_ne!(cpu.psw.address, PROGRAM + 6);
    }
    // Neither R5's L R4 nor VM/ESA 370's L R5 there: CP's own code.
    for code in [
        [0x58, 0x60, 0xC3, 0x04],
        [0x41, 0x50, 0xC3, 0x04],
        [0x00; 4],
    ] {
        vmsp_declines(&UNTFR, |cpu, mem| {
            esa(0x1_0000)(cpu, mem);
            put(mem, PROGRAM + 0x12, &code);
        });
    }
}

// ---------------------------------------------------------------------
// DSP1 and DSP2: DMKDSP's dispatch
// ---------------------------------------------------------------------

/// DSP1 and DSP2 DSP1LIST,DSP1EXIT: DMKDSPRQ at X'B00', the eight exits at
/// X'B60' (X'1C00' + X'10' each; UNLOCK1 X'1C20', FRETCPEX X'1C30').
const DSP1: [u8; 6] = [0xE6, 0x07, 0x0B, 0x00, 0x0B, 0x60];
const DSP2: [u8; 6] = [0xE6, 0x11, 0x0B, 0x00, 0x0B, 0x60];
const DSPRQ: u32 = 0xB00;
/// The run list's head; the user dispatched, its ECBLOK and MICBLOK; the
/// system's VMBLOK; another user; two stacked IOBLOKs; a stacked CPEXBLOK
/// in free storage.
const SCHRL: u32 = 0x5600;
const USER2: u32 = 0x5400;
const ECBLOK2: u32 = 0x5700;
const MICBLOK: u32 = 0x5780;
const SYSVM: u32 = 0x5800;
const LASTV: u32 = 0x5C00;
const IOBLK: u32 = 0x5A00;
const IOBLK2: u32 = 0x5A40;
const CPEX: u32 = 0xE200;

fn dsp12_exit(n: u32) -> u32 {
    0x1C00 + 0x10 * n
}

fn doubleword(mem: &MainStorage, addr: u32) -> u64 {
    u64::from_be_bytes(read(mem, addr, 8).try_into().unwrap())
}

/// The CPU timer set to `value` (less the instruction's own time).
fn timer_is(cpu: &Cpu, value: u64) -> bool {
    (value - 0x1_0000_0000..=value).contains(&cpu.cpu_timer)
}

/// CP at DISPATCH (DSP1) or UNLOCK (DSP2), R11 the user that ran (USER,
/// RUNUSER and LASTUSER, its VMDSP on), the other registers and free
/// storage as `storage` has them. DMKDSPRQ: both chains empty, DMKDSPQS
/// X'F00', the run list, MAXSIZE, DMKFRETL, DMKVAT's architecture table,
/// SCHMASK X'FE6C0180', SCHMON X'000C0000'. On the run list USER, not
/// runnable (VMRUN off), then USER2: runnable, a BC machine (VMPSW
/// X'FFE10000 DA012346': key 14, the problem state, ILC 3, cc 1, program
/// mask X'A'), its segment table X'8000', VMMCR6 X'FF', VMESTAT X'01',
/// its registers X'2000000r', floating-point registers X'F0F00000
/// 0000000r', VMTMOUTQ X'00000300 00000000', VMTTIME X'00000400
/// 000000FF'. CP's CR0 and CR6 for machines X'00C00000' and X'02000000';
/// the interval timer X'1234', QUANTUM X'800'; STACKVM, IOOPSW's byte 0,
/// CPSTATUS not yet what the dispatch leaves; the CPU timer X'00000123
/// 456789AB' (the interval timer not counting).
fn dispatching(cpu: &mut Cpu, mem: &MainStorage) {
    storage(cpu, mem);
    words(
        mem,
        DSPRQ,
        &[
            DSPRQ, DSPRQ, DSPRQ, DSPRQ, 0xF00, 0, SCHRL, 0x900, FRETL, ARCHTECT,
        ],
    );
    words(mem, DSPRQ + 0x40, &[0xFE6C_0180, 0x000C_0000]);
    for n in 0..8 {
        words(mem, DSPRQ + 0x60 + 4 * n, &[dsp12_exit(n)]);
    }
    words(mem, 0x37C, &[SYSVM]);
    words(mem, 0x338, &[USER]);
    words(mem, 0x3EC, &[USER]);
    words(mem, 0x3D4, &[0x00C0_0000, 0x0200_0000]);
    words(mem, 0x50, &[0x1234, 0x800]);
    words(mem, 0x6D0, &[0xFFFF_FFFF]);
    put(mem, 0x38, &[0xFF]);
    put(mem, 0x348, &[0x28]);
    words(mem, SCHRL, &[USER]);
    words(mem, USER, &[USER2]);
    words(mem, USER2, &[SCHRL]);
    put(mem, USER + 0x59, &[0x80]);
    put(mem, USER2 + 0x59, &[0x08]);
    put(mem, USER2 + 0x5D, &[0x01]);
    put(mem, USER2 + 0x17C, &[0xFF]);
    words(mem, USER2 + 0x10, &[SEGMENTS]);
    put(
        mem,
        USER2 + 0xA8,
        &[0xFF, 0xE1, 0, 0, 0xDA, 0x01, 0x23, 0x46],
    );
    for r in 0..16 {
        words(mem, USER2 + 0xB0 + 4 * r, &[0x2000_0000 | r]);
    }
    for f in 0..4u32 {
        put(
            mem,
            USER2 + 0xF0 + 8 * f,
            &(0xF0F0_0000_0000_0000 | u64::from(f)).to_be_bytes(),
        );
    }
    put(mem, USER2 + 0x78, &0x0000_0300_0000_0000u64.to_be_bytes());
    put(mem, USER2 + 0x80, &0x0000_0400_0000_00FFu64.to_be_bytes());
    cpu.cpu_timer = 0x0000_0123_4567_89AB;
    cpu.interval_timer = false;
}

fn dispatch(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (cpu, mem, step) = once(program, |cpu, mem| {
        dispatching(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(step, Step::Executed);
    (cpu, mem)
}

/// The instruction is a no-op, from `setup` after [`dispatching`]: CP's
/// own code after it runs, nothing changed.
fn dispatch_declines(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut cpu, mem) = cp(program, true, |cpu, mem| {
        dispatching(cpu, mem);
        setup(cpu, mem);
    });
    let mut psw = cpu.psw;
    psw.address = PROGRAM + 6;
    let before = (*cpu.gpr, psw.to_bytes(), cpu.cr, cpu.fpr);
    let storage = read(&mem, 0, 64 * 1024);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((*cpu.gpr, cpu.psw.to_bytes(), cpu.cr, cpu.fpr), before);
    assert!(read(&mem, 0, 64 * 1024) == storage, "storage changed");
}

/// The dispatch of USER2 as `dispatching` has it, whichever instruction
/// and path got there.
fn dispatched_user2(cpu: &Cpu, mem: &MainStorage) {
    // RUNPSW from the BC machine's PSW: X'07' in the system mask, X'0D'
    // or'd into byte 1, its cc and program mask in byte 2; the PSW
    // loaded; its ILC cleared in the VMBLOK.
    let runpsw = [0x07, 0xED, 0x1A, 0x00, 0x00, 0x01, 0x23, 0x46];
    assert_eq!(read(mem, 0x330, 8), runpsw);
    assert_eq!((cpu.psw.to_bytes(), cpu.psw.ilc), (runpsw, 3));
    assert_eq!(byte(mem, USER2 + 0xAC), 0x1A);
    // Its registers, floating-point registers; the CPU timer VMTMOUTQ.
    assert_eq!(
        *cpu.gpr,
        std::array::from_fn::<u32, 16, _>(|r| 0x2000_0000 | r as u32)
    );
    assert_eq!(cpu.fpr, [0, 1, 2, 3].map(|f| 0xF0F0_0000_0000_0000 | f));
    assert!(timer_is(cpu, 0x0000_0300_0000_0000));
    // CR0 and CR1 CP's and the machine's segment table, also RUNCR0 and
    // RUNCR1; CR6 CP's; VMMCR6 X'1B', VMINVPAG off.
    assert_eq!(
        [cpu.cr[0], cpu.cr[1], cpu.cr[6]],
        [0x00C0_0000, SEGMENTS, 0x0200_0000]
    );
    assert_eq!(
        [word(mem, 0x340), word(mem, 0x344)],
        [0x00C0_0000, SEGMENTS]
    );
    assert_eq!(
        (byte(mem, USER2 + 0x17C), byte(mem, USER2 + 0x5D)),
        (0x1B, 0x00)
    );
    // USER2 the running and last user, VMDSP on; CPRUN; STACKVM zero;
    // PROBSTRT its VMTMOUTQ; IOOPSW's byte 0 zero.
    assert_eq!([word(mem, 0x338), word(mem, 0x3EC)], [USER2, USER2]);
    assert_eq!(byte(mem, USER2 + 0x59), 0x88);
    assert_eq!((byte(mem, 0x348), word(mem, 0x6D0)), (0x40, 0));
    assert_eq!(doubleword(mem, 0x6A8), 0x0000_0300_0000_0000);
    assert_eq!(byte(mem, 0x38), 0);
}

#[test]
fn dsp2_dispatches_the_first_runnable_user() {
    let (cpu, mem) = dispatch(&DSP2, |_, _| {});
    dispatched_user2(&cpu, &mem);
    // Its VMTTIME stored back as the dispatch set it (the CPU timer's
    // bits Ferrite does not have zero).
    assert_eq!(doubleword(&mem, USER2 + 0x80), 0x0000_0400_0000_0000);
    // The time slice DMKDSPQS in the interval timer and QUANTUM; the user
    // that ran charged (STPT at UNLOCK1), its VMDSP off.
    assert_eq!([word(&mem, 0x50), word(&mem, 0x54)], [0xF00, 0xF00]);
    assert_eq!(doubleword(&mem, USER + 0x80), 0x0000_0123_4567_8900);
    assert_eq!(byte(&mem, USER + 0x59), 0x00);
    // A machine with VMCOMP: four times the time slice.
    let (_, mem) = dispatch(&DSP2, |_, mem| put(mem, USER2 + 0x60, &[0x40]));
    assert_eq!([word(&mem, 0x50), word(&mem, 0x54)], [0x3C00, 0x3C00]);
}

/// The PSW that DSP2 loads for an EC machine has the machine's bit 16: on
/// a CPU without dual address space DSP2 leaves such a PSW to CP's own LPSW,
/// which meets the specification exception (GA22-7000-10, p. 6-9).
#[test]
fn dsp2_leaves_psw_bit_16_to_cp_without_dual_address_space() {
    let das = S370_FACILITIES
        .iter()
        .find(|f| f.id == "dual-address-space")
        .unwrap()
        .index;
    let machine = |byte_2: u8| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            ecmode(cpu, mem);
            put(mem, USER2 + 0x5D, &[0x08]);
            let psw = [0x07, 0xE1, byte_2, 0, 0, 0x01, 0x23, 0x46];
            put(mem, USER2 + 0xA8, &psw);
        }
    };
    let (cpu, _) = dispatch(&DSP2, machine(0xA0));
    assert!(cpu.psw.space_control);
    let without = |byte_2: u8| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            machine(byte_2)(cpu, mem);
            cpu.facilities.remove(das);
        }
    };
    dispatch_declines(&DSP2, without(0xA0));
    let (cpu, _) = dispatch(&DSP2, without(0x20));
    assert_eq!(cpu.psw.address, 0x01_2346);
}

#[test]
fn dsp2_gives_the_running_user_the_rest_of_its_quantum() {
    // USER2 ran last: its QUANTUM, not DMKDSPQS; no other user's VMDSP
    // changed, and the last user's shared system not looked at.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        words(mem, 0x338, &[USER2]);
        words(mem, 0x3EC, &[LASTV]);
        put(mem, LASTV + 0x5A, &[0x40]);
        cpu.gpr[11] = USER2;
    });
    dispatched_user2(&cpu, &mem);
    assert_eq!([word(&mem, 0x50), word(&mem, 0x54)], [0x800, 0x800]);
    assert_eq!(byte(&mem, USER + 0x59), 0x80);
    // Its CPU time stored at UNLOCK1 is what the dispatch sets and stores
    // back.
    assert_eq!(doubleword(&mem, USER2 + 0x80), 0x0000_0123_4567_8900);
    // A quantum of zero: zero.
    let (_, mem) = dispatch(&DSP2, |cpu, mem| {
        words(mem, 0x338, &[USER2]);
        words(mem, 0x54, &[0]);
        cpu.gpr[11] = USER2;
    });
    assert_eq!([word(&mem, 0x50), word(&mem, 0x54)], [0, 0]);
    // None left (QUANTUM negative): DMKDSPQS.
    let (_, mem) = dispatch(&DSP2, |cpu, mem| {
        words(mem, 0x338, &[USER2]);
        words(mem, 0x54, &[0xFFFF_FFF0]);
        words(mem, 0x3EC, &[LASTV]);
        put(mem, LASTV + 0x5A, &[0x40]);
        cpu.gpr[11] = USER2;
    });
    assert_eq!([word(&mem, 0x50), word(&mem, 0x54)], [0xF00, 0xF00]);
}

#[test]
fn dsp2_leaves_the_last_user_s_shared_system_to_cp() {
    // CKSHRSYS (+16): R1 and R10 the user found, R2 and R11 the last user
    // (VMSHR), whose CPU timer is set; cc 3; the running user's VMDSP off;
    // R0 as it was.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        words(mem, 0x3EC, &[LASTV]);
        put(mem, LASTV + 0x5A, &[0x40]);
        put(mem, LASTV + 0x80, &0x0000_0500_0000_0000u64.to_be_bytes());
        cpu.gpr[0] = 0xC0DE;
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(4), 3));
    assert_eq!(
        [0, 1, 2, 10, 11, 15].map(|r| cpu.gpr[r]),
        [0xC0DE, USER2, LASTV, USER2, LASTV, DSPRQ]
    );
    assert!(timer_is(&cpu, 0x0000_0500_0000_0000));
    assert_eq!(byte(&mem, USER + 0x59), 0x00);
    assert_eq!(doubleword(&mem, USER + 0x80), 0x0000_0123_4567_8900);
    // The last user the system's VMBLOK, or the user found: no check.
    for last in [SYSVM, USER2] {
        let (cpu, _) = dispatch(&DSP2, |_, mem| {
            words(mem, 0x3EC, &[last]);
            put(mem, last + 0x5A, &[0x40]);
        });
        assert_eq!(cpu.psw.address, 0x012346);
    }
}

#[test]
fn dsp2_with_vmnoecps_or_no_user_to_dispatch() {
    // VMNOECPS (+20): R1 the user found, R10 the run list's head, R11 the
    // system's VMBLOK, R15 DMKDSPRQ, cc 0.
    let (cpu, mem) = dispatch(&DSP2, |_, mem| put(mem, USER2 + 0x1A7, &[0x01]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(5), 0));
    assert_eq!(
        [1, 10, 11, 15].map(|r| cpu.gpr[r]),
        [USER2, SCHRL, SYSVM, DSPRQ]
    );
    assert_eq!(doubleword(&mem, USER + 0x80), 0x0000_0123_4567_8900);
    // CPSHRLK (+24): R1 the user that ran, R10 as it was, cc 3.
    let (cpu, _) = dispatch(&DSP2, |_, mem| put(mem, 0x34A, &[0x20]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(6), 3));
    assert_eq!([1, 10, 11].map(|r| cpu.gpr[r]), [USER, 10, SYSVM]);
    // Nobody runnable (USER2 in a CP wait, or VMRUN off): R1 and R10 the
    // head, cc 0.
    for (at, v) in [(0x58, 0x20), (0x59, 0x00)] {
        let (cpu, _) = dispatch(&DSP2, |_, mem| put(mem, USER2 + at, &[v]));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(6), 0));
        assert_eq!([1, 10, 11].map(|r| cpu.gpr[r]), [SCHRL, SCHRL, SYSVM]);
    }
}

#[test]
fn dsp2_leaves_it_to_cp_with_a_lock_or_a_machine_check() {
    // Exit +8 (UNLOCK1), nothing changed.
    for (at, v) in [(0x349, 0xFF), (0x6C6, 0x08), (0x6C6, 0x20), (0x69B, 0x10)] {
        let (cpu, mem) = dispatch(&DSP2, |_, mem| put(mem, at, &[v]));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(2), 2));
        assert_eq!((cpu.gpr[1], cpu.gpr[11]), (1, USER));
        assert_eq!(doubleword(&mem, USER + 0x80), 0);
    }
    // Other bits: the dispatch.
    for (at, v) in [(0x349, 0xFE), (0x6C6, 0xD7), (0x69B, 0xEC)] {
        let (cpu, _) = dispatch(&DSP2, |_, mem| put(mem, at, &[v]));
        assert_eq!(cpu.psw.address, 0x012346);
    }
}

#[test]
fn dsp2_leaves_these_users_to_cp() {
    // A user traced by PER (also at R11, where CE does not issue DSP2);
    // the SPMODE V=R user; an invalid RUNPSW (EC, bit 0).
    dispatch_declines(&DSP2, |_, mem| put(mem, USER2 + 0x5E, &[0x80]));
    dispatch_declines(&DSP2, |_, mem| put(mem, USER + 0x5E, &[0x80]));
    dispatch_declines(&DSP2, |_, mem| {
        put(mem, 0x34A, &[0x02]);
        words(mem, 0x3A0, &[USER2]);
    });
    dispatch_declines(&DSP2, |_, mem| {
        put(mem, USER2 + 0x5D, &[0x08]);
        put(mem, USER2 + 0xA8, &[0x80, 0xE9, 0, 0, 0, 0x01, 0x23, 0x46]);
    });
    // SPMODE with another V=R user, or AVMREAL USER2 without SPMODE: the
    // dispatch.
    for (mode, real) in [(0x02, USER), (0xDD, USER2)] {
        let (cpu, _) = dispatch(&DSP2, |_, mem| {
            put(mem, 0x34A, &[mode]);
            words(mem, 0x3A0, &[real]);
        });
        assert_eq!(cpu.psw.address, 0x012346);
    }
}

/// USER2 with the EC option (VMV370R): its ECBLOK, CR4-CR13 X'4000000n',
/// EXTSHCR0 X'00800000', EXTSHCR1 X'0300D000', its CR0's byte 1 X'80'
/// (4K pages, 64K segments), EXTARCH X'80'.
fn ecmode(_: &mut Cpu, mem: &MainStorage) {
    put(mem, USER2 + 0x5C, &[0x40]);
    words(mem, USER2 + 0x0C, &[ECBLOK2]);
    words(mem, ECBLOK2, &[0x0080_0000]);
    for n in 0..10 {
        words(mem, ECBLOK2 + 0x10 + 4 * n, &[0x4000_0000 | n]);
    }
    words(mem, ECBLOK2 + 0x40, &[0x0080_0000, 0x0300_D000]);
    put(mem, ECBLOK2 + 0x56, &[0x00, 0x80]);
}

#[test]
fn dsp2_loads_an_ec_machine_s_control_registers() {
    // EC mode, DAT on: RUNPSW the machine's PSW with X'070D'; CR4-CR13 the
    // ECBLOK's but CR6; CR0 and CR1 the shadow tables' (and in RUNCR0,
    // RUNCR1); VMMCR6 X'04' on.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x08]);
        put(
            mem,
            USER2 + 0xA8,
            &[0x07, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
        );
    });
    let runpsw = [0x07, 0xED, 0x20, 0x00, 0x00, 0x01, 0x23, 0x46];
    assert_eq!(
        (read(&mem, 0x330, 8), cpu.psw.to_bytes()),
        (runpsw.to_vec(), runpsw)
    );
    let mut crs = [0u32; 10];
    for (n, cr) in (0..).zip(crs.iter_mut()) {
        *cr = if n == 2 { 0x0200_0000 } else { 0x4000_0000 | n };
    }
    assert_eq!(cpu.cr[4..14], crs);
    assert_eq!([cpu.cr[0], cpu.cr[1]], [0x0080_0000, 0x0300_D000]);
    assert_eq!(
        [word(&mem, 0x340), word(&mem, 0x344)],
        [0x0080_0000, 0x0300_D000]
    );
    assert_eq!(byte(&mem, USER2 + 0x17C), 0x1F);
    // DAT off: CP's CR0 and the machine's segment table.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x08]);
        put(
            mem,
            USER2 + 0xA8,
            &[0x03, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
        );
    });
    assert_eq!([cpu.cr[0], cpu.cr[1]], [0x00C0_0000, SEGMENTS]);
    assert_eq!((cpu.cr[4], byte(&mem, USER2 + 0x17C)), (0x4000_0000, 0x1B));
    // The BC mode with the EC option: CR4-CR13, and byte 0 of its PSW a
    // channel mask, not DAT.
    let (cpu, _) = dispatch(&DSP2, ecmode);
    assert_eq!(
        [cpu.cr[0], cpu.cr[1], cpu.cr[5]],
        [0x00C0_0000, SEGMENTS, 0x4000_0001]
    );
    // An EC machine with VMNEWCR0 or VMINVSEG on: CP's ABEND DSP002.
    for estat in [0x0C, 0x0A] {
        dispatch_declines(&DSP2, |cpu, mem| {
            ecmode(cpu, mem);
            put(mem, USER2 + 0x5D, &[estat]);
            put(
                mem,
                USER2 + 0xA8,
                &[0x03, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
            );
        });
    }
}

#[test]
fn dsp2_invalidates_the_shadow_tables_with_dmkvatab() {
    // VMSHADT and VMINVPAG: DMKVATAB's ZAPSEGS with the row EXTARCH; the
    // registers at the call at BALRSAVE (R14 the BALR's link with cc 3,
    // R15 DMKVATAB); VMBADCR0, VMINVPAG and the others off; CP's PTLB
    // request done.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        ecmode(cpu, mem);
        put(mem, ARCHTECT + 0x88, &[0x08]);
        put(mem, ARCHTECT + 0x92, &32u16.to_be_bytes());
        words(mem, SHADOW, &[0x0000_D101, 0x0000_0000, 0x0000_D141]);
        put(mem, 0xD100, &[0xEE; 0x80]);
        words(mem, ECBLOK2 + 0x48, &[0x0040_0040]);
        put(mem, USER2 + 0x5D, &[0xA9]);
        put(
            mem,
            USER2 + 0xA8,
            &[0x07, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
        );
        words(mem, ECBLOK2 + 0x44, &[SHADOW]);
    });
    assert_eq!(cpu.psw.address, 0x012346);
    assert_eq!(
        [SHADOW, SHADOW + 4, SHADOW + 8].map(|a| word(&mem, a)),
        [0xD100, 0x0000_0001, 0xD140]
    );
    assert_eq!(read(&mem, 0xD100, 0x20), [0x08; 0x20]);
    assert_eq!(read(&mem, 0xD140, 0x20), [0x08; 0x20]);
    assert_eq!(byte(&mem, USER2 + 0x5D), 0x88);
    assert_eq!(byte(&mem, 0x69B), 0x00);
    let mut regs: Vec<u32> = (0..16).collect();
    regs[0] = 0x0080_0000;
    regs[1] = SHADOW;
    regs[2] = ECBLOK2;
    regs[10] = USER2;
    regs[11] = USER2;
    regs[14] = 0x7000_0000 | (dsp12_exit(2) + 0x354);
    regs[15] = ARCHTECT - 0x944;
    assert_eq!(registers(&mem, 0x240), regs);
    assert_eq!(cpu.cr[1], SHADOW);
    // DMKVATAB's other cases, CP's: CE's VMSTBYPS, a CR0 of a format
    // DMKVAT does not know, VMNEWCR0 or VMINVSEG (BC mode), no EC option,
    // an address in place of the shadow segment table's lengths.
    let plain = |cpu: &mut Cpu, mem: &MainStorage| {
        ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x81]);
        words(mem, ECBLOK2 + 0x44, &[SHADOW]);
        words(mem, ECBLOK2 + 0x48, &[0x0040_0040]);
    };
    dispatch_declines(&DSP2, |cpu, mem| {
        plain(cpu, mem);
        words(mem, ECBLOK2 + 0x48, &[0x007F_5000]);
    });
    dispatch_declines(&DSP2, |cpu, mem| {
        plain(cpu, mem);
        put(mem, USER2 + 0x199, &[0x04]);
    });
    for format in [0x00, 0xC0, 0xA0, 0x88, 0x81] {
        dispatch_declines(&DSP2, |cpu, mem| {
            plain(cpu, mem);
            put(mem, ECBLOK2 + 1, &[format]);
        });
    }
    for estat in [0x85, 0x83] {
        dispatch_declines(&DSP2, |cpu, mem| {
            plain(cpu, mem);
            put(mem, USER2 + 0x5D, &[estat]);
        });
    }
    dispatch_declines(&DSP2, |cpu, mem| {
        plain(cpu, mem);
        put(mem, USER2 + 0x5C, &[0x00]);
        // R2 the ECBLOK all the same (USER2 ran last: no FNDUSRD).
        words(mem, 0x338, &[USER2]);
        cpu.gpr[2] = ECBLOK2;
    });
    // The known formats: 2K pages, and 4K pages with 1M segments.
    for format in [0x40, 0x90] {
        let (cpu, _) = dispatch(&DSP2, |cpu, mem| {
            plain(cpu, mem);
            put(mem, ECBLOK2 + 1, &[format]);
            words(mem, ECBLOK2 + 0x44, &[SHADOW]);
            words(mem, ECBLOK2 + 0x48, &[0x0040_0040]);
        });
        assert_eq!(cpu.psw.address, 0x012346);
    }
}

#[test]
fn dsp2_gives_the_vm_assist_its_cr6() {
    // CPMICON and a MICBLOK: VMMCR6 X'80', X'20' for VMSHR, X'40' for the
    // problem state; CR6 VMMICRO; MICVIP's X'80' off without anything
    // pending.
    let micro = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, 0x34A, &[0x40]);
        words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
        put(mem, MICBLOK + 8, &[0xFF]);
    };
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        micro(cpu, mem);
        put(mem, USER2 + 0x5A, &[0x40]);
    });
    assert_eq!(cpu.cr[6], 0xFB00_0000 | MICBLOK);
    assert_eq!(
        (byte(&mem, USER2 + 0x17C), byte(&mem, MICBLOK + 8)),
        (0xFB, 0x7F)
    );
    // The supervisor state, no VMSHR (the real PSW in the problem state
    // all the same).
    let (cpu, _) = dispatch(&DSP2, |cpu, mem| {
        micro(cpu, mem);
        put(mem, USER2 + 0xA9, &[0xE0]);
    });
    assert_eq!(cpu.cr[6], 0x9B00_0000 | MICBLOK);
    assert_eq!(cpu.psw.to_bytes()[1], 0xED);
    // Without CPMICON, a MICBLOK, or with the tracing of X'45': CP's CR6.
    for (at, v) in [
        (0x34A, 0x9D),
        (USER2 + 0x17D, 0x00),
        (USER2 + 0x5E, 0x01),
        (USER2 + 0x5E, 0x04),
        (USER2 + 0x5E, 0x40),
    ] {
        let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
            micro(cpu, mem);
            put(
                mem,
                at,
                &[v, 0, 0][..if at == USER2 + 0x17D { 3 } else { 1 }],
            );
        });
        assert_eq!((cpu.cr[6], byte(&mem, USER2 + 0x17C)), (0x0200_0000, 0x1B));
        assert_eq!(byte(&mem, MICBLOK + 8), 0xFF);
    }
}

#[test]
fn dsp2_finds_the_interruptions_pending_for_the_vm_assist() {
    let micro = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, 0x34A, &[0x40]);
        words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
        put(mem, MICBLOK + 8, &[0x7F]);
    };
    let vip = |setup: &dyn Fn(&mut Cpu, &MainStorage)| {
        let (_, mem) = dispatch(&DSP2, |cpu, mem| {
            micro(cpu, mem);
            setup(cpu, mem);
        });
        byte(&mem, MICBLOK + 8)
    };
    // BC mode: any I/O interruption; not VMPEND's PER.
    assert_eq!(vip(&|_, mem| put(mem, USER2 + 0x6A, &[0x00, 0x01])), 0xFF);
    assert_eq!(vip(&|_, mem| put(mem, USER2 + 0x63, &[0x08])), 0x7F);
    // EC mode: an I/O interruption of a channel its CR2 enables; VMPEND's
    // PER event.
    let ec = |cpu: &mut Cpu, mem: &MainStorage| {
        ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x08]);
        put(
            mem,
            USER2 + 0xA8,
            &[0x03, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
        );
        put(mem, USER2 + 0x6A, &[0x40, 0x00]);
    };
    assert_eq!(
        vip(&|cpu, mem| {
            ec(cpu, mem);
            words(mem, ECBLOK2 + 8, &[0x4000_0000]);
        }),
        0xFF
    );
    assert_eq!(
        vip(&|cpu, mem| {
            ec(cpu, mem);
            words(mem, ECBLOK2 + 8, &[0xBFFF_FFFF]);
        }),
        0x7F
    );
    assert_eq!(
        vip(&|cpu, mem| {
            ec(cpu, mem);
            put(mem, USER2 + 0x63, &[0x08]);
        }),
        0xFF
    );
    // A queued external interruption its CR0 enables (VMVCR0 without the
    // EC option, the ECBLOK's CR0 with it), the mask sign-extended.
    let queued = |mem: &MainStorage, second: u16, cr0: u32| {
        words(mem, USER2 + 0x184, &[0x5B00]);
        words(mem, 0x5B00, &[0x5B10, 0, 0x0000_0001]);
        words(mem, 0x5B10, &[0, 0]);
        put(mem, 0x5B1A, &second.to_be_bytes());
        words(mem, USER2 + 0x0C, &[cr0]);
    };
    assert_eq!(vip(&|_, mem| queued(mem, 0x0040, 0x40)), 0xFF);
    assert_eq!(vip(&|_, mem| queued(mem, 0x8000, 0x8000_0000)), 0xFF);
    assert_eq!(vip(&|_, mem| queued(mem, 0x0040, 0x80)), 0x7F);
    assert_eq!(
        vip(&|cpu, mem| {
            ec(cpu, mem);
            words(mem, USER2 + 0x184, &[0x5B00]);
            words(mem, 0x5B00, &[0, 0, 0x0000_0080]);
            words(mem, ECBLOK2, &[0x0080_0080]);
        }),
        0xFF
    );
}

#[test]
fn dsp2_traces_the_dispatch() {
    // TRAC0A: X'8A' (CP's X'0A' with the first bit of an entry of ECPS),
    // zeros, the user, RUNPSW.
    let (_, mem) = dispatch(&DSP2, |_, mem| {
        put(mem, 0x401, &[0x80]);
        put(mem, TRACE, &[0xEE; 16]);
    });
    assert_eq!(read(&mem, TRACE, 8), [0x8A, 0, 0, 0, 0, 0, 0x54, 0x00]);
    assert_eq!(
        read(&mem, TRACE + 8, 8),
        [0x07, 0xED, 0x1A, 0x00, 0x00, 0x01, 0x23, 0x46]
    );
    assert_eq!(word(&mem, 0x14), TRACE + 16);
    // At the table's last entry: on at its start.
    let (_, mem) = dispatch(&DSP2, |_, mem| {
        put(mem, 0x401, &[0x80]);
        words(mem, 0x14, &[TRACE + 48]);
    });
    assert_eq!((byte(&mem, TRACE + 48), word(&mem, 0x14)), (0x8A, TRACE));
    // A PTLB requested: done, the request off.
    let (_, mem) = dispatch(&DSP2, |_, mem| put(mem, 0x69B, &[0x02]));
    assert_eq!(byte(&mem, 0x69B), 0x00);
}

#[test]
fn dsp2_purges_the_tlb_where_cp_requested_it() {
    // The machine's page 1 (real X'B000') in the TLB from an LPSW there
    // back to CP; the page then moved to X'C000'; DSP2 with CP's PTLB
    // request (APSTAT2 X'02') dispatches USER2 at X'1000': its first
    // instruction is the one at X'C000'.
    let (mut cpu, mem) = cp(&DSP2, true, |cpu, mem| {
        dispatching(cpu, mem);
        words(mem, 0x3D4, &[0x0080_0000]);
        put(
            mem,
            USER2 + 0xA8,
            &[0xFF, 0xE1, 0, 0, 0xDA, 0x00, 0x10, 0x00],
        );
        put(mem, 0x69B, &[0x02]);
        put(mem, 0xB000, &[0x82, 0x00, 0x0F, 0xF8]);
        put(mem, 0xAFF8, &[0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
        put(mem, 0xC000, &[0x41, 0x10, 0x01, 0x23]);
        cpu.psw = Psw::from_bytes([0x04, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, PROGRAM);
    put(&mem, PAGES + 2, &0x00C0u16.to_be_bytes());
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.address, byte(&mem, 0x69B)), (0x1000, 0x00));
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[1], cpu.psw.address), (0x123, 0x1004));
}

#[test]
fn dsp2_charges_its_own_time_to_the_cpu_timer_it_replaces() {
    // The real-time mode: the host's time up to the CPU timer being set
    // passes on CP's CPU timer, as for SPT; USER2's timer starts at its
    // VMTMOUTQ. The host clock reads 1000 at the instruction's start (CP's
    // timer then stored at UNLOCK1), 51000 where it sets the timer (the
    // time the instruction took), then 52000.
    let reads = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let (mut cpu, mem) = cp(&DSP2, true, |cpu, mem| {
        dispatching(cpu, mem);
        let reads = reads.clone();
        cpu.host_clock = Some(HostClock::new(move || {
            let i = reads.get();
            reads.set(i + 1);
            [1000, 51_000, 52_000][i.min(2)]
        }));
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    cpu.sync_time(&mem);
    assert_eq!(cpu.cpu_timer, 0x0000_0300_0000_0000 - 1000);
    assert_eq!(
        doubleword(&mem, USER + 0x80),
        (0x0000_0123_4567_89AB - 1000) & !0xFF
    );
}

/// Two IOBLOKs stacked for USER2, the first to go on at X'1D00'; USER2's
/// count of stacked blocks 2.
fn stacked_io(_: &mut Cpu, mem: &MainStorage) {
    words(mem, DSPRQ + 8, &[IOBLK, IOBLK2]);
    words(mem, IOBLK + 8, &[IOBLK2, DSPRQ]);
    words(mem, IOBLK2 + 8, &[DSPRQ, IOBLK]);
    words(mem, IOBLK + 0x18, &[USER2, 0x1D00]);
    put(mem, USER2 + 0x1CC, &2u16.to_be_bytes());
}

#[test]
fn dsp2_goes_on_with_a_stacked_ioblok() {
    // Off its chain; the count one less (R2); R3 the block before it; R9
    // the link of CP's BAL to LOCKRLDS (cc 1); R10 the block, R11 its
    // user, R12 its IRA; R1 the user that ran, R15 DMKDSPRQ; the user's
    // CPU timer, STACKVM; cc 0.
    let (cpu, mem) = dispatch(&DSP2, stacked_io);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1D00, 0));
    assert_eq!(
        [word(&mem, DSPRQ + 8), word(&mem, IOBLK2 + 12)],
        [IOBLK2, DSPRQ]
    );
    assert_eq!(read(&mem, USER2 + 0x1CC, 2), [0, 1]);
    assert_eq!(
        [1, 2, 3, 9, 10, 11, 12, 14, 15].map(|r| cpu.gpr[r]),
        [
            USER,
            1,
            DSPRQ,
            0x9000_0000 | (dsp12_exit(2) + 0x8A),
            IOBLK,
            USER2,
            0x1D00,
            0x4000_0000 | CALLER,
            DSPRQ
        ]
    );
    assert!(timer_is(&cpu, 0x0000_0400_0000_0000));
    assert_eq!(word(&mem, 0x6D0), USER2);
    assert_eq!(doubleword(&mem, USER + 0x80), 0x0000_0123_4567_8900);
    // Traced (TRAC10): X'90' (CP's X'10' with the first bit of an entry
    // of ECPS), the user, its VMRSTAT word, the block, its IRA; R1 the
    // IRA, R2 the next entry, R14 X'10', R15 the entry, cc of CP's
    // compare with TRACEND.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        stacked_io(cpu, mem);
        put(mem, 0x401, &[0x08]);
        put(mem, USER2 + 0x58, &[0x01]);
    });
    assert_eq!(
        read(&mem, TRACE, 16),
        [
            0x90, 0x00, 0x54, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x5A, 0x00, 0x00, 0x00,
            0x1D, 0x00
        ]
    );
    assert_eq!(
        ([1, 2, 14, 15].map(|r| cpu.gpr[r]), cpu.psw.cc),
        ([0x1D00, TRACE + 16, 0x10, TRACE], 1)
    );
    // At the table's last entry: R2 its start, cc 0.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        stacked_io(cpu, mem);
        put(mem, 0x401, &[0x08]);
        words(mem, 0x14, &[TRACE + 48]);
    });
    assert_eq!(
        (cpu.gpr[2], cpu.psw.cc, word(&mem, 0x14)),
        (TRACE, 0, TRACE)
    );
    // A count of X'8000' (CP's LH and BCTR): X'7FFF', R2 X'FFFF7FFF'.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        stacked_io(cpu, mem);
        put(mem, USER2 + 0x1CC, &0x8000u16.to_be_bytes());
    });
    assert_eq!(
        (cpu.gpr[2], read(&mem, USER2 + 0x1CC, 2)),
        (0xFFFF_7FFF, vec![0x7F, 0xFF])
    );
}

/// A CPEXBLOK stacked for USER2 in free storage (10 doublewords): to go
/// on at X'1D80', its registers X'3000000r' but R11 USER2.
fn stacked_cpex(_: &mut Cpu, mem: &MainStorage) {
    words(mem, DSPRQ, &[CPEX, CPEX]);
    words(mem, CPEX, &[DSPRQ, DSPRQ, 0, 0x1D80]);
    for r in 0..16 {
        words(mem, CPEX + 0x10 + 4 * r, &[0x3000_0000 | r]);
    }
    words(mem, CPEX + 0x3C, &[USER2]);
    put(mem, USER2 + 0x1CC, &1u16.to_be_bytes());
    words(mem, 0x4EC, &[AFRET_IS]);
}

#[test]
fn dsp2_goes_on_with_a_stacked_cpexblok() {
    // Off its chain; the count one less; the user's CPU timer, STACKVM;
    // DSPSAVE R12-R14, the address, R0, R1; the block given back as
    // DMKFRET does it (10 doublewords: SUBTABLE + 12), FREESAVE the
    // registers at the CALL (R14 its link at FRETCPEX + 6 with cc 1); the
    // block's registers, R15 its address, cc of CP's LTR.
    let (cpu, mem) = dispatch(&DSP2, stacked_cpex);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1D80, 2));
    assert_eq!([word(&mem, DSPRQ), word(&mem, DSPRQ + 4)], [DSPRQ, DSPRQ]);
    assert_eq!(read(&mem, USER2 + 0x1CC, 2), [0, 0]);
    assert!(timer_is(&cpu, 0x0000_0400_0000_0000));
    assert_eq!(word(&mem, 0x6D0), USER2);
    let mut regs: Vec<u32> = (0..16).map(|r| 0x3000_0000 | r).collect();
    regs[11] = USER2;
    regs[15] = 0x1D80;
    assert_eq!(cpu.gpr.to_vec(), regs);
    assert_eq!(
        (0..6)
            .map(|i| word(&mem, DSPRQ + 0x28 + 4 * i))
            .collect::<Vec<_>>(),
        [
            0x3000_000C,
            0x3000_000D,
            0x3000_000E,
            0x1D80,
            0x3000_0000,
            0x3000_0001
        ]
    );
    assert_eq!((word(&mem, SUBTABLE + 12), word(&mem, CPEX)), (CPEX, 0));
    let mut saved = regs.clone();
    saved[0] = 10;
    saved[1] = CPEX;
    saved[12] = 12;
    saved[13] = 13;
    saved[14] = 0x5000_0000 | (dsp12_exit(3) + 6);
    saved[15] = AFRET_IS;
    assert_eq!(registers(&mem, 0x280), saved);
    // Traced (TRAC67): CP's FRET entry with the CPEXBLOK's R11.
    let (_, mem) = dispatch(&DSP2, |cpu, mem| {
        stacked_cpex(cpu, mem);
        put(mem, 0x400, &[0x04]);
    });
    assert_eq!(read(&mem, TRACE, 4), [0x87, 0x00, 0x54, 0x00]);
    // An address of zero: cc 0; with bit 0: cc 1, on at bits 8-31.
    for (add, cc) in [(0, 0), (0x8000_1D80, 1)] {
        let (cpu, _) = dispatch(&DSP2, |cpu, mem| {
            stacked_cpex(cpu, mem);
            words(mem, CPEX + 0x0C, &[add]);
        });
        assert_eq!(
            (cpu.psw.address, cpu.psw.cc, cpu.gpr[15]),
            (add & 0xFF_FFFF, cc, add)
        );
    }
}

#[test]
fn dsp2_leaves_the_cpexblok_s_fret_to_cp() {
    // The block below DMKFREHI: exit +12 (FRETCPEX) with R0 10, R1 the
    // block, R2-R11 its registers, R12-R14 as they were, R15 DMKDSPRQ, cc
    // 1; the block off its chain, DSPSAVE stored; nothing of the FRET.
    let (cpu, mem) = dispatch(&DSP2, |cpu, mem| {
        stacked_cpex(cpu, mem);
        words(mem, FRETL + 8, &[0xF000]);
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(3), 1));
    let mut regs: Vec<u32> = (0..16).map(|r| 0x3000_0000 | r).collect();
    regs[0] = 10;
    regs[1] = CPEX;
    regs[11] = USER2;
    regs[12] = 12;
    regs[13] = 13;
    regs[14] = 0x4000_0000 | CALLER;
    regs[15] = DSPRQ;
    assert_eq!(cpu.gpr.to_vec(), regs);
    assert_eq!(word(&mem, DSPRQ), DSPRQ);
    assert_eq!(word(&mem, DSPRQ + 0x34), 0x1D80);
    assert_eq!((word(&mem, SUBTABLE + 12), word(&mem, CPEX)), (0, DSPRQ));
    assert_eq!(word(&mem, 0x280), 0);
}

#[test]
fn dsp1_dispatches_through_unlock() {
    // USER's state equal to SCHMON under SCHMASK: UNLOCK and DSP2's
    // dispatch (USER2 first on the run list).
    let (cpu, mem) = dispatch(&DSP1, |_, mem| {
        put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
        words(mem, SCHRL, &[USER2]);
        words(mem, USER2, &[USER]);
        words(mem, USER, &[SCHRL]);
    });
    dispatched_user2(&cpu, &mem);
    // The system's VMBLOK at R11: UNLOCK too.
    let (cpu, mem) = dispatch(&DSP1, |cpu, _| cpu.gpr[11] = SYSVM);
    dispatched_user2(&cpu, &mem);
    assert_eq!(doubleword(&mem, SYSVM + 0x80), 0x0000_0123_4567_8900);
    // A user traced by PER at UNLOCK: CE's HRC074DK, exit +8 with R1 the
    // SL's zero and cc 3.
    let (cpu, mem) = dispatch(&DSP1, |_, mem| {
        put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
        put(mem, USER + 0x5E, &[0x80]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, cpu.gpr[1]),
        (dsp12_exit(2), 3, 0)
    );
    assert_eq!(doubleword(&mem, USER + 0x80), 0);
    // CP's lock held: exit +8 too, with the cc 0 of CP's TM at UNLOCK.
    let (cpu, _) = dispatch(&DSP1, |_, mem| {
        put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
        put(mem, 0x349, &[0xFF]);
    });
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, cpu.gpr[1]),
        (dsp12_exit(2), 0, 0)
    );
}

/// CP's START I/O to the device X'00E', whose ending is pending at once,
/// with channel 0 enabled in CR2. Nothing is left of the count after it
/// (D97), as where a user ran since; the time in which a program in the
/// problem state takes no I/O interruption (D139) has not passed.
fn io_pending(cpu: &mut Cpu, mem: &MainStorage) {
    // SIO X'00E'; the CCW writes one byte.
    put(mem, 0xF800, &[0x9C, 0x00, 0x00, 0x0E]);
    put(mem, 0xF808, &[0x01, 0, 0xF8, 0x10, 0, 0, 0, 1]);
    words(mem, 72, &[0xF808]);
    cpu.io.untimed();
    let device = Box::new(Loopback::new(1));
    cpu.io.attach(0x00E, ChannelType::ByteMultiplexer, device);
    cpu.cr[2] = 0x8000_0000;
    let psw = cpu.psw;
    let timer = cpu.cpu_timer;
    cpu.psw.address = 0xF800;
    assert_eq!(cpu.step(mem), Step::Executed);
    assert_eq!(cpu.psw.cc, 0);
    cpu.psw = psw;
    cpu.cpu_timer = timer;
    assert!(cpu.io_hold > 0 && cpu.io_hold_until > cpu.tod.base);
    cpu.io_hold = 0;
}

/// USER to go on through UNLOCK with DSP1, USER2 first on the run list.
fn through_unlock(mem: &MainStorage) {
    put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
    words(mem, SCHRL, &[USER2]);
    words(mem, USER2, &[USER]);
    words(mem, USER, &[SCHRL]);
}

/// An I/O interruption that CP's window would take is left to it, by DSP1
/// and DSP2 and for both CPs: CP opens the window before it looks at the
/// CPEXBLOKs, whether one is stacked or not (LY20-0892-4 p. 310).
#[test]
fn dsp1_and_dsp2_leave_a_pending_io_interruption_to_cp_s_window() {
    for program in [&DSP1, &DSP2] {
        for stacked in [false, true] {
            let setup = |cpu: &mut Cpu, mem: &MainStorage| {
                through_unlock(mem);
                if stacked {
                    stacked_cpex(cpu, mem);
                }
                io_pending(cpu, mem);
            };
            dispatch_declines(program, setup);
            vmsp_dispatch_declines(program, setup);
        }
        // Also with the time of D139 over.
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            through_unlock(mem);
            io_pending(cpu, mem);
            cpu.io_hold_until = 0;
        };
        dispatch_declines(program, setup);
        vmsp_dispatch_declines(program, setup);
    }
    // CP's window then, its SSM: the interruption comes there.
    let (mut cpu, mem) = cp(&DSP2, true, |cpu, mem| {
        dispatching(cpu, mem);
        io_pending(cpu, mem);
        put(mem, PROGRAM + 6, &[0x80, 0x00, 0x0F, 0x00]); // SSM X'F00'
        put(mem, 0xF00, &[0x02]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.step(&mem), Step::IoInterruption(0x00E));
}

/// What the window would not take leaves DSP1 and DSP2 as they are.
#[test]
fn dsp1_and_dsp2_go_on_where_cp_s_window_takes_nothing() {
    type Setup = fn(&mut Cpu, &MainStorage);
    let cases: [Setup; 3] = [
        // The channel disabled in CR2.
        |cpu, _| cpu.cr[2] = 0x7FFF_FFFF,
        // In the count after CP's START I/O (D97).
        |cpu, _| cpu.io_hold = 100,
        // An external interruption alone, which the user's PSW takes at
        // once.
        |cpu, _| {
            cpu.cr[2] = 0;
            cpu.cr[0] |= 0x80;
            cpu.interval_timer_pending = true;
        },
    ];
    for program in [&DSP1, &DSP2] {
        for case in cases {
            let setup = |cpu: &mut Cpu, mem: &MainStorage| {
                through_unlock(mem);
                io_pending(cpu, mem);
                case(cpu, mem);
            };
            let (cpu, mem) = dispatch(program, setup);
            dispatched_user2(&cpu, &mem);
            let (cpu, _) = vmsp_dispatch(program, setup);
            assert!(cpu.psw.problem);
        }
        // A stacked IOBLOK comes before the window.
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            through_unlock(mem);
            stacked_io(cpu, mem);
            io_pending(cpu, mem);
        };
        let (cpu, _) = dispatch(program, setup);
        assert_eq!(cpu.psw.address, 0x1D00);
        let (cpu, _) = vmsp_dispatch(program, setup);
        assert_eq!(cpu.psw.address, 0x1D00);
    }
}

#[test]
fn dsp1_sees_to_the_user_first() {
    // CHKILL: VMKILL off, SCHDL (+4) with cc 0, R1 the SL's result.
    let (cpu, _) = dispatch(&DSP1, |_, _| {});
    assert_eq!(
        (cpu.psw.address, cpu.psw.cc, cpu.gpr[1]),
        (dsp12_exit(1), 0, 0xFFF4_0000)
    );
    // VMKILL with VMCF and not VMCFREAD: SCHDL with cc 3.
    let (cpu, mem) = dispatch(&DSP1, |_, mem| put(mem, USER + 0x5A, &[0x03]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(1), 3));
    assert_eq!(byte(&mem, USER + 0x5A), 0x03);
    // VMKILL with VMCFREAD, or without VMCF: OFF, VMCFREAD and VMKILL off,
    // VMLOGOFF on, OFFCALL (+0) with cc 1.
    for (ostat, qstat) in [(0x03, 0x02), (0x01, 0x00)] {
        let (cpu, mem) = dispatch(&DSP1, |_, mem| {
            put(mem, USER + 0x5A, &[ostat, qstat | 0x81])
        });
        assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(0), 1));
        assert_eq!(read(&mem, USER + 0x58, 4), [0x02, 0x80, ostat & 0xFE, 0x81]);
    }
    // VMLOGOFF already on: UNLOCK, and the dispatch.
    let (cpu, mem) = dispatch(&DSP1, |_, mem| {
        put(mem, USER + 0x58, &[0x02]);
        put(mem, USER + 0x5A, &[0x01, 0x02]);
    });
    dispatched_user2(&cpu, &mem);
    assert_eq!(read(&mem, USER + 0x58, 4), [0x02, 0x00, 0x00, 0x00]);
}

// ---------------------------------------------------------------------
// DSP1 and DSP2 for the VM/SP line (D121)
// ---------------------------------------------------------------------

/// [`dispatching`] for R5's CP: F4096 (X'4CC') X'1000', X40FFS (X'4D8')
/// X'40FFFFFF'; R10 X'C0DE0010'. R13 is X'D': the third base register
/// X'100D'.
fn r5_dispatching(cpu: &mut Cpu, mem: &MainStorage) {
    dispatching(cpu, mem);
    words(mem, 0x4CC, &[0x1000]);
    words(mem, 0x4D8, &[0x40FF_FFFF]);
    cpu.gpr[10] = 0xC0DE_0010;
}

/// DSP1 or DSP2 with `cp-assist-vmsp` from [`r5_dispatching`] and
/// `setup`: one step that completes.
fn vmsp_dispatch(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let (mut cpu, mem) = vmsp(program, |cpu, mem| {
        r5_dispatching(cpu, mem);
        setup(cpu, mem);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    (cpu, mem)
}

/// With `cp-assist-vmsp` from [`r5_dispatching`] and `setup` the
/// instruction is a no-op: CP's own code.
fn vmsp_dispatch_declines(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) {
    vmsp_declines(program, |cpu, mem| {
        r5_dispatching(cpu, mem);
        setup(cpu, mem);
    });
}

#[test]
fn the_vmsp_dsp2_dispatches_as_ce_s() {
    // The dispatch of a BC machine, the rest of its quantum, VMCOMP, the
    // trace X'0A' (and TRACSVCR), a PTLB request, the VM assist's CR6 and
    // its pending interruption: as CE's to the LPSW. DSP1 through UNLOCK
    // and its CHKILL exits too.
    fn micro(mem: &MainStorage) {
        put(mem, 0x34A, &[0x40]);
        words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
        put(mem, MICBLOK + 8, &[0x7F]);
        put(mem, USER2 + 0x6A, &[0x00, 0x01]);
    }
    type Setup = fn(&mut Cpu, &MainStorage);
    let cases: [(&[u8], Setup); 9] = [
        (&DSP2, |_, _| {}),
        (&DSP2, |cpu, mem| {
            words(mem, 0x338, &[USER2]);
            cpu.gpr[11] = USER2;
        }),
        (&DSP2, |_, mem| put(mem, USER2 + 0x60, &[0x40])),
        (&DSP2, |_, mem| put(mem, 0x401, &[0x80])),
        (&DSP2, |_, mem| put(mem, 0x69B, &[0x02])),
        (&DSP2, |_, mem| micro(mem)),
        (&DSP1, |_, mem| {
            put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
            words(mem, SCHRL, &[USER2]);
            words(mem, USER2, &[USER]);
            words(mem, USER, &[SCHRL]);
        }),
        (&DSP1, |_, _| {}),
        (&DSP1, |_, mem| put(mem, USER + 0x5A, &[0x01, 0x00])),
    ];
    for (program, setup) in cases {
        let step = as_with_cp_assist(program, |cpu, mem| {
            r5_dispatching(cpu, mem);
            setup(cpu, mem);
        });
        assert_eq!(step, Step::Executed);
    }
    let (cpu, mem) = vmsp_dispatch(&DSP2, |_, _| {});
    dispatched_user2(&cpu, &mem);
    // TRAC0A: TRACSVCR the next entry, as TRACCURR.
    let (_, mem) = vmsp_dispatch(&DSP2, |_, mem| put(mem, 0x401, &[0x80]));
    assert_eq!(byte(&mem, TRACE), 0x8A);
    assert_eq!([word(&mem, 0x14), word(&mem, 0x7B8)], [TRACE + 16; 2]);
}

#[test]
fn the_vmsp_dsp1_and_dsp2_go_on_for_a_user_traced_by_per() {
    // R5's UNLOCK has no test of R11 for PER: DSP1 goes on to the
    // dispatch (USER2 first on the run list), and DSP2 with R11 traced
    // dispatches too.
    let (cpu, mem) = vmsp_dispatch(&DSP1, |_, mem| {
        put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
        put(mem, USER + 0x5E, &[0x80]);
        words(mem, SCHRL, &[USER2]);
        words(mem, USER2, &[USER]);
        words(mem, USER, &[SCHRL]);
    });
    dispatched_user2(&cpu, &mem);
    let (cpu, mem) = vmsp_dispatch(&DSP2, |_, mem| put(mem, USER + 0x5E, &[0x80]));
    dispatched_user2(&cpu, &mem);
    // The user to dispatch traced by PER: CP's own path, as CE's.
    vmsp_dispatch_declines(&DSP2, |_, mem| put(mem, USER2 + 0x5E, &[0x80]));
}

#[test]
fn the_vmsp_dsp2_exits_with_r5_s_registers() {
    // Exit +8 at UNLOCK1 (CP's lock): R10 as it was for DSP2; DSP1's UNLOCK
    // set it to R13 + F4096. The interval timer as it was.
    let lock = |_: &mut Cpu, mem: &MainStorage| put(mem, 0x349, &[0xFF]);
    let (cpu, mem) = vmsp_dispatch(&DSP2, lock);
    assert_eq!((cpu.psw.address, cpu.gpr[10]), (dsp12_exit(2), 0xC0DE_0010));
    assert_eq!(word(&mem, 0x50), 0x1234);
    let (cpu, _) = vmsp_dispatch(&DSP1, |cpu, mem| {
        lock(cpu, mem);
        put(mem, USER + 0x58, &[0x00, 0x0C, 0x00, 0x00]);
    });
    assert_eq!((cpu.psw.address, cpu.gpr[10]), (dsp12_exit(2), 0x100D));
    // CPSHRLK (+24): R10 R13 + F4096, R3 as it was; WINDOW's X40FFS in
    // the interval timer.
    let (cpu, mem) = vmsp_dispatch(&DSP2, |_, mem| put(mem, 0x34A, &[0x20]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(6), 3));
    assert_eq!([1, 3, 10, 11].map(|r| cpu.gpr[r]), [USER, 3, 0x100D, SYSVM]);
    assert_eq!(word(&mem, 0x50), 0x40FF_FFFF);
    // Nobody runnable (+24): R1 and R3 the head.
    let (cpu, _) = vmsp_dispatch(&DSP2, |_, mem| put(mem, USER2 + 0x59, &[0x00]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(6), 0));
    assert_eq!([1, 3, 10].map(|r| cpu.gpr[r]), [SCHRL, SCHRL, 0x100D]);
    // VMNOECPS (+20): R1 the user, R3 the head, R4 as it was (FREELK's
    // FREELOCK loads it).
    let (cpu, mem) = vmsp_dispatch(&DSP2, |_, mem| put(mem, USER2 + 0x1A7, &[0x01]));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(5), 0));
    assert_eq!(
        [1, 3, 4, 10, 11].map(|r| cpu.gpr[r]),
        [USER2, SCHRL, 4, 0x100D, SYSVM]
    );
    assert_eq!(word(&mem, 0x50), 0x40FF_FFFF);
    // CKSHRSYS (+16): R4 and R10 the user found (CKSHRCPA's LR R4,R10),
    // R2 and R11 the last user, cc 3.
    let (cpu, _) = vmsp_dispatch(&DSP2, |_, mem| {
        words(mem, 0x3EC, &[LASTV]);
        put(mem, LASTV + 0x5A, &[0x40]);
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (dsp12_exit(4), 3));
    assert_eq!(
        [1, 2, 3, 4, 10, 11].map(|r| cpu.gpr[r]),
        [USER2, LASTV, SCHRL, USER2, USER2, LASTV]
    );
}

#[test]
fn the_vmsp_dsp2_goes_on_with_a_stacked_ioblok() {
    // R8 the block too; R9 the link X'90' after UNLOCK1; the interval
    // timer as it was (WINDOW comes after).
    let (cpu, mem) = vmsp_dispatch(&DSP2, stacked_io);
    assert_eq!(cpu.psw.address, 0x1D00);
    assert_eq!(
        [8, 9, 10, 11, 12].map(|r| cpu.gpr[r]),
        [
            IOBLK,
            0x9000_0000 | (dsp12_exit(2) + 0x90),
            IOBLK,
            USER2,
            0x1D00
        ]
    );
    assert_eq!(word(&mem, 0x50), 0x1234);
    // Traced: TRACSVCR the next entry, as TRACCURR.
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        stacked_io(cpu, mem);
        put(mem, 0x401, &[0x08]);
    });
    assert_eq!(byte(&mem, TRACE), 0x90);
    assert_eq!([word(&mem, 0x14), word(&mem, 0x7B8)], [TRACE + 16; 2]);
}

#[test]
fn the_vmsp_dsp2_goes_on_with_a_stacked_cpexblok() {
    // As CE's, after WINDOW's X40FFS in the interval timer; FRETCPEX's
    // FRET R5's, R15 DMKFRTT at FREESAVE + X'3C' (L R15,X'10'(,R15) after
    // the E615 at AFRET).
    let r5 = |cpu: &mut Cpu, mem: &MainStorage| {
        stacked_cpex(cpu, mem);
        put(mem, AFRET_IS + 6, &[0x58, 0xF0, 0xF0, 0x10]);
        words(mem, AFRET_IS + 0x10, &[DMKFRTT]);
    };
    let (cpu, mem) = vmsp_dispatch(&DSP2, r5);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1D80, 2));
    assert_eq!((word(&mem, SUBTABLE + 12), word(&mem, CPEX)), (CPEX, 0));
    assert_eq!(word(&mem, 0x50), 0x40FF_FFFF);
    assert_eq!((word(&mem, 0x2BC), cpu.gpr[15]), (DMKFRTT, 0x1D80));
    // Without the L R15 there: exit +12, CP's FRETCPEX.
    let (cpu, _) = vmsp_dispatch(&DSP2, stacked_cpex);
    assert_eq!(cpu.psw.address, dsp12_exit(3));
}

/// USER2 with the EC option ([`ecmode`]) in the EC mode with DAT on
/// (VMPSW X'07E1...', VMESTAT X'08'); its EXTHWMRK X'100000', VMSIZE
/// X'200000'.
fn r5_ecmode(cpu: &mut Cpu, mem: &MainStorage) {
    ecmode(cpu, mem);
    put(mem, USER2 + 0x5D, &[0x08]);
    put(
        mem,
        USER2 + 0xA8,
        &[0x07, 0xE1, 0x20, 0, 0, 0x01, 0x23, 0x46],
    );
    words(mem, ECBLOK2 + 0x50, &[0x10_0000]);
    words(mem, USER2 + 0x14, &[0x20_0000]);
}

/// DSP2 for USER2 with `cp-assist-vmsp` after [`r5_dispatching`] and
/// `setup`: the control registers before and after, and the storage.
fn r5_crs(setup: impl Fn(&mut Cpu, &MainStorage)) -> ([u32; 16], Cpu, MainStorage) {
    let (mut cpu, mem) = vmsp(&DSP2, |cpu, mem| {
        r5_dispatching(cpu, mem);
        setup(cpu, mem);
    });
    let before = cpu.cr;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, 0x012346);
    (before, cpu, mem)
}

#[test]
fn the_vmsp_dsp2_loads_cr8_to_cr11() {
    // The EC option: CR8-CR11 from the ECBLOK's EXTCR8 on, the others as
    // they were. DAT on without VMSHADT: CR0 and CR1 the shadow tables',
    // VMMCR6 without X'04'.
    let (before, cpu, mem) = r5_crs(r5_ecmode);
    assert_eq!(
        cpu.cr[8..12],
        [0x4000_0004, 0x4000_0005, 0x4000_0006, 0x4000_0007]
    );
    for n in [2, 3, 4, 5, 7, 12, 13, 14, 15] {
        assert_eq!(cpu.cr[n], before[n], "CR{n}");
    }
    assert_eq!([cpu.cr[0], cpu.cr[1]], [0x0080_0000, 0x0300_D000]);
    assert_eq!(byte(&mem, USER2 + 0x17C), 0x1B);
    // VMSHADT, the high-water mark below the machine's size: the shadow
    // tables and VMMSHADT.
    let (_, cpu, mem) = r5_crs(|cpu, mem| {
        r5_ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x88]);
    });
    assert_eq!([cpu.cr[0], cpu.cr[1]], [0x0080_0000, 0x0300_D000]);
    assert_eq!(byte(&mem, USER2 + 0x17C), 0x1F);
    // VMSHADT, the high-water mark the machine's size: CP's CR0 and the
    // machine's tables.
    let (_, cpu, mem) = r5_crs(|cpu, mem| {
        r5_ecmode(cpu, mem);
        put(mem, USER2 + 0x5D, &[0x88]);
        words(mem, USER2 + 0x14, &[0x10_0000]);
    });
    assert_eq!([cpu.cr[0], cpu.cr[1]], [0x00C0_0000, SEGMENTS]);
    assert_eq!(byte(&mem, USER2 + 0x17C), 0x1B);
    // The user that ran runs again: CR8 alone, unless CP simulated X'B7'
    // (LCTL) last.
    let again = |cpu: &mut Cpu, mem: &MainStorage| {
        r5_ecmode(cpu, mem);
        words(mem, 0x338, &[USER2]);
        cpu.gpr[11] = USER2;
    };
    let (before, cpu, _) = r5_crs(again);
    assert_eq!([cpu.cr[8], cpu.cr[9]], [0x4000_0004, before[9]]);
    let (_, cpu, _) = r5_crs(|cpu, mem| {
        again(cpu, mem);
        put(mem, USER2 + 0x98, &[0xB7]);
    });
    assert_eq!(cpu.cr[11], 0x4000_0007);
    // CPTRAP's CR8 ORed in (VMGSTAT's VMTRAP), EXTCR8 back as it was.
    let (_, cpu, mem) = r5_crs(|cpu, mem| {
        r5_ecmode(cpu, mem);
        put(mem, USER2 + 0x22C, &[0x80]);
        words(mem, 0x6E4, &[0x0000_FF00]);
    });
    assert_eq!(
        (cpu.cr[8], word(&mem, ECBLOK2 + 0x20)),
        (0x4000_FF04, 0x4000_0004)
    );
    // A BC machine: CPTRAP's CR8 alone, where it has one.
    let (before, cpu, _) = r5_crs(|_, mem| {
        put(mem, USER2 + 0x22C, &[0x80]);
        words(mem, 0x6E4, &[0x0000_FF00]);
    });
    assert_eq!([cpu.cr[8], cpu.cr[4]], [0x0000_FF00, before[4]]);
    let (before, cpu, _) = r5_crs(|_, mem| put(mem, USER2 + 0x22C, &[0x80]));
    assert_eq!(cpu.cr[8], before[8]);
    // CP's ABEND DSP002, and DMKVATAB (VMSHADT and VMINVPAG): CP's.
    for estat in [0x0C, 0x0A, 0x89] {
        vmsp_dispatch_declines(&DSP2, |cpu, mem| {
            r5_ecmode(cpu, mem);
            put(mem, USER2 + 0x5D, &[estat]);
        });
    }
}

#[test]
fn the_vmsp_dsp2_sets_r5_s_bits() {
    // RUNCR0 without LAP370E, CPSTAT5's RUNCRINV off, VMMICRO's MVSA370E
    // off.
    let (cpu, mem) = vmsp_dispatch(&DSP2, |_, mem| {
        words(mem, 0x3D4, &[0x10C0_0000]);
        put(mem, 0x6DF, &[0xFF]);
        put(mem, USER2 + 0x17F, &[0xFF]);
    });
    assert_eq!((cpu.cr[0], word(&mem, 0x340)), (0x00C0_0000, 0x00C0_0000));
    assert_eq!(byte(&mem, 0x6DF), 0xDF);
    assert_eq!(byte(&mem, USER2 + 0x17F), 0xFB);
    // RUN370E another user's: zero; the same user's (CLM of three bytes):
    // kept.
    let (_, mem) = vmsp_dispatch(&DSP2, |_, mem| words(mem, 0x6B8, &[USER]));
    assert_eq!(word(&mem, 0x6B8), 0);
    let (_, mem) = vmsp_dispatch(&DSP2, |_, mem| words(mem, 0x6B8, &[0xFF00_0000 | USER2]));
    assert_eq!(word(&mem, 0x6B8), 0xFF00_0000 | USER2);
}

#[test]
fn the_vmsp_dsp2_purges_the_tlb_for_another_370e_user() {
    // As CE's test of CP's PTLB request, with RUN370E naming another user
    // instead.
    let (mut cpu, mem) = vmsp(&DSP2, |cpu, mem| {
        r5_dispatching(cpu, mem);
        words(mem, 0x3D4, &[0x0080_0000]);
        put(
            mem,
            USER2 + 0xA8,
            &[0xFF, 0xE1, 0, 0, 0xDA, 0x00, 0x10, 0x00],
        );
        words(mem, 0x6B8, &[USER]);
        put(mem, 0xB000, &[0x82, 0x00, 0x0F, 0xF8]);
        put(mem, 0xAFF8, &[0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
        put(mem, 0xC000, &[0x41, 0x10, 0x01, 0x23]);
        cpu.psw = Psw::from_bytes([0x04, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.address, PROGRAM);
    put(&mem, PAGES + 2, &0x00C0u16.to_be_bytes());
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.address, word(&mem, 0x6B8), byte(&mem, 0x69B)),
        (0x1000, 0, 0x00)
    );
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[1], cpu.psw.address), (0x123, 0x1004));
}

#[test]
fn the_vmsp_dsp2_gives_370e_its_cr6_bits() {
    // VMF370E, CP370EON, the EC mode (VMPSW byte 1 X'08'): CR6 through
    // TEMPR6 (X'218') with MVSA370E, and PROB370E for the problem state;
    // VMMICRO's the same; RUNCR0's LAP370E from the ECBLOK's CR0.
    let e370 = |cpu: &mut Cpu, mem: &MainStorage| {
        r5_ecmode(cpu, mem);
        put(mem, USER2 + 0xA9, &[0xE9]);
        put(mem, USER2 + 0x68, &[0x08]);
        put(mem, 0x34A, &[0x01]);
        words(mem, ECBLOK2, &[0x1080_0000]);
    };
    let (cpu, mem) = vmsp_dispatch(&DSP2, e370);
    assert_eq!((cpu.cr[6], word(&mem, 0x218)), (0x4200_0004, 0x4200_0004));
    assert_eq!(
        (byte(&mem, USER2 + 0x17C), byte(&mem, USER2 + 0x17F)),
        (0x5B, 0x04)
    );
    assert_eq!(word(&mem, 0x340) >> 24, 0x10);
    // The supervisor state; the ECBLOK's CR0 without LAP370E.
    let (cpu, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        e370(cpu, mem);
        put(mem, USER2 + 0xA9, &[0xE8]);
        words(mem, ECBLOK2, &[0x0080_0000]);
    });
    assert_eq!(cpu.cr[6], 0x0200_0004);
    assert_eq!(byte(&mem, USER2 + 0x17C), 0x1B);
    assert_eq!(word(&mem, 0x340) >> 24, 0x00);
    // Without CP370EON, or in the BC mode: CP's CR6.
    for (at, v) in [(0x34A, 0x00), (USER2 + 0xA9, 0xE1)] {
        let (cpu, _) = vmsp_dispatch(&DSP2, |cpu, mem| {
            e370(cpu, mem);
            put(mem, at, &[v]);
        });
        assert_eq!(cpu.cr[6], 0x0200_0000);
    }
    // With the VM assist: VMMICRO's flags in TEMPR6.
    let (cpu, _) = vmsp_dispatch(&DSP2, |cpu, mem| {
        e370(cpu, mem);
        put(mem, 0x34A, &[0x41]);
        words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
    });
    assert_eq!(cpu.cr[6], 0xDB00_0004 | MICBLOK);
    // A 370E machine without the EC option: CP's.
    vmsp_dispatch_declines(&DSP2, |cpu, mem| {
        e370(cpu, mem);
        put(mem, USER2 + 0x5C, &[0x00]);
        words(mem, 0x338, &[USER2]);
        cpu.gpr[11] = USER2;
    });
}

#[test]
fn the_vmsp_dsp2_gives_the_vm_assist_r5_s_bits() {
    // CPMICON and a MICBLOK (VMMICRO's low bits not its address): MICEVMA3
    // without ALLXKYOP, MICEVMA2 zero, CR6 VMMICRO.
    let micro = |_: &mut Cpu, mem: &MainStorage| {
        put(mem, 0x34A, &[0x40]);
        words(mem, USER2 + 0x17C, &[0x1F00_0003 | MICBLOK]);
        put(mem, MICBLOK + 0x15, &[0xEE, 0xFF]);
    };
    let (cpu, mem) = vmsp_dispatch(&DSP2, micro);
    assert_eq!(cpu.cr[6], 0xDB00_0003 | MICBLOK);
    assert_eq!(read(&mem, MICBLOK + 0x15, 2), [0x00, 0xE3]);
    // XKEYASST (CPSTAT4 X'40') with the EC option: ALLXKYOP on; without
    // it, nothing.
    let xkey = |cpu: &mut Cpu, mem: &MainStorage, cpstat4: u8| {
        micro(cpu, mem);
        put(mem, 0x6BF, &[cpstat4]);
    };
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        xkey(cpu, mem, 0xC0);
        ecmode(cpu, mem);
        words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
    });
    assert_eq!(
        (byte(&mem, MICBLOK + 0x16), byte(&mem, USER2 + 0x17C)),
        (0xFF, 0xDB)
    );
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| xkey(cpu, mem, 0x40));
    assert_eq!(
        (byte(&mem, MICBLOK + 0x16), byte(&mem, USER2 + 0x17C)),
        (0xE3, 0xDB)
    );
    // XKEYMODE alone: VMMNOSK (X'20').
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| xkey(cpu, mem, 0x80));
    assert_eq!(byte(&mem, USER2 + 0x17C), 0xFB);
    // VMSHR: VMMNOSK, but not with CPSEGPRT.
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        micro(cpu, mem);
        put(mem, USER2 + 0x5A, &[0x40]);
    });
    assert_eq!(byte(&mem, USER2 + 0x17C), 0xFB);
    let (_, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        xkey(cpu, mem, 0x01);
        put(mem, USER2 + 0x5A, &[0x40]);
    });
    assert_eq!(byte(&mem, USER2 + 0x17C), 0xDB);
    // Traced (X'45'): MICEVMA3's bits off all the same, CP's CR6.
    let (cpu, mem) = vmsp_dispatch(&DSP2, |cpu, mem| {
        micro(cpu, mem);
        put(mem, USER2 + 0x5E, &[0x04]);
    });
    assert_eq!(cpu.cr[6], 0x0200_0000);
    assert_eq!(read(&mem, MICBLOK + 0x15, 2), [0xEE, 0xE3]);
}

#[test]
fn the_vmsp_dsp2_keeps_a_mask_s_16_bits() {
    // R5's N with XRIGHT16 in CHKPENDG: a queued external interruption's
    // mask X'8000' is CR0's bit 16, not bit 0 as CE's LH has it.
    let vip = |cr0: u32| {
        let (_, mem) = vmsp_dispatch(&DSP2, |_, mem| {
            put(mem, 0x34A, &[0x40]);
            words(mem, USER2 + 0x17C, &[0x1F00_0000 | MICBLOK]);
            put(mem, MICBLOK + 8, &[0x7F]);
            words(mem, USER2 + 0x184, &[0x5B00]);
            words(mem, 0x5B00, &[0, 0]);
            put(mem, 0x5B0A, &0x8000u16.to_be_bytes());
            words(mem, USER2 + 0x0C, &[cr0]);
        });
        byte(&mem, MICBLOK + 8)
    };
    assert_eq!(vip(0x8000_0000), 0x7F);
    assert_eq!(vip(0x0000_8000), 0xFF);
}

#[test]
fn the_vmsp_dsp2_leaves_these_users_to_cp() {
    // A V=R machine logged on (AVMREAL, any), CP's SPMODE (R5's X'10'),
    // VMAIP, VMRFLRST, the STBYVR mode assist (VMSTBYPS with VMSVCACL
    // or VMP0REL), an invalid RUNPSW.
    let cases: [fn(&mut Cpu, &MainStorage); 7] = [
        |_, mem| words(mem, 0x3A0, &[USER]),
        |_, mem| put(mem, 0x34A, &[0x10]),
        |_, mem| words(mem, USER2 + 0x1FC, &[0x7000]),
        |_, mem| put(mem, USER2 + 0x63, &[0x04]),
        |_, mem| {
            put(mem, USER2 + 0x199, &[0x04]);
            put(mem, USER2 + 0x266, &[0x20]);
        },
        |_, mem| put(mem, USER2 + 0x199, &[0x06]),
        |_, mem| {
            put(mem, USER2 + 0x5D, &[0x08]);
            put(mem, USER2 + 0xA8, &[0x80, 0xE9, 0, 0, 0, 0x01, 0x23, 0x46]);
        },
    ];
    for setup in cases {
        vmsp_dispatch_declines(&DSP2, setup);
    }
    // CE's SPMODE bit, VMSTBYPS alone: the dispatch.
    for (at, v) in [(0x34A, 0x02), (USER2 + 0x199, 0x04)] {
        let (cpu, _) = vmsp_dispatch(&DSP2, |_, mem| put(mem, at, &[v]));
        assert_eq!(cpu.psw.address, 0x012346);
    }
}

#[test]
fn the_vmsp_freex_and_fretx_keep_tracsvcr() {
    // TRAC67: CP's FREE and FRET entries; TRACSVCR the next entry, as
    // TRACCURR.
    for (program, size, block) in [(&FREEX[..], 2, 0), (&FRETX_R5, 3, 0xE030)] {
        let (mut cpu, mem) = vmsp(program, |cpu, mem| {
            r5_fret(size, block)(cpu, mem);
            put(mem, 0x400, &[0x04]);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, CALLER);
        assert_eq!([word(&mem, 0x14), word(&mem, 0x7B8)], [TRACE + 16; 2]);
    }
}

// ---------------------------------------------------------------------
// The CP assist in runs of instructions
// ---------------------------------------------------------------------

/// Steps to the wait: how many.
fn steps_to_wait(cpu: &mut Cpu, mem: &MainStorage) -> u64 {
    let mut n = 0;
    loop {
        n += 1;
        match cpu.step(mem) {
            Step::Wait => return n,
            Step::Unimplemented(w) => panic!("{w}"),
            _ => assert!(n < 100_000, "no wait"),
        }
    }
}

/// Runs to the wait, of varying length (so that runs end anywhere) or
/// long: how many steps.
fn runs_to_wait(cpu: &mut Cpu, mem: &MainStorage, long: bool) -> u64 {
    let mut n = 0;
    loop {
        let (k, step) = cpu.run(mem, if long { 1_000_000 } else { 1 + n % 97 });
        n += k;
        match step {
            Step::Wait => return n,
            Step::Unimplemented(w) => panic!("{w}"),
            _ => assert!(n < 100_000, "no wait"),
        }
    }
}

/// CP with `program` and `setup`, an instruction a unit of the clock:
/// in steps and in runs to a wait, the same steps, registers, PSW, clock,
/// CPU timer and storage. The CPU and storage after the steps.
fn steps_and_runs(
    program: &[u8],
    setup: impl Fn(&mut Cpu, &MainStorage) + Copy,
) -> (Cpu, MainStorage) {
    let timed = move |cpu: &mut Cpu, mem: &MainStorage| {
        setup(cpu, mem);
        cpu.time_per_instruction = 1;
    };
    let (mut a, mem_a) = cp(program, true, timed);
    let steps = steps_to_wait(&mut a, &mem_a);
    for long in [false, true] {
        let (mut b, mem_b) = cp(program, true, timed);
        assert_eq!(runs_to_wait(&mut b, &mem_b, long), steps, "steps");
        assert_eq!(*a.gpr, *b.gpr, "registers");
        assert_eq!((a.psw, a.cr), (b.psw, b.cr), "PSW, control registers");
        assert_eq!(
            (a.tod.value, a.cpu_timer),
            (b.tod.value, b.cpu_timer),
            "clock, CPU timer"
        );
        assert!(
            read(&mem_a, 0, 64 * 1024) == read(&mem_b, 0, 64 * 1024),
            "storage"
        );
    }
    (a, mem_a)
}

#[test]
fn freex_and_fretx_in_a_loop_in_steps_and_runs() {
    // LA 0,2; LA 15,X'200'(12); BALR 14,15 (FREEX); LA 0,2;
    // LA 15,X'210'(12); BALR 14,15 (FRETX); BCT 8,0(12); LPSW X'20'(12).
    let program = [
        0x41, 0x00, 0x00, 0x02, 0x41, 0xF0, 0xC2, 0x00, 0x05, 0xEF, //
        0x41, 0x00, 0x00, 0x02, 0x41, 0xF0, 0xC2, 0x10, 0x05, 0xEF, //
        0x46, 0x80, 0xC0, 0x00, 0x82, 0x00, 0xC0, 0x20,
    ];
    let (cpu, mem) = steps_and_runs(&program, |cpu, mem| {
        storage(cpu, mem);
        put(mem, PROGRAM + 0x20, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]);
        put(mem, PROGRAM + 0x200, &FREEX);
        put(mem, PROGRAM + 0x210, &FRETX);
        cpu.gpr[8] = 1000;
        cpu.gpr[12] = PROGRAM;
    });
    // Each turn took the subpool's first block and gave it back; the
    // last FRETX returned to the BCT.
    assert_eq!(
        (cpu.gpr[1], word(&mem, SUBTABLE), word(&mem, 0xE000)),
        (0xE000, 0xE000, 0xE018)
    );
    assert_eq!((cpu.gpr[8], cpu.gpr[14] & 0x00FF_FFFF), (0, PROGRAM + 0x14));
}

#[test]
fn a_dispatch_ends_the_run_in_steps_and_runs() {
    // DSP2 dispatches USER2 with a CPU timer below zero and the CPU-timer
    // subclass on in CP's CR0 for machines (4K pages, 64K segments): the
    // interruption comes before the machine's first instruction, to the
    // external new PSW, a disabled wait. That instruction, LA 1,1 at
    // X'1346' (real X'B346'), can be fetched: a run that went on after the
    // dispatch would execute it first.
    let (cpu, mem) = steps_and_runs(&DSP2, |cpu, mem| {
        dispatching(cpu, mem);
        words(mem, 0x3D4, &[0x0080_0400]);
        put(mem, USER2 + 0x78, &0xFFFF_FF00_0000_0000u64.to_be_bytes());
        put(mem, USER2 + 0xAC, &[0xDA, 0x00, 0x13, 0x46]);
        put(mem, 0xB346, &[0x41, 0x10, 0x00, 0x01]);
        put(mem, 0x58, &[0x00, 0x0A, 0, 0, 0, 0, 0x22, 0x00]);
    });
    // The external old PSW: the machine's, at its first instruction; the
    // CPU-timer interruption code X'1005'; the machine's R1.
    assert_eq!(cpu.psw.address, 0x2200);
    assert_eq!(
        read(&mem, 0x18, 8),
        [0x07, 0xED, 0x1A, 0x00, 0x00, 0x00, 0x13, 0x46]
    );
    assert_eq!(read(&mem, 0x86, 2), [0x10, 0x05]);
    assert_eq!(cpu.gpr[1], 0x2000_0001);
}

// ---------------------------------------------------------------------
// The VM/SP line's CP generated for AP or MP (N32)
// ---------------------------------------------------------------------

/// The PSW, the registers and storage after one step of `program` with
/// `cp-assist-vmsp`, after `setup`.
fn vmsp_after(
    program: &[u8],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Step, u32, [u32; 16], Vec<u8>) {
    let (mut cpu, mem) = vmsp(program, setup);
    let step = cpu.step(&mem);
    (step, cpu.psw.address, *cpu.gpr, read(&mem, 0, 64 * 1024))
}

/// APSTAT1 (X'69A') of the PSA at `psa`.
fn apstat1(mem: &MainStorage, psa: u32, byte: u8) {
    put(mem, psa + 0x69A, &[byte]);
}

/// The PSA moved to X'F000' by the prefix: page 0 as `setup` left it
/// copied there.
fn prefixed(cpu: &mut Cpu, mem: &MainStorage) {
    let page = read(mem, 0, 4096);
    put(mem, 0xF000, &page);
    cpu.prefix = 0xF000;
}

/// With `cp-assist-vmsp`, `program` does what it does without the
/// facility: the same step, PSW, registers and storage.
fn vmsp_as_without(program: &[u8], setup: impl Fn(&mut Cpu, &MainStorage)) -> Step {
    let (mut with, mem_with) = vmsp(program, &setup);
    let (mut without, mem_without) = cp(program, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert!(
        read(&mem_with, 0, 64 * 1024) == read(&mem_without, 0, 64 * 1024),
        "storage differs"
    );
    step
}

#[test]
fn the_vmsp_assist_is_not_offered_to_a_cp_generated_for_ap_or_mp() {
    // STECPSVM with MPGEND (X'20') in the CPU's PSA: an operation
    // exception, as on a machine without ECPS, also with CR6 bit 6 off.
    // HPO 5's MP nucleus has X'FF' on CPU 0 and X'F7' on CPU 1, read
    // through the prefix.
    let cases: [Setup; 4] = [
        |cpu, mem| {
            cpu.gpr[3] = 0x4000;
            apstat1(mem, 0, 0x20);
        },
        |cpu, mem| {
            cpu.gpr[3] = 0x4000;
            cpu.cr[6] = 0;
            apstat1(mem, 0, 0x20);
        },
        |cpu, mem| {
            cpu.gpr[3] = 0x4000;
            apstat1(mem, 0, 0xFF);
        },
        |cpu, mem| {
            cpu.gpr[3] = 0x4000;
            prefixed(cpu, mem);
            apstat1(mem, 0xF000, 0xF7);
        },
    ];
    for setup in cases {
        assert_eq!(
            vmsp_as_without(&STECPSVM, setup),
            Step::ProgramInterruption(ProgramException::Operation)
        );
    }
    // Generated for one processor, it answers level 20: R5's and HPO 5's
    // UP nuclei have X'5B'; every bit but MPGEND, X'80' among them; and
    // MPGEND only at absolute X'69A' under a prefix.
    let cases: [Setup; 3] = [
        |_, mem| apstat1(mem, 0, 0x5B),
        |_, mem| apstat1(mem, 0, 0xDF),
        |cpu, mem| {
            prefixed(cpu, mem);
            apstat1(mem, 0, 0xFF);
        },
    ];
    for setup in cases {
        let (mut cpu, mem) = vmsp(&STECPSVM, |cpu, mem| {
            cpu.gpr[3] = 0x4000;
            setup(cpu, mem);
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(word(&mem, 0x4000), 20);
    }
    // The CP assist of VM/370 CE does not read the VM/SP line's PSA.
    let (_, mem, step) = once(&STECPSVM, |cpu, mem| {
        cpu.gpr[3] = 0x4000;
        apstat1(mem, 0, 0xFF);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(word(&mem, 0x4000), 20);
}

#[test]
fn a_cp_generated_for_ap_or_mp_does_the_assist_s_work_itself() {
    // An instruction of the assist that comes all the same: DSP0 and
    // FREEX as the tests above do them for a UP nucleus, done, and a
    // no-op, CP's own code, with MPGEND in the CPU's PSA.
    let cases: [(&[u8], Setup); 2] = [
        (&DSP0, dispatcher),
        (&FREEX, |cpu, mem| {
            r5_fret(2, 0)(cpu, mem);
            put(mem, 0x400, &[0x04]);
        }),
    ];
    for (program, setup) in cases {
        let op = program[1];
        let off = vmsp_after(program, |cpu, mem| {
            setup(cpu, mem);
            cpu.cr[6] = 0;
        });
        assert_eq!(
            (&off.0, off.1),
            (&Step::Executed, PROGRAM + 6),
            "E6{op:02X}"
        );
        let done = vmsp_after(program, setup);
        assert!(done != off, "E6{op:02X} not done");
        // Every bit but MPGEND: done.
        let up = vmsp_after(program, |cpu, mem| {
            setup(cpu, mem);
            apstat1(mem, 0, 0xDF);
        });
        assert!(up.1 == done.1 && up.2 == done.2, "E6{op:02X}");
        // MPGEND alone: nothing done; also through the prefix (CPU 1's
        // X'F7'), and not where MPGEND is only at absolute X'69A'.
        vmsp_declines(program, |cpu, mem| {
            setup(cpu, mem);
            apstat1(mem, 0, 0x20);
        });
        vmsp_declines(program, |cpu, mem| {
            setup(cpu, mem);
            prefixed(cpu, mem);
            apstat1(mem, 0xF000, 0xF7);
        });
        let elsewhere = vmsp_after(program, |cpu, mem| {
            setup(cpu, mem);
            prefixed(cpu, mem);
            apstat1(mem, 0, 0xFF);
        });
        assert!(elsewhere.1 == done.1 && elsewhere.2 == done.2, "E6{op:02X}");
    }
    // LINK and RETURN: the SVC interruption, as without the assist.
    vmsp_passes_on(&LINK, |cpu, mem| {
        caller(cpu);
        apstat1(mem, 0, 0x20);
    });
    vmsp_passes_on(&RETURN, |cpu, mem| {
        callee(cpu, mem);
        apstat1(mem, 0, 0x20);
    });
}

// ---------------------------------------------------------------------
// Address compare (D218)
// ---------------------------------------------------------------------

/// Sets a compare of `reference` at each real address of `at`, whose
/// matches are traced.
fn compares(cpu: &Cpu, at: &[(Reference, u32)]) {
    for &(reference, address) in at {
        let compare = Compare {
            reference,
            address,
            space: Space::Real,
            action: Action::Trace,
            cpu: None,
        };
        cpu.config.set_compare(compare).unwrap();
    }
}

/// The trace: each entry's compare, reference and instruction address.
fn trace(cpu: &Cpu) -> Vec<(usize, Referenced, Option<u32>)> {
    cpu.config
        .trace(None)
        .iter()
        .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
        .collect()
}

#[test]
fn the_cp_assist_s_references_are_compared() {
    // LINK: ASVCLIST and the first free save area fetched, SVCLIST's
    // word fetched and then stored; implicit references of the SVC at
    // X'1000' (N123 (17)).
    let (cpu, _, step) = once(&LINK, |cpu, _| {
        caller(cpu);
        compares(
            cpu,
            &[
                (Reference::Fetch, 0x3E7),
                (Reference::Any, SVCLIST + 3),
                (Reference::Fetch, SAVE1 + 3),
            ],
        );
    });
    assert_eq!(step, Step::Executed);
    let (fetch, store) = (Referenced::ImplicitFetch, Referenced::ImplicitStore);
    let at = Some(PROGRAM);
    assert_eq!(
        trace(&cpu),
        [
            (1, fetch, at),
            (2, fetch, at),
            (3, fetch, at),
            (2, store, at),
        ]
    );
    // The VM/SP line's looks at APSTAT1 for MPGEND first.
    let (mut cpu, mem) = vmsp(&LINK, |cpu, _| {
        caller(cpu);
        compares(cpu, &[(Reference::Fetch, 0x69A)]);
    });
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(trace(&cpu)[0], (1, fetch, Some(PROGRAM)));
}
