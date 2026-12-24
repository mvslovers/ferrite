//! The virtual-machine assist (GA22-7074-0): IPK, ISK, LPSW, LRA, RRB,
//! SPKA, SSK, SSM, STCTL, STNSM, STOSM, SVC and the shadow-table
//! validation.
//!
//! The control blocks are laid out as VM/370's CP has them: MICBLOK at
//! the real address in CR6 bits 8-28 with MICRSEG, MICCREG and MICVPSW;
//! the virtual control registers at MICCREG; the virtual PSW (VMPSW) at
//! MICVPSW; the virtual machine's real page 0 through MICRSEG's segment
//! and page tables, with CP's swap table at the address in the word
//! before the page table (PAGSWP), 8 bytes per page.

use ferrite_arch_s370::compare::{Action, Compare, Reference, Referenced, Space};
use ferrite_arch_s370::{
    Cpu, HostClock, ProgramException, Psw, RateControl, Reset, RunState, S370_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const PROGRAM: u32 = 0x1000;
const MICBLOK: u32 = 0x3000;
const ECBLOK: u32 = 0x3100;
const VMPSW: u32 = 0x3200;
/// The virtual machine's real segment table (MICRSEG) and page table.
const SEGMENTS: u32 = 0x4000;
const PAGES: u32 = 0x4100;
/// An operand of the virtual machine.
const OPERAND: u32 = 0x0800;
/// The virtual machine's real page 0, at this real address, and page 1;
/// pages 2-15 are not in real storage.
const PAGE0: u32 = 0x8000;
const PAGE1: u32 = 0x9000;
/// CP's swap table of segment 0.
const SWAP: u32 = 0x4800;
/// CR6: the assist on, MICBLOK.
const CR6: u32 = 0x8000_0000 | MICBLOK;
/// CR6 bits 1, 3 and 4: the virtual problem state, a System/360 machine,
/// no SVC assist.
const CR6_PROBLEM: u32 = 0x4000_0000;
const CR6_S360: u32 = 0x1000_0000;
const CR6_NO_SVC: u32 = 0x0800_0000;
/// MICVPSW bit 0: an interruption is pending.
const MICPEND: u32 = 0x8000_0000;
/// The real PSW key while the virtual machine runs.
const KEY: u8 = 3;

/// Virtual PSW halfwords 0: the BC mode, the EC mode with DAT off and
/// with DAT on; all with key 5 in the supervisor state.
const BC: [u8; 2] = [0xFF, 0x50];
const EC: [u8; 2] = [0x03, 0x58];
const EC_DAT: [u8; 2] = [0x07, 0x58];

fn vm_assist() -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == "vm-assist")
        .unwrap()
        .index
}

/// The virtual control register `r`.
fn vcr(r: u32) -> u32 {
    (r << 28) | 0x0012_3400 | r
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

/// The machine with `program` at X'1000' and the virtual PSW `vmpsw`:
/// the real PSW in the EC mode and the problem state with key 3, DAT
/// off, cc 2; CR6 with the assist on; the assist installed unless
/// `installed` is false. `setup` changes the CPU or storage first.
fn machine(
    program: &[u8],
    vmpsw: [u8; 2],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    machine_of(64 * 1024, program, vmpsw, installed, setup)
}

/// [`machine`] with `size` bytes of storage, the keys of the first 64K
/// set.
fn machine_of(
    size: u64,
    program: &[u8],
    vmpsw: [u8; 2],
    installed: bool,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(size);
    for block in (0..64 * 1024).step_by(2048) {
        mem.set_key(block, StorageKey::from_byte(KEY << 4)).unwrap();
    }
    put(&mem, PROGRAM, program);
    put(&mem, 0x68, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00]);
    put(&mem, 0x60, &[0x00, 0x0A, 0, 0, 0, 0, 0x21, 0x00]);
    // MICBLOK: MICRSEG (4K pages, 64K segments, one group of entries),
    // MICCREG, MICVPSW; MICWORK and the rest X'EE'.
    put(&mem, MICBLOK, &[0xEE; 0x18]);
    for (i, w) in [SEGMENTS, ECBLOK, VMPSW].iter().enumerate() {
        put(&mem, MICBLOK + 4 * i as u32, &w.to_be_bytes());
    }
    for r in 0..16 {
        put(&mem, ECBLOK + 4 * r, &vcr(r).to_be_bytes());
    }
    put(
        &mem,
        VMPSW,
        &[vmpsw[0], vmpsw[1], 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
    );
    // Segment 0 with 16 pages; the machine's page 0 at X'8000', page 1
    // at X'9000', the others invalid; the swap table at X'4800'.
    put(&mem, SEGMENTS, &(0xF000_0000 | PAGES).to_be_bytes());
    put(&mem, PAGES - 4, &SWAP.to_be_bytes());
    for p in 0..16u32 {
        let pte = match p {
            0 => (PAGE0 >> 8) as u16,
            1 => (PAGE1 >> 8) as u16,
            _ => 0x0008,
        };
        put(&mem, PAGES + 2 * p, &pte.to_be_bytes());
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    if installed {
        cpu.facilities.insert(vm_assist());
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[6] = CR6;
    setup(&mut cpu, &mem);
    (cpu, mem)
}

/// Steps the machine once.
fn once(
    program: &[u8],
    vmpsw: [u8; 2],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine(program, vmpsw, true, setup);
    let step = cpu.step(&mem);
    (cpu, mem, step)
}

/// The assist passes the instruction on: the step is that of the same
/// machine without the assist, a program interruption for the
/// privileged-operation exception, or the SVC interruption, and leaves
/// the registers and storage as that does.
fn passes_on(program: &[u8], vmpsw: [u8; 2], setup: impl Fn(&mut Cpu, &MainStorage)) {
    let (mut with, mem_with) = machine(program, vmpsw, true, &setup);
    let (mut without, mem_without) = machine(program, vmpsw, false, &setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert!(
        matches!(
            step,
            Step::ProgramInterruption(ProgramException::PrivilegedOperation)
                | Step::SupervisorCall(_)
        ),
        "{step:?}"
    );
    assert_eq!(with.psw, without.psw);
    assert_eq!(with.gpr, without.gpr);
    assert_eq!(with.cr, without.cr);
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

/// The virtual PSW's halfword 0, and that the rest of VMPSW is untouched.
fn vmpsw(mem: &MainStorage) -> [u8; 2] {
    let b = read(mem, VMPSW, 8);
    assert_eq!(b[2..], [0xEE; 6], "VMPSW bytes 2-7");
    [b[0], b[1]]
}

// ---------------------------------------------------------------------
// When the assist acts
// ---------------------------------------------------------------------

/// SSM OPERAND.
const SSM: [u8; 4] = [0x80, 0x00, 0x08, 0x00];

#[test]
fn ssm_sets_the_virtual_system_mask() {
    let (cpu, mem, step) = once(&SSM, BC, |_, mem| put(mem, OPERAND, &[0x0F]));
    assert_eq!(step, Step::Executed);
    assert_eq!(vmpsw(&mem), [0x0F, 0x50]);
    // The real PSW: the next instruction, nothing else changed.
    assert_eq!(
        cpu.psw,
        Psw::from_bytes([0x00, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x04]).with_ilc(2)
    );
}

trait WithIlc {
    fn with_ilc(self, ilc: u8) -> Self;
}

impl WithIlc for Psw {
    fn with_ilc(mut self, ilc: u8) -> Self {
        self.ilc = ilc;
        self
    }
}

#[test]
fn nothing_without_the_facility() {
    let (mut cpu, mem) = machine(&SSM, BC, false, |_, mem| put(mem, OPERAND, &[0x0F]));
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
    assert_eq!(vmpsw(&mem), BC);
}

#[test]
fn nothing_with_cr6_bit_0_off() {
    passes_on(&SSM, BC, |cpu, mem| {
        cpu.cr[6] &= !0x8000_0000;
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn nothing_with_the_real_per_mask_on() {
    // PER on with no event ranges that match (CR9 bits 0-3 zero).
    passes_on(&SSM, BC, |cpu, mem| {
        cpu.psw.system_mask = 0x40;
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn nothing_in_the_real_bc_mode() {
    passes_on(&SSM, BC, |cpu, mem| {
        cpu.psw = Psw::from_bytes([0x00, KEY << 4 | 0x01, 0, 0, 0x20, 0, 0x10, 0x00]);
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn the_real_supervisor_state_executes_the_instruction() {
    let (cpu, mem, step) = once(&SSM, BC, |cpu, mem| {
        cpu.psw.problem = false;
        put(mem, OPERAND, &[0x03]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.system_mask, vmpsw(&mem)), (0x03, BC));
}

#[test]
fn the_target_of_execute_is_passed_on() {
    // EX 0,X'F00' with SSM at X'F00'.
    passes_on(&[0x44, 0x00, 0x0F, 0x00], BC, |_, mem| {
        put(mem, 0xF00, &SSM);
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn cp_s_probe_finds_the_assist() {
    // As VM/370 R6's DMKCPI tries the assist: MICBLOK at X'208' with
    // MICCREG X'340' (RUNCR0, CP's CR0, X'81800CC0' in VM/370 CE) and
    // MICVPSW zero, so that the virtual PSW is the restart new PSW at
    // real 0 (X'000C0000', EC mode, the system mask zero); CR6
    // X'88000208' (no SVC assist); the real PSW X'040D0000' (DAT on, key
    // 0, the problem state); `SSM *+1`, which loads its own second byte,
    // X'00', then SVC 30.
    let probe = |installed: bool| {
        let (mut cpu, mem) = machine(
            &[0x80, 0x00, 0xC0, 0x01, 0x0A, 0x1E],
            BC,
            installed,
            |cpu, mem| {
                put(mem, 0x208, &[0, 0, 0x60, 0, 0, 0, 0x03, 0x40, 0, 0, 0, 0]);
                put(mem, 0x214, &0x240u32.to_be_bytes());
                put(mem, 0x340, &0x8180_0CC0u32.to_be_bytes());
                put(mem, 0, &[0x00, 0x0C, 0, 0, 0, 0, 0x30, 0x00]);
                // RUNCR0 and RUNCR1: 4K pages and 64K segments, segment 0
                // to real 0-64K.
                cpu.cr[0] = 0x8180_0CC0;
                cpu.cr[1] = 0x0000_6000;
                put(mem, 0x6000, &0xF000_6100u32.to_be_bytes());
                for p in 0..16u32 {
                    put(mem, 0x6100 + 2 * p, &((p << 4) as u16).to_be_bytes());
                }
                cpu.psw = Psw::from_bytes([0x04, 0x0D, 0x00, 0x00, 0, 0, 0x10, 0x00]);
                cpu.gpr[12] = PROGRAM;
                cpu.cr[6] = 0x8800_0208;
            },
        );
        let first = cpu.step(&mem);
        (first, cpu.step(&mem), read(&mem, 0, 2))
    };
    // With the assist: SSM done, the virtual system mask stays zero; then
    // the SVC interruption into CP.
    assert_eq!(
        probe(true),
        (Step::Executed, Step::SupervisorCall(30), vec![0x00, 0x0C])
    );
    // Without: the privileged-operation exception.
    assert_eq!(
        probe(false).0,
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
}

#[test]
fn a_run_takes_the_assist_too() {
    // SSM, then LR 1,1 and a wait (SVC with no SVC assist).
    let (mut cpu, mem) = machine(
        &[0x80, 0x00, 0x08, 0x00, 0x18, 0x11, 0x0A, 0x01],
        BC,
        true,
        |cpu, mem| {
            cpu.cr[6] |= CR6_NO_SVC;
            put(mem, OPERAND, &[0x0F]);
        },
    );
    assert_eq!(cpu.run(&mem, 100), (3, Step::SupervisorCall(1)));
    assert_eq!(vmpsw(&mem), [0x0F, 0x50]);
}

// ---------------------------------------------------------------------
// SSM
// ---------------------------------------------------------------------

#[test]
fn ssm_in_the_virtual_problem_state_is_passed_on() {
    passes_on(&SSM, BC, |cpu, mem| {
        cpu.cr[6] |= CR6_PROBLEM;
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn ssm_suppressed_by_the_virtual_cr0_is_passed_on() {
    passes_on(&SSM, BC, |_, mem| {
        put(mem, ECBLOK, &0x4000_0000u32.to_be_bytes());
        put(mem, OPERAND, &[0x0F]);
    });
}

#[test]
fn ssm_enabling_with_an_interruption_pending_is_passed_on() {
    let pending = |mem: &MainStorage| put(mem, MICBLOK + 8, &(MICPEND | VMPSW).to_be_bytes());
    passes_on(&SSM, [0x0E, 0x50], |_, mem| {
        pending(mem);
        put(mem, OPERAND, &[0x0F]);
    });
    // Disabling is assisted all the same.
    let (_, mem, step) = once(&SSM, [0x0E, 0x50], |_, mem| {
        pending(mem);
        put(mem, OPERAND, &[0x0C]);
    });
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x0C, 0x50]));
    // In the EC mode only the I/O and external masks count.
    let (_, mem, step) = once(&SSM, [0x00, 0x58], |_, mem| {
        pending(mem);
        put(mem, OPERAND, &[0x00]);
    });
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x00, 0x58]));
    for mask in [0x01, 0x02] {
        passes_on(&SSM, [0x00, 0x58], |_, mem| {
            pending(mem);
            put(mem, OPERAND, &[mask]);
        });
    }
}

#[test]
fn ssm_in_the_ec_mode() {
    // I/O and external masks: assisted.
    let (_, mem, step) = once(&SSM, EC_DAT, |_, mem| put(mem, OPERAND, &[0x04]));
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x04, 0x58]));
    // DAT or PER changed, or a bit that must be zero: passed on.
    for (vmpsw, mask) in [
        (EC_DAT, 0x03),
        (EC, 0x07),
        (EC, 0x43),
        (EC, 0x83),
        (EC, 0x13),
    ] {
        passes_on(&SSM, vmpsw, |_, mem| put(mem, OPERAND, &[mask]));
    }
}

#[test]
fn ssm_s_operand_exception_ends_it() {
    // The operand beyond storage: the addressing exception, not passed on.
    let (_, mem, step) = once(&[0x80, 0x00, 0x10, 0x00], BC, |cpu, _| {
        cpu.gpr[1] = 0x10_0000
    });
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Addressing)
    );
    assert_eq!(vmpsw(&mem), BC);
    // The interruption code with the ILC of SSM; the old PSW after it
    // (the addressing exception suppresses).
    assert_eq!(read(&mem, 0x8C, 4), [0, 4, 0, 5]);
    assert_eq!(read(&mem, 0x2D, 3), [0x00, 0x10, 0x04]);
}

// ---------------------------------------------------------------------
// STNSM, STOSM
// ---------------------------------------------------------------------

/// STNSM and STOSM OPERAND,I2.
fn stnsm(i2: u8) -> [u8; 4] {
    [0xAC, i2, 0x08, 0x00]
}

fn stosm(i2: u8) -> [u8; 4] {
    [0xAD, i2, 0x08, 0x00]
}

#[test]
fn stnsm_and_stosm_store_then_change_the_virtual_mask() {
    let (_, mem, step) = once(&stnsm(0xF0), [0xAA, 0x50], |_, _| {});
    assert_eq!(
        (step, read(&mem, OPERAND, 1), vmpsw(&mem)),
        (Step::Executed, vec![0xAA], [0xA0, 0x50])
    );
    let (_, mem, step) = once(&stosm(0x05), [0xAA, 0x50], |_, _| {});
    assert_eq!(
        (step, read(&mem, OPERAND, 1), vmpsw(&mem)),
        (Step::Executed, vec![0xAA], [0xAF, 0x50])
    );
    // In the EC mode: STNSM of the I/O and external masks, STOSM of them.
    let (_, mem, step) = once(&stnsm(0xFC), EC_DAT, |_, _| {});
    assert_eq!(
        (step, read(&mem, OPERAND, 1), vmpsw(&mem)),
        (Step::Executed, vec![0x07], [0x04, 0x58])
    );
    let (_, mem, step) = once(&stosm(0x03), [0x04, 0x58], |_, _| {});
    assert_eq!(
        (step, read(&mem, OPERAND, 1), vmpsw(&mem)),
        (Step::Executed, vec![0x04], [0x07, 0x58])
    );
}

#[test]
fn stnsm_turning_dat_or_per_off_is_passed_on() {
    passes_on(&stnsm(0xFB), EC_DAT, |_, _| {});
    passes_on(&stnsm(0xBF), [0x43, 0x58], |_, _| {});
    // In the BC mode these are channel masks.
    let (_, mem, step) = once(&stnsm(0xBB), BC, |_, _| {});
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0xBB, 0x50]));
}

#[test]
fn stosm_turning_on_bits_0_to_5_in_the_ec_mode_is_passed_on() {
    for bit in [0x80, 0x40, 0x20, 0x10, 0x08, 0x04] {
        passes_on(&stosm(bit), [0x00, 0x58], |_, _| {});
    }
}

#[test]
fn stosm_enabling_with_an_interruption_pending_is_passed_on() {
    let pending = |mem: &MainStorage| put(mem, MICBLOK + 8, &(MICPEND | VMPSW).to_be_bytes());
    passes_on(&stosm(0x01), [0x00, 0x58], |_, mem| pending(mem));
    passes_on(&stosm(0x80), [0x00, 0x50], |_, mem| pending(mem));
    // A bit already on: nothing is enabled.
    let (_, mem, step) = once(&stosm(0x80), [0x80, 0x50], |_, mem| pending(mem));
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x80, 0x50]));
    // STNSM enables nothing.
    let (_, mem, step) = once(&stnsm(0x0F), [0xFF, 0x50], |_, mem| pending(mem));
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x0F, 0x50]));
}

#[test]
fn stnsm_and_stosm_need_the_supervisor_state_of_a_system_370_machine() {
    passes_on(&stnsm(0xF0), BC, |cpu, _| cpu.cr[6] |= CR6_PROBLEM);
    passes_on(&stosm(0x0F), BC, |cpu, _| cpu.cr[6] |= CR6_S360);
}

#[test]
fn stnsm_s_protected_operand_ends_it() {
    // The operand's block with another key: the protection exception
    // with the real PSW key; the virtual mask unchanged.
    let (_, mem, step) = once(&stnsm(0xF0), BC, |_, mem| {
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x70))
            .unwrap();
    });
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert_eq!(vmpsw(&mem), BC);
}

// ---------------------------------------------------------------------
// LPSW
// ---------------------------------------------------------------------

/// LPSW OPERAND.
const LPSW: [u8; 4] = [0x82, 0x00, 0x08, 0x00];

#[test]
fn lpsw_loads_the_virtual_psw() {
    // BC to BC: key 9, problem state, cc 1, program mask 6, X'123456'.
    let (cpu, mem, step) = once(&LPSW, BC, |_, mem| {
        put(
            mem,
            OPERAND,
            &[0xF0, 0x91, 0xAB, 0xCD, 0x56, 0x12, 0x34, 0x56],
        );
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(vmpsw(&mem), [0xF0, 0x91]);
    assert_eq!(
        (
            cpu.psw.key,
            cpu.psw.cc,
            cpu.psw.program_mask,
            cpu.psw.address
        ),
        (9, 1, 6, 0x12_3456)
    );
    // The real PSW stays in the EC mode, problem state, its mask.
    assert!(cpu.psw.ec && cpu.psw.problem && cpu.psw.system_mask == 0);
    assert_eq!(cpu.cr[6], CR6 | CR6_PROBLEM);
    // EC to EC: the supervisor state, CR6 bit 1 off again.
    let (cpu, mem, step) = once(&LPSW, EC, |cpu, mem| {
        cpu.cr[6] |= 0x0400_0000;
        put(mem, OPERAND, &[0x02, 0x28, 0x2A, 0x00, 0, 0x00, 0x20, 0x00]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(vmpsw(&mem), [0x02, 0x28]);
    assert_eq!(
        (
            cpu.psw.key,
            cpu.psw.cc,
            cpu.psw.program_mask,
            cpu.psw.address
        ),
        (2, 2, 0xA, 0x2000)
    );
    assert_eq!(cpu.cr[6], CR6 | 0x0400_0000);
}

#[test]
fn lpsw_passes_on_what_it_does_not_load() {
    let new = |psw: [u8; 8]| move |_: &mut Cpu, mem: &MainStorage| put(mem, OPERAND, &psw);
    // A wait state.
    passes_on(&LPSW, BC, new([0xFF, 0x52, 0, 0, 0, 0, 0x20, 0]));
    // A change of mode.
    passes_on(&LPSW, BC, new([0x03, 0x58, 0, 0, 0, 0, 0x20, 0]));
    passes_on(&LPSW, EC, new([0x03, 0x50, 0, 0, 0, 0, 0x20, 0]));
    // In the EC mode: DAT changed; PER on; a bit that must be zero.
    passes_on(&LPSW, EC, new([0x07, 0x58, 0, 0, 0, 0, 0x20, 0]));
    for psw in [
        [0x43, 0x58, 0, 0, 0, 0, 0x20, 0],
        [0x83, 0x58, 0, 0, 0, 0, 0x20, 0],
        [0x0B, 0x58, 0, 0, 0, 0, 0x20, 0],
        [0x03, 0x58, 0x80, 0, 0, 0, 0x20, 0],
        [0x03, 0x58, 0x40, 0, 0, 0, 0x20, 0],
        [0x03, 0x58, 0, 0x01, 0, 0, 0x20, 0],
        [0x03, 0x58, 0, 0, 0x80, 0, 0x20, 0],
    ] {
        passes_on(&LPSW, EC, new(psw));
    }
    // The current virtual PSW with PER on.
    passes_on(&LPSW, [0x43, 0x58], new([0x03, 0x58, 0, 0, 0, 0, 0x20, 0]));
    // Not on a doubleword.
    passes_on(
        &[0x82, 0x00, 0x08, 0x04],
        BC,
        new([0xFF, 0x50, 0, 0, 0, 0, 0x20, 0]),
    );
    // In the virtual problem state.
    passes_on(&LPSW, BC, |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.cr[6] |= CR6_PROBLEM;
        put(mem, OPERAND, &[0xFF, 0x50, 0, 0, 0, 0, 0x20, 0]);
    });
}

#[test]
fn lpsw_enabling_with_an_interruption_pending_is_passed_on() {
    let pending = |psw: [u8; 8]| {
        move |_: &mut Cpu, mem: &MainStorage| {
            put(mem, MICBLOK + 8, &(MICPEND | VMPSW).to_be_bytes());
            put(mem, OPERAND, &psw);
        }
    };
    passes_on(
        &LPSW,
        [0xFE, 0x50],
        pending([0xFF, 0x50, 0, 0, 0, 0, 0x20, 0]),
    );
    passes_on(
        &LPSW,
        [0x02, 0x58],
        pending([0x03, 0x58, 0, 0, 0, 0, 0x20, 0]),
    );
    // Masks that stay as they are, or go off.
    let (_, mem, step) = once(
        &LPSW,
        [0x03, 0x58],
        pending([0x01, 0x18, 0, 0, 0, 0, 0x20, 0]),
    );
    assert_eq!((step, vmpsw(&mem)), (Step::Executed, [0x01, 0x18]));
}

#[test]
fn lpsw_s_operand_exception_ends_it() {
    let (cpu, mem, step) = once(&LPSW, BC, |_, mem| {
        mem.set_key(u64::from(OPERAND), StorageKey::from_byte(0x78))
            .unwrap();
        put(mem, OPERAND, &[0xFF, 0x50, 0, 0, 0, 0, 0x20, 0]);
    });
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert_eq!((vmpsw(&mem), cpu.cr[6]), (BC, CR6));
}

// ---------------------------------------------------------------------
// STCTL, IPK, SPKA
// ---------------------------------------------------------------------

#[test]
fn stctl_stores_the_virtual_control_registers() {
    // STCTL 14,1,OPERAND: CRs 14, 15, 0 and 1.
    let (_, mem, step) = once(&[0xB6, 0xE1, 0x08, 0x00], EC, |_, _| {});
    assert_eq!(step, Step::Executed);
    let stored: Vec<u32> = (0..4).map(|i| word(&mem, OPERAND + 4 * i)).collect();
    assert_eq!(stored, [vcr(14), vcr(15), vcr(0), vcr(1)]);
    assert_eq!(word(&mem, OPERAND + 16), 0);
    // One register.
    let (_, mem, _) = once(&[0xB6, 0x66, 0x08, 0x00], EC, |_, _| {});
    assert_eq!((word(&mem, OPERAND), word(&mem, OPERAND + 4)), (vcr(6), 0));
}

#[test]
fn stctl_passes_on_an_operand_not_on_a_word() {
    passes_on(&[0xB6, 0x00, 0x08, 0x02], EC, |_, _| {});
    passes_on(&[0xB6, 0x00, 0x08, 0x00], EC, |cpu, _| {
        cpu.cr[6] |= CR6_S360
    });
}

#[test]
fn ipk_inserts_the_virtual_key() {
    let (cpu, _, step) = once(&[0xB2, 0x0B, 0x00, 0x00], [0x00, 0xA8], |cpu, _| {
        cpu.gpr[2] = 0x1234_56FF
    });
    assert_eq!((step, cpu.gpr[2]), (Step::Executed, 0x1234_56A0));
    passes_on(&[0xB2, 0x0B, 0x00, 0x00], BC, |cpu, _| {
        cpu.cr[6] |= CR6_PROBLEM
    });
}

#[test]
fn spka_sets_the_virtual_and_the_real_key() {
    // SPKA X'90'(0), with the PSW-key mask allowing no key.
    let (cpu, mem, step) = once(&[0xB2, 0x0A, 0x00, 0x90], [0xFF, 0x5A], |cpu, _| {
        cpu.cr[3] = 0
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.key, vmpsw(&mem)), (9, [0xFF, 0x9A]));
    passes_on(&[0xB2, 0x0A, 0x00, 0x90], BC, |cpu, _| {
        cpu.cr[3] = 0;
        cpu.cr[6] |= CR6_S360;
    });
}

// ---------------------------------------------------------------------
// SVC
// ---------------------------------------------------------------------

/// SVC 202.
const SVC: [u8; 2] = [0x0A, 0xCA];

#[test]
fn svc_interrupts_the_virtual_machine() {
    // BC: the old PSW with the code, the ILC, the real cc and address.
    let (cpu, mem, step) = once(&SVC, [0xFE, 0x50], |cpu, mem| {
        cpu.psw.program_mask = 0x3;
        put(mem, PAGE0 + 0x60, &[0x00, 0x40, 0, 0, 0, 0x00, 0x30, 0x00]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        read(&mem, PAGE0 + 0x20, 8),
        [0xFE, 0x50, 0x00, 0xCA, 0x63, 0x00, 0x10, 0x02]
    );
    assert_eq!(vmpsw(&mem), [0x00, 0x40]);
    assert_eq!((cpu.psw.key, cpu.psw.cc, cpu.psw.address), (4, 0, 0x3000));
    // EC: the old PSW is VMPSW with the real cc, program mask and
    // address (bit 16 and bits 24-39 VMPSW's); the code at X'88'; the
    // new PSW in the problem state.
    let (cpu, mem, step) = once(&SVC, EC, |_, mem| {
        put(mem, VMPSW + 2, &[0x80, 0x01, 0x02, 0x12, 0x34, 0x56]);
        put(
            mem,
            PAGE0 + 0x60,
            &[0x03, 0x19, 0x10, 0, 0, 0x00, 0x30, 0x00],
        );
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        read(&mem, PAGE0 + 0x20, 8),
        [0x03, 0x58, 0xA0, 0x01, 0x02, 0x00, 0x10, 0x02]
    );
    assert_eq!(read(&mem, PAGE0 + 0x88, 4), [0, 2, 0, 0xCA]);
    assert_eq!(
        read(&mem, VMPSW, 8),
        [0x03, 0x19, 0x80, 0x01, 0x02, 0x12, 0x34, 0x56]
    );
    assert_eq!(
        (cpu.psw.key, cpu.psw.cc, cpu.psw.address, cpu.cr[6]),
        (1, 1, 0x3000, CR6 | CR6_PROBLEM)
    );
}

#[test]
fn svc_passes_on_what_it_does_not_reflect() {
    let new = |psw: [u8; 8]| move |_: &mut Cpu, mem: &MainStorage| put(mem, PAGE0 + 0x60, &psw);
    // No SVC assist; SVC 76; the virtual PER mask on; a wait state; a
    // change of mode; a pending interruption enabled.
    passes_on(&SVC, BC, |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.cr[6] |= CR6_NO_SVC;
        put(mem, PAGE0 + 0x60, &[0, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
    passes_on(&[0x0A, 76], BC, new([0, 0x40, 0, 0, 0, 0, 0x30, 0]));
    passes_on(&SVC, [0x43, 0x58], new([0x03, 0x48, 0, 0, 0, 0, 0x30, 0]));
    passes_on(&SVC, BC, new([0, 0x42, 0, 0, 0, 0, 0x30, 0]));
    passes_on(&SVC, BC, new([0, 0x48, 0, 0, 0, 0, 0x30, 0]));
    passes_on(&SVC, [0x00, 0x50], |_: &mut Cpu, mem: &MainStorage| {
        put(mem, MICBLOK + 8, &(MICPEND | VMPSW).to_be_bytes());
        put(mem, PAGE0 + 0x60, &[0x01, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
    // The machine's page 0 not available: its page-table entry invalid,
    // its segment-table entry invalid.
    passes_on(&SVC, BC, |_: &mut Cpu, mem: &MainStorage| {
        put(mem, PAGES, &((PAGE0 >> 8) as u16 | 0x8).to_be_bytes());
    });
    passes_on(&SVC, BC, |_: &mut Cpu, mem: &MainStorage| {
        put(mem, SEGMENTS, &(0xF000_0001 | PAGES).to_be_bytes());
    });
    // SVC as the target of EXECUTE.
    passes_on(
        &[0x44, 0x00, 0x0F, 0x00],
        BC,
        |_: &mut Cpu, mem: &MainStorage| {
            put(mem, 0xF00, &SVC);
            put(mem, PAGE0 + 0x60, &[0, 0x40, 0, 0, 0, 0, 0x30, 0]);
        },
    );
}

#[test]
fn svc_in_the_real_supervisor_state_is_cp_s() {
    passes_on(&SVC, BC, |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.psw.problem = false;
        put(mem, PAGE0 + 0x60, &[0, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
}

#[test]
fn svc_through_an_ste_with_the_common_segment_bit_is_passed_on() {
    passes_on(&SVC, BC, |_: &mut Cpu, mem: &MainStorage| {
        put(mem, SEGMENTS, &(0xF000_0002 | PAGES).to_be_bytes());
        put(mem, PAGE0 + 0x60, &[0, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
}

#[test]
fn svc_reflects_in_the_virtual_problem_state_too() {
    let (cpu, mem, step) = once(&SVC, [0xFF, 0x51], |cpu, mem| {
        cpu.cr[6] |= CR6_PROBLEM;
        put(mem, PAGE0 + 0x60, &[0x00, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, PAGE0 + 0x20, 2), [0xFF, 0x51]);
    assert_eq!(cpu.cr[6], CR6);
}

#[test]
fn svc_through_2k_pages() {
    // MICRSEG bit 30: 2K pages; page 0 at X'8800'.
    let (_, mem, step) = once(&SVC, BC, |_, mem| {
        put(mem, MICBLOK, &(SEGMENTS | 2).to_be_bytes());
        put(mem, PAGES, &((0x8800u32 >> 8) as u16).to_be_bytes());
        put(mem, 0x8800 + 0x60, &[0x00, 0x40, 0, 0, 0, 0, 0x30, 0]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(read(&mem, 0x8800 + 0x20, 4), [0xFF, 0x50, 0x00, 0xCA]);
}

// ---------------------------------------------------------------------
// ISK, SSK, RRB
// ---------------------------------------------------------------------

/// ISK 2,3 and SSK 2,3.
const ISK: [u8; 2] = [0x09, 0x23];
const SSK: [u8; 2] = [0x08, 0x23];

/// Page `page`'s swap-table entry: the flags, the virtual page, the
/// virtual keys of the low and the high half.
fn swap_entry(mem: &MainStorage, page: u32, entry: [u8; 4]) {
    put(mem, SWAP + 8 * page, &entry);
}

fn real_key(mem: &MainStorage, real: u32) -> u8 {
    mem.key(u64::from(real)).unwrap().to_byte()
}

fn set_real_key(mem: &MainStorage, real: u32, key: u8) {
    mem.set_key(u64::from(real), StorageKey::from_byte(key))
        .unwrap();
}

#[test]
fn isk_inserts_the_virtual_key() {
    let isk = |vmpsw: [u8; 2], guest: u32| {
        let (cpu, mem, step) = once(&ISK, vmpsw, |cpu, mem| {
            cpu.gpr[2] = 0xAABB_CCDD;
            cpu.gpr[3] = guest;
            swap_entry(mem, 0, [0, 0, 0x5C, 0x7A]);
            swap_entry(mem, 2, [0, 2, 0x44, 0x00]);
            set_real_key(mem, PAGE0, 0x32);
            set_real_key(mem, PAGE0 + 0x800, 0x34);
            // Real 0, where an invalid entry's frame would point.
            set_real_key(mem, 0, 0x36);
        });
        assert_eq!(step, Step::Executed);
        // The swap table and the real keys stay as they are.
        assert_eq!(read(&mem, SWAP, 4), [0, 0, 0x5C, 0x7A]);
        assert_eq!(
            (real_key(&mem, PAGE0), real_key(&mem, PAGE0 + 0x800)),
            (0x32, 0x34)
        );
        cpu.gpr[2]
    };
    // The low half: the virtual key and fetch bit; in the EC mode its
    // R and C ORed with the real key's, in the BC mode zero.
    assert_eq!(isk(EC, 0), 0xAABB_CC5E);
    assert_eq!(isk(BC, 0), 0xAABB_CC58);
    // The high half (address bit 20).
    assert_eq!(isk(EC, 0x800), 0xAABB_CC7E);
    assert_eq!(isk(BC, 0xFF0), 0xAABB_CC78);
    // A page not in real storage: the virtual key alone.
    assert_eq!(isk(EC, 0x2000), 0xAABB_CC44);
}

/// The ways the assist passes ISK, SSK and RRB on that their tables give,
/// with `setup` to make the instruction's operand `guest`.
fn tables_pass_on(program: &[u8], setup: impl Fn(&mut Cpu, u32) + Copy) {
    // 2K real pages.
    passes_on(program, EC, move |cpu, mem| {
        setup(cpu, 0);
        put(mem, MICBLOK, &(SEGMENTS | 2).to_be_bytes());
    });
    // The segment beyond the table's length; the segment-table entry
    // invalid or with the common-segment bit; the page beyond the page
    // table's length.
    passes_on(program, EC, move |cpu, mem| {
        setup(cpu, 0x10_0000);
        put(mem, SEGMENTS + 64, &(0xF000_0000 | PAGES).to_be_bytes());
    });
    for ste in [0xF000_0001 | PAGES, 0xF000_0002 | PAGES] {
        passes_on(program, EC, move |cpu, mem| {
            setup(cpu, 0);
            put(mem, SEGMENTS, &ste.to_be_bytes());
        });
    }
    passes_on(program, EC, move |cpu, mem| {
        setup(cpu, 0x1000);
        put(mem, SEGMENTS, &PAGES.to_be_bytes());
    });
    // The swap table beyond storage.
    passes_on(program, EC, move |cpu, mem| {
        setup(cpu, 0);
        put(mem, PAGES - 4, &0x10_0000u32.to_be_bytes());
    });
}

#[test]
fn isk_passes_on() {
    tables_pass_on(&ISK, |cpu, guest| cpu.gpr[3] = guest);
    // CR6 bit 2 (no ISK and SSK) or 1 (the virtual problem state); R2
    // bits 28-31 not zero.
    passes_on(&ISK, EC, |cpu, _| cpu.cr[6] |= 0x2000_0000);
    passes_on(&ISK, EC, |cpu, _| cpu.cr[6] |= CR6_PROBLEM);
    passes_on(&ISK, EC, |cpu, _| cpu.gpr[3] = 0x0001);
    // A System/360 machine is assisted.
    let (_, _, step) = once(&ISK, BC, |cpu, _| cpu.cr[6] |= CR6_S360);
    assert_eq!(step, Step::Executed);
}

#[test]
fn ssk_sets_the_real_and_the_virtual_key() {
    // The low half: the real key from R1 bits 24-28 with R and C zero,
    // its R and C into CP's backup bits X'08' and X'04'; the virtual key
    // from R1 bits 24-30.
    let (_, mem, step) = once(&SSK, BC, |cpu, mem| {
        cpu.gpr[2] = 0x1234_5697;
        swap_entry(mem, 0, [0x01, 0x11, 0x5C, 0x7A]);
        set_real_key(mem, PAGE0, 0x36);
        set_real_key(mem, PAGE0 + 0x800, 0x34);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(real_key(&mem, PAGE0), 0x90);
    assert_eq!(real_key(&mem, PAGE0 + 0x800), 0x34);
    assert_eq!(read(&mem, SWAP, 4), [0x0D, 0x11, 0x96, 0x7A]);
    // The high half: X'02' and X'01'; bit 7 of the virtual key zero.
    let (_, mem, _) = once(&SSK, EC, |cpu, mem| {
        cpu.gpr[2] = 0x0000_0029;
        cpu.gpr[3] = 0x0800;
        swap_entry(mem, 0, [0x08, 0x11, 0x5C, 0x7A]);
        set_real_key(mem, PAGE0 + 0x800, 0x34);
    });
    assert_eq!(real_key(&mem, PAGE0 + 0x800), 0x28);
    assert_eq!(read(&mem, SWAP, 4), [0x0A, 0x11, 0x5C, 0x28]);
    // A page not in real storage: the virtual key alone; no real key.
    let (_, mem, _) = once(&SSK, EC, |cpu, mem| {
        cpu.gpr[2] = 0x0000_0056;
        cpu.gpr[3] = 0x2800;
        swap_entry(mem, 2, [0x00, 0x02, 0x44, 0x00]);
        set_real_key(mem, 0x800, 0x36);
    });
    assert_eq!(read(&mem, SWAP + 16, 4), [0x00, 0x02, 0x44, 0x56]);
    assert_eq!(real_key(&mem, 0x800), 0x36);
}

#[test]
fn ssk_passes_on() {
    tables_pass_on(&SSK, |cpu, guest| cpu.gpr[3] = guest);
    passes_on(&SSK, EC, |cpu, _| cpu.cr[6] |= 0x2000_0000);
    passes_on(&SSK, EC, |cpu, _| cpu.gpr[3] = 0x0008);
}

/// RRB X'800'(0), of the high half of page 0, and RRB 0(3).
const RRB: [u8; 4] = [0xB2, 0x13, 0x08, 0x00];
const RRB3: [u8; 4] = [0xB2, 0x13, 0x30, 0x00];

#[test]
fn rrb_resets_the_virtual_and_the_real_reference_bits() {
    let rrb = |real: u8, virtual_key: u8| {
        let (cpu, mem, step) = once(&RRB, EC, |_, mem| {
            swap_entry(mem, 0, [0x00, 0x00, 0x5E, virtual_key]);
            set_real_key(mem, PAGE0 + 0x800, real);
        });
        assert_eq!(step, Step::Executed);
        (
            cpu.psw.cc,
            real_key(&mem, PAGE0 + 0x800),
            read(&mem, SWAP, 4),
        )
    };
    // cc from the R and C bits of both keys; the real R bit reset; the
    // real bits into the high half's backup bits; the virtual R bit
    // reset.
    assert_eq!(rrb(0x30, 0x50), (0, 0x30, vec![0x00, 0x00, 0x5E, 0x50]));
    assert_eq!(rrb(0x32, 0x50), (1, 0x32, vec![0x01, 0x00, 0x5E, 0x50]));
    assert_eq!(rrb(0x34, 0x50), (2, 0x30, vec![0x02, 0x00, 0x5E, 0x50]));
    assert_eq!(rrb(0x30, 0x54), (2, 0x30, vec![0x00, 0x00, 0x5E, 0x50]));
    assert_eq!(rrb(0x30, 0x52), (1, 0x30, vec![0x00, 0x00, 0x5E, 0x52]));
    assert_eq!(rrb(0x36, 0x56), (3, 0x32, vec![0x03, 0x00, 0x5E, 0x52]));
    // The low half: the backup bits X'08' and X'04'.
    let (cpu, mem, _) = once(&RRB3, EC, |_, mem| {
        swap_entry(mem, 0, [0x00, 0x00, 0x5E, 0x7A]);
        set_real_key(mem, PAGE0, 0x36);
    });
    assert_eq!(cpu.psw.cc, 3);
    assert_eq!(real_key(&mem, PAGE0), 0x32);
    assert_eq!(read(&mem, SWAP, 4), [0x0C, 0x00, 0x5A, 0x7A]);
    // A page not in real storage: the virtual bits alone.
    let (cpu, mem, _) = once(&RRB3, EC, |cpu, mem| {
        cpu.gpr[3] = 0x2000;
        swap_entry(mem, 2, [0x00, 0x02, 0x50, 0x00]);
        set_real_key(mem, 0, 0x36);
    });
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(read(&mem, SWAP + 16, 4), [0x00, 0x02, 0x50, 0x00]);
    assert_eq!(real_key(&mem, 0), 0x36);
}

#[test]
fn rrb_passes_on() {
    tables_pass_on(&RRB3, |cpu, guest| cpu.gpr[3] = guest);
    passes_on(&RRB, EC, |cpu, _| cpu.cr[6] |= CR6_S360);
    passes_on(&RRB, EC, |cpu, _| cpu.cr[6] |= CR6_PROBLEM);
}

/// With the storage-key 4K-byte block, which GA22-7074-0 does not know,
/// the assist leaves ISK, SSK and RRB to CP, whose simulation follows the
/// virtual machine's CR0 bit 7 (D189); without it the same machine is
/// assisted.
#[test]
fn isk_ssk_and_rrb_pass_on_with_the_storage_key_4k_byte_block() {
    let single = S370_FACILITIES
        .iter()
        .find(|f| f.id == "storage-key-4k-byte-block")
        .unwrap()
        .index;
    for program in [&ISK[..], &SSK, &RRB, &RRB3] {
        let (_, _, step) = once(program, EC, |_, _| {});
        assert_eq!(step, Step::Executed, "{program:02X?}");
        passes_on(program, EC, |cpu, _| cpu.facilities.insert(single));
    }
}

// ---------------------------------------------------------------------
// LRA
// ---------------------------------------------------------------------

/// LRA 2,0(3).
const LRA: [u8; 4] = [0xB1, 0x23, 0x00, 0x00];

/// The virtual machine's own tables, in its real storage: CR0 4K pages
/// and 64K segments; CR1 the segment table at its real X'1000' (real
/// X'9000'), 16 entries: segment 0 with its page table at X'1100',
/// segment 1 invalid; pages 0 at X'5000', 1 invalid.
fn virtual_tables(cpu: &mut Cpu, mem: &MainStorage, vaddr: u32) {
    put(mem, ECBLOK, &0x0080_0000u32.to_be_bytes());
    put(mem, ECBLOK + 4, &0x0000_1000u32.to_be_bytes());
    put(mem, PAGE1, &0xF000_1100u32.to_be_bytes());
    put(mem, PAGE1 + 4, &0x0000_0001u32.to_be_bytes());
    put(mem, PAGE1 + 0x100, &[0x00, 0x50, 0x00, 0x08]);
    cpu.gpr[2] = 0xFFFF_FFFF;
    cpu.gpr[3] = vaddr;
}

fn lra(vaddr: u32, setup: impl Fn(&MainStorage)) -> (u8, u32) {
    let (cpu, _, step) = once(&LRA, EC, |cpu, mem| {
        virtual_tables(cpu, mem, vaddr);
        setup(mem);
    });
    assert_eq!(step, Step::Executed);
    (cpu.psw.cc, cpu.gpr[2])
}

#[test]
fn lra_translates_through_the_virtual_machine_s_tables() {
    assert_eq!(lra(0x0123, |_| {}), (0, 0x5123));
    // The page-table entry invalid; the segment-table entry invalid; the
    // segment beyond the table; the page beyond the page table.
    assert_eq!(lra(0x1123, |_| {}), (2, 0x1102));
    assert_eq!(lra(0x1_0000, |_| {}), (1, 0x1004));
    assert_eq!(lra(0x10_0000, |_| {}), (3, 0x1040));
    assert_eq!(
        lra(0x1000, |mem| put(mem, PAGE1, &0x0000_1100u32.to_be_bytes())),
        (3, 0x1102)
    );
    // 1M segments: no length for the segment table.
    let (cc, r1) = lra(0x10_0123, |mem| {
        put(mem, ECBLOK, &0x0090_0000u32.to_be_bytes());
        put(mem, PAGE1 + 4, &0xF000_1100u32.to_be_bytes());
    });
    assert_eq!((cc, r1), (0, 0x5123));
}

#[test]
fn lra_passes_on() {
    let tables = |vaddr: u32, change: fn(&MainStorage)| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            virtual_tables(cpu, mem, vaddr);
            change(mem);
        }
    };
    // The virtual CR0's format invalid.
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| put(mem, ECBLOK, &0x00B0_0000u32.to_be_bytes())),
    );
    // The virtual segment-table entry of an invalid format (bit 30).
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| put(mem, PAGE1, &0xF000_1102u32.to_be_bytes())),
    );
    // A 2K page-table entry with bit 14 on.
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| {
            put(mem, ECBLOK, &0x0040_0000u32.to_be_bytes());
            put(mem, PAGE1 + 0x100, &[0x00, 0x52]);
        }),
    );
    // A 4K page-table entry with bit 13 or 14 on: the machine's own
    // tables are decoded without extended real addressing.
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| put(mem, PAGE1 + 0x100, &[0x00, 0x54])),
    );
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| put(mem, PAGE1 + 0x100, &[0x00, 0x52])),
    );
    // The virtual tables not in real storage.
    passes_on(
        &LRA,
        EC,
        tables(0x123, |mem| put(mem, PAGES + 2, &[0x00, 0x08])),
    );
    // A System/360 machine, the virtual problem state.
    passes_on(&LRA, EC, |cpu, mem| {
        virtual_tables(cpu, mem, 0x123);
        cpu.cr[6] |= CR6_S360;
    });
    passes_on(&LRA, EC, |cpu, mem| {
        virtual_tables(cpu, mem, 0x123);
        cpu.cr[6] |= CR6_PROBLEM;
    });
}

// ---------------------------------------------------------------------
// The shadow-table validation
// ---------------------------------------------------------------------

/// CR6 bit 5: the shadow-table validation permitted.
const CR6_VALIDATE: u32 = 0x0400_0000;
/// The shadow tables: the real CR1's segment table and its page table of
/// segment 0.
const SHADOW_SEGMENTS: u32 = 0x6000;
const SHADOW_PAGES: u32 = 0x6100;

/// L 5,X'856'(6), then SVC 1 (no SVC assist). The operand in the high
/// 2K half of its 4K page.
const LOAD: [u8; 6] = [0x58, 0x50, 0x68, 0x56, 0x0A, 0x01];

/// The virtual machine in the EC mode with DAT on, its program at virtual
/// X'1000' (the shadow page-table entry valid unless `fetch`, its own one
/// to real X'1000' through its real page 4), its virtual page 3 at its
/// real page 0 (real X'8000'), whose shadow entry is invalid; its tables
/// as `virtual_tables` has them. GR6 X'3000'. The real CR0 and CR1 the
/// shadow tables: 4K pages, 64K segments.
fn shadowed(cpu: &mut Cpu, mem: &MainStorage, fetch: bool) {
    virtual_tables(cpu, mem, 0);
    cpu.gpr[6] = 0x3000;
    cpu.cr[6] |= CR6_VALIDATE | CR6_NO_SVC;
    cpu.cr[0] = 0x0080_0000;
    cpu.cr[1] = SHADOW_SEGMENTS;
    cpu.psw.system_mask = 0x04;
    // The virtual machine's page table: page 1 at its real X'4000', page 3
    // at its real 0.
    put(mem, PAGE1 + 0x102, &[0x00, 0x40, 0x00, 0x08, 0x00, 0x00]);
    put(mem, PAGES + 8, &[0x00, 0x10]);
    // The shadow tables: page 1 to real X'1000' unless `fetch`, the
    // others invalid.
    put(
        mem,
        SHADOW_SEGMENTS,
        &(0xF000_0000 | SHADOW_PAGES).to_be_bytes(),
    );
    for p in 0..16u32 {
        let pte: u16 = if p == 1 && !fetch { 0x0010 } else { 0x0008 };
        put(mem, SHADOW_PAGES + 2 * p, &pte.to_be_bytes());
    }
    put(mem, PAGE0 + 0x856, &0x1234_5678u32.to_be_bytes());
    put(mem, 0x28, &[0xEE; 8]);
}

#[test]
fn validation_makes_the_shadow_entry_and_the_instruction_restarts() {
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| shadowed(cpu, mem, false));
    let psw = cpu.psw;
    assert_eq!(cpu.step(&mem), Step::Validated);
    // No instruction was executed (FE0304I's count).
    assert_eq!(cpu.instructions(), 0);
    // The shadow page-table entry: real X'8000'; nothing else changed,
    // no interruption.
    assert_eq!(read(&mem, SHADOW_PAGES + 6, 2), [0x00, 0x80]);
    assert_eq!(cpu.psw, psw);
    assert_eq!(cpu.gpr[5], 0);
    assert_eq!(read(&mem, 0x28, 8), [0xEE; 8]);
    // The instruction again: it loads from real X'8856'.
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.gpr[5], 0x1234_5678);
    assert_eq!(cpu.instructions(), 1);
}

#[test]
fn a_step_at_instruction_step_takes_the_validation_and_the_instruction() {
    // The validation executes nothing: the step goes on to the
    // instruction, and stops after it (D218 Q6), though the rate control
    // has been moved on since the step began.
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| shadowed(cpu, mem, false));
    cpu.config
        .set_rate(Some(0), RateControl::InstructionStep)
        .unwrap();
    cpu.state = RunState::Stopped;
    cpu.start();
    assert_eq!(cpu.step(&mem), Step::Validated);
    cpu.config.set_rate(Some(0), RateControl::Process).unwrap();
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.step(&mem), Step::Stopped);
    assert_eq!(cpu.state, RunState::Stopped);
    assert_eq!(cpu.gpr[5], 0x1234_5678);
    assert_eq!(cpu.psw.address, PROGRAM + 4);
}

#[test]
fn validation_on_an_instruction_fetch() {
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| shadowed(cpu, mem, true));
    assert_eq!(cpu.step(&mem), Step::Validated);
    assert_eq!(read(&mem, SHADOW_PAGES + 2, 2), [0x00, 0x10]);
    assert_eq!(cpu.step(&mem), Step::Validated);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.gpr[5], 0x1234_5678);
    assert_eq!(cpu.instructions(), 1);
}

#[test]
fn a_run_goes_on_after_a_validation() {
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| shadowed(cpu, mem, false));
    assert_eq!(cpu.run(&mem, 100), (3, Step::SupervisorCall(1)));
    assert_eq!(cpu.gpr[5], 0x1234_5678);
    // The validation, then the load and the SVC.
    assert_eq!(cpu.instructions(), 2);
}

#[test]
fn validation_with_2k_pages() {
    // The shadow tables with 2K pages: the shadow entry of virtual page 7
    // (X'3800'), real X'8800' in bits 0-12.
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, true, |cpu, mem| {
        shadowed(cpu, mem, false);
        cpu.cr[0] = 0x0040_0000;
        for p in 0..32u32 {
            let pte: u16 = if p == 2 || p == 3 {
                0x0010 + 0x08 * (p as u16 - 2)
            } else {
                0x0004
            };
            put(mem, SHADOW_PAGES + 2 * p, &pte.to_be_bytes());
        }
    });
    assert_eq!(cpu.step(&mem), Step::Validated);
    assert_eq!(read(&mem, SHADOW_PAGES + 14, 2), [0x00, 0x88]);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.gpr[5], 0x1234_5678);
}

#[test]
fn validation_passes_on() {
    let pt = |change: fn(&mut Cpu, &MainStorage)| {
        let (mut with, mem_with) = machine(&LOAD, EC_DAT, true, |cpu, mem| {
            shadowed(cpu, mem, false);
            change(cpu, mem);
        });
        let (mut without, mem_without) = machine(&LOAD, EC_DAT, false, |cpu, mem| {
            shadowed(cpu, mem, false);
            change(cpu, mem);
        });
        let step = with.step(&mem_with);
        assert_eq!(step, without.step(&mem_without));
        assert_eq!(
            step,
            Step::ProgramInterruption(ProgramException::PageTranslation)
        );
        assert_eq!(with.psw, without.psw);
        assert_eq!(
            read(&mem_with, 0, 64 * 1024),
            read(&mem_without, 0, 64 * 1024)
        );
    };
    // CR6 bit 5 off; the real PER mask on.
    pt(|cpu, _| cpu.cr[6] &= !CR6_VALIDATE);
    pt(|cpu, _| cpu.psw.system_mask |= 0x40);
    // The virtual CR0's format invalid; the segment beyond the virtual
    // CR1's length.
    pt(|_, mem| put(mem, ECBLOK, &0x00B0_0000u32.to_be_bytes()));
    pt(|cpu, mem| {
        cpu.gpr[6] = 0x10_3000;
        cpu.cr[1] = 0x0100_0000 | SHADOW_SEGMENTS;
        put(
            mem,
            SHADOW_SEGMENTS + 64,
            &(0xF000_0000 | SHADOW_PAGES).to_be_bytes(),
        );
        put(mem, PAGE1 + 64, &0xF000_1100u32.to_be_bytes());
    });
    // The real PSW in the supervisor state.
    pt(|cpu, _| cpu.psw.problem = false);
    // The page beyond the shadow page table's length.
    pt(|_, mem| {
        put(
            mem,
            SHADOW_SEGMENTS,
            &(0x2000_0000 | SHADOW_PAGES).to_be_bytes(),
        )
    });
    // The virtual segment-table entry invalid, of an invalid format, or
    // the page beyond its page table.
    pt(|_, mem| put(mem, PAGE1, &0xF000_1101u32.to_be_bytes()));
    pt(|_, mem| put(mem, PAGE1, &0xF000_1102u32.to_be_bytes()));
    pt(|_, mem| put(mem, PAGE1, &0x1000_1100u32.to_be_bytes()));
    // The virtual page-table entry invalid: the virtual machine's own page
    // fault. With bit 13 or 14 on.
    pt(|_, mem| put(mem, PAGE1 + 0x106, &[0x00, 0x08]));
    pt(|_, mem| put(mem, PAGE1 + 0x106, &[0x00, 0x04]));
    pt(|_, mem| put(mem, PAGE1 + 0x106, &[0x00, 0x02]));
    // Its real page not in real storage, its tables not either.
    pt(|_, mem| put(mem, PAGES, &[0x00, 0x08]));
    pt(|_, mem| put(mem, PAGES + 2, &[0x00, 0x08]));
    // The shadow segment-table entry with the common-segment bit.
    pt(|_, mem| {
        put(
            mem,
            SHADOW_SEGMENTS,
            &(0xF000_0002 | SHADOW_PAGES).to_be_bytes(),
        )
    });
}

#[test]
fn validation_needs_the_facility() {
    let (mut cpu, mem) = machine(&LOAD, EC_DAT, false, |cpu, mem| shadowed(cpu, mem, false));
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
    assert_eq!(read(&mem, SHADOW_PAGES + 6, 2), [0x00, 0x08]);
}

// ---------------------------------------------------------------------
// The virtual-interval-timer assist (SY20-0886-1, pp. 1-420, 1-421)
// ---------------------------------------------------------------------

fn vm_timer_assist() -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == "vm-timer-assist")
        .unwrap()
        .index
}

/// CR6 bit 7: the timer assist on; MICBLOK+X'10', MICVTMR; the VMBLOK
/// MICVPSW points into (VMPSW at +X'A8') and its VMTIMER (+X'6C'); the
/// machine's location 80, at real X'8050'.
const CR6_TIMER: u32 = 0x0100_0000;
const MICVTMR: u32 = MICBLOK + 0x10;
const VMTIMER: u32 = VMPSW - 0xA8 + 0x6C;
const MACHINE_TIMER: u32 = PAGE0 + 0x50;

/// The machine in a loop (BCR 15,2) with the timer assist installed and
/// on, MICVTMR naming the machine's location 80, CP's interval timer
/// (real X'50') X'01000000' and the machine's X'00100000'; `setup`
/// changes it. Then `n` instructions.
fn timed(n: u64, setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    timed_of(64 * 1024, n, setup)
}

/// [`timed`] with `size` bytes of storage.
fn timed_of(size: u64, n: u64, setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine_of(size, &[0x07, 0xF2], BC, true, |cpu, mem| {
        cpu.facilities.insert(vm_timer_assist());
        cpu.cr[6] |= CR6_TIMER;
        cpu.gpr[2] = PROGRAM;
        put(mem, MICVTMR, &MACHINE_TIMER.to_be_bytes());
        put(mem, 0x50, &0x0100_0000u32.to_be_bytes());
        put(mem, MACHINE_TIMER, &0x0010_0000u32.to_be_bytes());
        put(mem, VMTIMER, &0x0020_0000u32.to_be_bytes());
        setup(cpu, mem);
    });
    let (_, step) = cpu.run(&mem, n);
    (cpu, mem, step)
}

/// How much CP's interval timer and the word at `at` went down.
fn decrements(mem: &MainStorage, at: u32, from: u32) -> (u32, u32) {
    (
        0x0100_0000 - word(mem, 0x50),
        from.wrapping_sub(word(mem, at)),
    )
}

#[test]
fn the_timer_assist_decrements_the_machine_s_interval_timer_with_cp_s() {
    // Its location 80 through its real tables: by as much as CP's.
    let (_, mem, _) = timed(2000, |_, _| {});
    let (real, machine) = decrements(&mem, MACHINE_TIMER, 0x0010_0000);
    assert!(real > 0, "CP's interval timer not decremented");
    assert_eq!(machine, real);
    // VMTIMER, where CP keeps it while the machine's page 0 is out.
    let (_, mem, _) = timed(2000, |_, mem| put(mem, MICVTMR, &VMTIMER.to_be_bytes()));
    let (real, machine) = decrements(&mem, VMTIMER, 0x0020_0000);
    assert!(real > 0);
    assert_eq!(machine, real);
    assert_eq!(word(&mem, MACHINE_TIMER), 0x0010_0000);
}

#[test]
fn the_timer_assist_takes_many_decrements_at_once() {
    // The real-time mode: the host's time passes in one step (here 10M TOD
    // units, 187 decrements of bit 31), both timers by as much.
    let (mut cpu, mem) = machine(&[0x07, 0xF2], BC, true, |cpu, mem| {
        cpu.facilities.insert(vm_timer_assist());
        cpu.cr[6] |= CR6_TIMER;
        put(mem, MICVTMR, &MACHINE_TIMER.to_be_bytes());
        put(mem, 0x50, &0x0100_0000u32.to_be_bytes());
        put(mem, MACHINE_TIMER, &0x0010_0000u32.to_be_bytes());
        cpu.host_clock = Some(HostClock::new(|| 10_000_000));
    });
    cpu.sync_time(&mem);
    assert_eq!(decrements(&mem, MACHINE_TIMER, 0x0010_0000), (187, 187));
}

/// A host clock that reads 10M TOD units (187.5 decrements of bit 31),
/// then 20M.
fn jumping_clock() -> HostClock {
    let reads = std::cell::Cell::new(0u64);
    HostClock::new(move || {
        reads.set(reads.get() + 1);
        10_000_000 * reads.get().min(2)
    })
}

#[test]
fn the_timer_assist_counts_the_problem_state_up_to_an_interruption() {
    // The real-time mode: PTLB, passed on to CP, ends the machine's time
    // with its interruption; the host's time up to it is the machine's,
    // what passes after it in CP's supervisor state is not.
    let (mut cpu, mem) = machine(&[0xB2, 0x0D, 0x00, 0x00], BC, true, |cpu, mem| {
        cpu.facilities.insert(vm_timer_assist());
        cpu.cr[6] |= CR6_TIMER;
        put(mem, MICVTMR, &MACHINE_TIMER.to_be_bytes());
        put(mem, 0x50, &0x0100_0000u32.to_be_bytes());
        put(mem, MACHINE_TIMER, &0x0010_0000u32.to_be_bytes());
        cpu.host_clock = Some(jumping_clock());
    });
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(ProgramException::PrivilegedOperation)
    );
    cpu.sync_time(&mem);
    // (10M TOD units are 187.5 decrements: the half goes with the rest.)
    assert_eq!(decrements(&mem, MACHINE_TIMER, 0x0010_0000), (375, 187));
}

#[test]
fn the_timer_assist_counts_the_problem_state_from_cp_s_lpsw() {
    // CP's LPSW to the machine: the host's time up to it is CP's.
    let (mut cpu, mem) = machine(
        &[0x82, 0x00, 0x07, 0x00, 0x07, 0xF2],
        BC,
        true,
        |cpu, mem| {
            cpu.facilities.insert(vm_timer_assist());
            cpu.cr[6] |= CR6_TIMER;
            cpu.psw.problem = false;
            cpu.psw.key = 0;
            cpu.gpr[2] = PROGRAM + 4;
            put(
                mem,
                0x700,
                &[0x00, KEY << 4 | 0x09, 0x20, 0, 0, 0, 0x10, 0x04],
            );
            put(mem, MICVTMR, &MACHINE_TIMER.to_be_bytes());
            put(mem, 0x50, &0x0100_0000u32.to_be_bytes());
            put(mem, MACHINE_TIMER, &0x0010_0000u32.to_be_bytes());
            cpu.host_clock = Some(jumping_clock());
        },
    );
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert!(cpu.psw.problem);
    cpu.sync_time(&mem);
    assert_eq!(decrements(&mem, MACHINE_TIMER, 0x0010_0000), (375, 188));
}

#[test]
fn the_timer_assist_leaves_any_other_word_alone() {
    // MICVTMR zero (CP's DMKLOG stores AVMREAL there until the machine's
    // page 0 comes in), or naming some other word: nothing decremented.
    for other in [0, 0x3158, MACHINE_TIMER + 4, 0x50] {
        let (_, mem, _) = timed(2000, |_, mem| {
            put(mem, MICVTMR, &other.to_be_bytes());
            put(mem, 0, &0x000C_0000u32.to_be_bytes());
            put(mem, 0x3158, &0x1234_5678u32.to_be_bytes());
        });
        assert_eq!(
            [0, 0x3158, MACHINE_TIMER, VMTIMER].map(|a| word(&mem, a)),
            [0x000C_0000, 0x1234_5678, 0x0010_0000, 0x0020_0000]
        );
        assert!(word(&mem, 0x50) < 0x0100_0000);
    }
    // The machine's page 0 not in real storage: its location 80 is not
    // the word either.
    let (_, mem, _) = timed(2000, |_, mem| put(mem, PAGES, &[0x00, 0x08]));
    assert_eq!(word(&mem, MACHINE_TIMER), 0x0010_0000);
}

#[test]
fn the_timer_assist_only_in_the_problem_state_with_cr6_bits_0_and_7() {
    let untouched = |setup: &dyn Fn(&mut Cpu, &MainStorage)| {
        let (_, mem, _) = timed(2000, setup);
        assert!(word(&mem, 0x50) < 0x0100_0000);
        assert_eq!(word(&mem, MACHINE_TIMER), 0x0010_0000);
    };
    untouched(&|cpu, _| cpu.cr[6] &= !CR6_TIMER);
    untouched(&|cpu, _| cpu.cr[6] &= !0x8000_0000);
    untouched(&|cpu, _| cpu.psw.problem = false);
    untouched(&|cpu, _| {
        cpu.facilities.remove(vm_timer_assist());
    });
    // Without the real interval timer, neither.
    let (_, mem, _) = timed(2000, |cpu, _| cpu.interval_timer = false);
    assert_eq!(
        [word(&mem, 0x50), word(&mem, MACHINE_TIMER)],
        [0x0100_0000, 0x0010_0000]
    );
}

#[test]
fn the_timer_assist_interrupts_the_real_machine_with_x0100() {
    // The machine's timer goes negative: the real external interruption
    // with code X'0100', under PSW bit 7 and CR0 bit 24; held pending
    // while they are off.
    let negative = |cpu: &mut Cpu, mem: &MainStorage| {
        put(mem, MACHINE_TIMER, &1u32.to_be_bytes());
        put(mem, 0x58, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00]);
        cpu.cr[0] = 0x0000_0080;
    };
    let (cpu, mem, step) = timed(2000, |cpu, mem| {
        negative(cpu, mem);
        cpu.psw.system_mask = 0x01;
    });
    assert_eq!(step, Step::ExternalInterruption(0x0100));
    assert_eq!(read(&mem, 0x86, 2), [0x01, 0x00]);
    assert!(!cpu.vm_timer_pending);
    for (mask, cr0) in [(0x00, 0x80), (0x01, 0x00)] {
        let (cpu, _, step) = timed(2000, |cpu, mem| {
            negative(cpu, mem);
            cpu.psw.system_mask = mask;
            cpu.cr[0] = cr0;
        });
        assert_ne!(step, Step::ExternalInterruption(0x0100));
        assert!(cpu.vm_timer_pending);
    }
    // From zero to negative too; with CP's interval timer going negative
    // at the same time, both in one code (X'0180').
    let (_, _, step) = timed(2000, |cpu, mem| {
        negative(cpu, mem);
        put(mem, MACHINE_TIMER, &0u32.to_be_bytes());
        put(mem, 0x50, &0u32.to_be_bytes());
        cpu.psw.system_mask = 0x01;
    });
    assert_eq!(step, Step::ExternalInterruption(0x0180));
    // Already negative: no new condition.
    let (cpu, _, _) = timed(2000, |cpu, mem| {
        negative(cpu, mem);
        put(mem, MACHINE_TIMER, &0xFFFF_0000u32.to_be_bytes());
    });
    assert!(!cpu.vm_timer_pending);
}

#[test]
fn a_reset_clears_the_timer_assist_s_condition() {
    let (mut cpu, _, _) = timed(2000, |cpu, mem| {
        put(mem, MACHINE_TIMER, &1u32.to_be_bytes());
        cpu.cr[0] = 0;
    });
    assert!(cpu.vm_timer_pending);
    cpu.reset(Reset::Cpu);
    assert!(!cpu.vm_timer_pending);
}

// ---------------------------------------------------------------------
// Frames above 16M (extended real addressing, GA22-7000-10, p. 3-26)
// ---------------------------------------------------------------------

/// 64M of storage, and the frames of the machine's real pages moved above
/// 16M: 16M, 32M or 48M up, where a cut to 24 bits lands on the frame
/// below, which keeps a decoy.
const BIG: u64 = 64 << 20;
const HIGHS: [u32; 3] = [0x0100_0000, 0x0200_0000, 0x0300_0000];

/// A 4K page-table entry for `frame`: its bits 8-19 in bits 0-11, its
/// bits 6 and 7 in bits 13 and 14.
fn pte_4k(frame: u32) -> u16 {
    ((frame >> 8) as u16 & 0xFFF0) | ((frame >> 23) as u16 & 0x0006)
}

#[test]
fn lra_reads_the_machine_s_tables_in_a_frame_above_16m() {
    for high in HIGHS {
        // The machine's real page 1, with its tables, moved up; at
        // X'9000' its segment 0 invalid.
        let (mut cpu, mem) = machine_of(BIG, &LRA, EC, true, |cpu, mem| {
            virtual_tables(cpu, mem, 0x0123);
            put(mem, high + PAGE1, &read(mem, PAGE1, 4096));
            put(mem, PAGE1, &0xF000_1101u32.to_be_bytes());
            put(mem, PAGES + 2, &pte_4k(high + PAGE1).to_be_bytes());
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.gpr[2]), (0, 0x5123), "{high:08X}");
    }
}

#[test]
fn validation_makes_a_shadow_entry_for_a_frame_above_16m() {
    for high in HIGHS {
        // The machine's real page 0 moved up, the word at X'8856' a
        // decoy. The shadow entry has bits 13 and 14 of the frame, and the
        // instruction loads from it.
        let frame = high + PAGE0;
        let (mut cpu, mem) = machine_of(BIG, &LOAD, EC_DAT, true, |cpu, mem| {
            shadowed(cpu, mem, false);
            put(mem, PAGES, &pte_4k(frame).to_be_bytes());
            put(mem, frame + 0x856, &0x1234_5678u32.to_be_bytes());
            put(mem, PAGE0 + 0x856, &0xDEAD_BEEFu32.to_be_bytes());
        });
        assert_eq!(cpu.step(&mem), Step::Validated);
        assert_eq!(
            read(&mem, SHADOW_PAGES + 6, 2),
            pte_4k(frame).to_be_bytes(),
            "{high:08X}"
        );
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.gpr[5], 0x1234_5678);
    }
}

#[test]
fn validation_with_2k_pages_leaves_a_frame_above_16m_to_cp() {
    // A 2K shadow entry cannot hold the frame: the interruption as
    // without the assist, the shadow table unchanged.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        shadowed(cpu, mem, false);
        cpu.cr[0] = 0x0040_0000;
        for p in 0..32u32 {
            let pte: u16 = if p == 2 || p == 3 {
                0x0010 + 0x08 * (p as u16 - 2)
            } else {
                0x0004
            };
            put(mem, SHADOW_PAGES + 2 * p, &pte.to_be_bytes());
        }
        put(mem, PAGES, &pte_4k(0x0100_0000 + PAGE0).to_be_bytes());
    };
    let (mut with, mem_with) = machine_of(BIG, &LOAD, EC_DAT, true, setup);
    let (mut without, mem_without) = machine_of(BIG, &LOAD, EC_DAT, false, setup);
    let step = with.step(&mem_with);
    assert_eq!(step, without.step(&mem_without));
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
    assert_eq!(with.psw, without.psw);
    assert_eq!(
        read(&mem_with, 0, 64 * 1024),
        read(&mem_without, 0, 64 * 1024)
    );
}

#[test]
fn svc_through_a_page_0_above_16m() {
    for high in HIGHS {
        // The machine's page 0 moved up; at X'8000' a new PSW that would
        // be passed on (a wait state), and nothing is stored there.
        let frame = high + PAGE0;
        let (mut cpu, mem) = machine_of(BIG, &SVC, EC, true, |_, mem| {
            put(mem, PAGES, &pte_4k(frame).to_be_bytes());
            put(mem, VMPSW + 2, &[0x80, 0x01, 0x02, 0x12, 0x34, 0x56]);
            put(
                mem,
                frame + 0x60,
                &[0x03, 0x19, 0x10, 0, 0, 0x00, 0x30, 0x00],
            );
            put(mem, PAGE0 + 0x60, &[0, 0x42, 0, 0, 0, 0, 0x30, 0]);
        });
        assert_eq!(cpu.step(&mem), Step::Executed, "{high:08X}");
        assert_eq!(
            read(&mem, frame + 0x20, 8),
            [0x03, 0x58, 0xA0, 0x01, 0x02, 0x00, 0x10, 0x02]
        );
        assert_eq!(read(&mem, frame + 0x88, 4), [0, 2, 0, 0xCA]);
        assert_eq!(read(&mem, PAGE0 + 0x20, 8), [0; 8]);
        assert_eq!(read(&mem, PAGE0 + 0x88, 4), [0; 4]);
        assert_eq!(cpu.psw.address, 0x3000);
    }
}

#[test]
fn the_timer_assist_decrements_a_location_80_above_16m() {
    for high in HIGHS {
        // MICVTMR names the machine's location 80 in its page 0 moved up;
        // X'8050' keeps its value.
        let frame = high + PAGE0;
        let (_, mem, _) = timed_of(BIG, 2000, |_, mem| {
            put(mem, PAGES, &pte_4k(frame).to_be_bytes());
            put(mem, MICVTMR, &(frame + 0x50).to_be_bytes());
            put(mem, frame + 0x50, &0x0010_0000u32.to_be_bytes());
        });
        let (real, machine) = decrements(&mem, frame + 0x50, 0x0010_0000);
        assert!(real > 0, "CP's interval timer not decremented");
        assert_eq!(machine, real, "{high:08X}");
        assert_eq!(word(&mem, MACHINE_TIMER), 0x0010_0000);
    }
}

// ---------------------------------------------------------------------
// Address compare (D218)
// ---------------------------------------------------------------------

/// A compare of `reference` at the real address `address` whose matches
/// are traced.
fn traced(reference: Reference, address: u32) -> Compare {
    Compare {
        reference,
        address,
        space: Space::Real,
        action: Action::Trace,
        cpu: None,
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
fn the_svc_assist_s_references_are_compared() {
    // CP's MICBLOK and the machine's VMBLOK and tables are fetched and
    // its page 0 fetched and stored, each an implicit reference made by
    // the SVC at X'1000' (N123 (17)).
    let (cpu, _, step) = once(&SVC, [0xFE, 0x50], |cpu, mem| {
        put(mem, PAGE0 + 0x60, &[0x00, 0x40, 0, 0, 0, 0x00, 0x30, 0x00]);
        for (reference, address) in [
            (Reference::Fetch, MICBLOK + 0xB),
            (Reference::Any, VMPSW),
            (Reference::Fetch, SEGMENTS + 3),
            (Reference::Fetch, PAGES + 1),
            (Reference::Fetch, PAGE0 + 0x67),
            (Reference::Store, PAGE0 + 0x27),
        ] {
            cpu.config.set_compare(traced(reference, address)).unwrap();
        }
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
            (4, fetch, at),
            (5, fetch, at),
            (6, store, at),
            (2, store, at),
        ]
    );
}

#[test]
fn the_timer_assist_s_updates_are_compared_with_cp_s() {
    // Each update of the machine's timer goes with one of CP's.
    let (cpu, _, _) = timed(2000, |cpu, _| {
        for address in [0x53, MACHINE_TIMER + 3] {
            let compare = traced(Reference::Store, address);
            cpu.config.set_compare(compare).unwrap();
        }
    });
    let (real, machine) = (cpu.config.hits(1), cpu.config.hits(2));
    assert!(real > 0, "CP's interval timer not compared");
    assert_eq!(machine, real);
}
