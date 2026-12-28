//! The facilities of a CPU (D56): an instruction of a facility that is
//! not installed is an operation exception (GA22-7000-10, "Operation
//! Exception", p. 6-21), and the configuration gives each CPU its
//! facilities.

use ferrite_arch_s370::{
    Configuration, Cpu, FacilitySet, ProgramException, Psw, Reset, RunState, Step,
};
use ferrite_isa::{S370_FACILITIES, S370_STANDARD_FACILITIES};
use ferrite_mem::MainStorage;

fn index(id: &str) -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == id)
        .unwrap_or_else(|| panic!("facility {id}"))
        .index
}

/// `insn` at X'1000', then LPSW of a disabled wait; a program interruption
/// ends in a disabled wait at X'2000'. X'800' holds X'FFFF' before. Runs
/// to the wait and returns the halfword at X'800', the program
/// interruption code and, after a program interruption, the address of
/// the program old PSW.
fn run(facilities: FacilitySet, insn: [u8; 4]) -> (u16, u16, u32) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &insn).unwrap();
    mem.write(0x1004, &[0x82, 0x00, 0x30, 0x08]).unwrap(); // LPSW X'3008'
    mem.write(0x3008, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(0x800, &[0xFF, 0xFF]).unwrap();
    // Program new PSW: EC mode, disabled wait at X'2000'.
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities = facilities;
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    for _ in 0..10 {
        match cpu.step(&mem) {
            Step::Wait => {
                let code = mem.read_u16(142).unwrap();
                let old = if code == 0 {
                    0
                } else {
                    mem.read_u32(44).unwrap() & 0x00FF_FFFF
                };
                return (mem.read_u16(0x800).unwrap(), code, old);
            }
            Step::Unimplemented(w) => panic!("{w}"),
            _ => {}
        }
    }
    panic!("no wait")
}

#[test]
fn an_instruction_of_a_facility_not_installed_is_an_operation_exception() {
    // STAP X'800' (multiprocessing): the CPU address, 0.
    let stap = [0xB2, 0x12, 0x08, 0x00];
    assert_eq!(run(S370_STANDARD_FACILITIES, stap), (0, 0, 0));
    let mut without = S370_STANDARD_FACILITIES;
    without.remove(index("multiprocessing"));
    // Suppressed: nothing stored, the old PSW at the next instruction.
    assert_eq!(run(without, stap), (0xFFFF, 0x0001, 0x1004));
    // READ DIRECT: direct control is not installed by default.
    assert_eq!(
        run(S370_STANDARD_FACILITIES, [0x85, 0x00, 0x08, 0x00]),
        (0xFFFF, 0x0001, 0x1004)
    );
}

#[test]
fn each_cpu_of_a_configuration_has_its_facilities() {
    assert_eq!(Cpu::new().facilities, S370_STANDARD_FACILITIES);
    assert_eq!(
        Configuration::new(2).cpu(1).facilities,
        S370_STANDARD_FACILITIES
    );
    let mut set = S370_STANDARD_FACILITIES;
    set.remove(index("test-block"));
    let config = Configuration::with_facilities(2, set);
    assert_eq!(config.cpu(0).facilities, set);
    assert_eq!(config.cpu(1).facilities, set);
}

#[test]
fn the_first_instruction_of_a_facility_not_installed_is_noted() {
    // TRACE PROGRAM INTERRUPTION twice, then ADD FRR, at X'1000' with the
    // program new PSW pointing back to the next instruction each time;
    // neither facility installed.
    let mem = MainStorage::new(64 * 1024);
    let program = [
        0xE5, 0x09, 0x70, 0x24, 0x00, 0x28, // E509 (mvs-assists)
        0xE5, 0x09, 0x70, 0x24, 0x00, 0x28, // E509 again
        0xB2, 0x42, 0x00, 0x12, //             ADD FRR (mvs-assists-3033x)
    ];
    mem.write(0x1000, &program).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    let mut notes = Vec::new();
    for next in [0x1006u32, 0x100C, 0x1010] {
        // The program new PSW: on to the next instruction.
        let mut new = [0x00, 0x08, 0, 0, 0, 0, 0, 0];
        new[5..].copy_from_slice(&next.to_be_bytes()[1..]);
        mem.write(104, &new).unwrap();
        cpu.step(&mem);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0001, "an operation exception");
        notes.push(cpu.not_installed.take());
    }
    let ids: Vec<Option<(&str, u32, usize)>> = notes
        .iter()
        .map(|n| n.as_ref().map(|n| (n.facility.id, n.address, n.text.len())))
        .collect();
    assert_eq!(
        ids,
        [
            Some(("mvs-assists", 0x1000, 6)),
            None,
            Some(("mvs-assists-3033x", 0x100C, 4))
        ]
    );
}

/// The program interruption code of `insn` at X'1000' with the PSW
/// `psw` (EC mode, at X'1000'); 0 when the instruction completes, which
/// ends in the disabled wait of the LPSW after it.
fn interruption_code(facilities: FacilitySet, psw: [u8; 8], insn: &[u8]) -> u16 {
    code_with(facilities, psw, insn, |_| {})
}

/// [`interruption_code`] of a CPU that `prepare` changes first.
fn code_with(
    facilities: FacilitySet,
    psw: [u8; 8],
    insn: &[u8],
    prepare: impl Fn(&mut Cpu),
) -> u16 {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, insn).unwrap();
    let after = 0x1000 + insn.len() as u64;
    mem.write(after, &[0x82, 0x00, 0x30, 0x08]).unwrap(); // LPSW X'3008'
    mem.write(0x3008, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities = facilities;
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes(psw);
    prepare(&mut cpu);
    for _ in 0..10 {
        match cpu.step(&mem) {
            Step::Wait => return mem.read_u16(142).unwrap(),
            Step::Unimplemented(w) => panic!("{w}"),
            _ => {}
        }
    }
    panic!("no wait")
}

/// IUCV (X'B2F0') is an operation exception in every state, as on the
/// real hardware ("The IUCV macro instruction generates an operation
/// exception in the real hardware", SC19-6203-3 p. 149); X'E50A' is one
/// without the MVS assists, whose TRACE INITIAL SRB DISPATCH it is
/// (GA22-7079-1 p. 5-7), MOVE RIGHT TO LEFT being z/Architecture's
/// (D138; H132, H133).
#[test]
fn iucv_and_e50a_are_operation_exceptions() {
    const SUPERVISOR: [u8; 8] = [0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00];
    const PROBLEM: [u8; 8] = [0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00];
    let iucv = [0xB2, 0xF0, 0x00, 0x00];
    assert_eq!(
        interruption_code(S370_STANDARD_FACILITIES, SUPERVISOR, &iucv),
        1
    );
    assert_eq!(
        interruption_code(S370_STANDARD_FACILITIES, PROBLEM, &iucv),
        1
    );
    let e50a = [0xE5, 0x0A, 0x01, 0x00, 0x02, 0x00];
    assert_eq!(
        interruption_code(S370_STANDARD_FACILITIES, SUPERVISOR, &e50a),
        1
    );
    assert_eq!(
        interruption_code(S370_STANDARD_FACILITIES, PROBLEM, &e50a),
        1
    );
    // With the MVS assists it is their TRACE INITIAL SRB DISPATCH: not an
    // operation exception, and privileged.
    let mut assists = S370_STANDARD_FACILITIES;
    assists.insert(index("mvs-assists"));
    assert_ne!(interruption_code(assists, SUPERVISOR, &e50a), 1);
    assert_eq!(interruption_code(assists, PROBLEM, &e50a), 2);
}

/// X'B216' and X'B217', the instructions of the
/// remote-TOD-clock-synchronization RPQ that VM/SP HPO's CP tries at its
/// IPL, are operation exceptions in the supervisor state, in the BC and
/// the EC mode: the instruction suppressed, the old PSW at the next one,
/// ILC 4, nothing stored at the operand. The oracle gives the same.
#[test]
fn the_remote_tod_clock_rpq_is_not_installed() {
    for op in [0xB216u16, 0xB217] {
        for ec in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let [b0, b1] = op.to_be_bytes();
            mem.write(0x200, &[b0, b1, 0x03, 0x00]).unwrap(); // op X'300'
            mem.write(0x300, &[0xFF; 8]).unwrap();
            mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
            let mut cpu = Cpu::new();
            cpu.reset(Reset::InitialCpu);
            cpu.state = RunState::Operating;
            let mode = if ec { 0x08 } else { 0x00 };
            cpu.psw = Psw::from_bytes([0x00, mode, 0, 0, 0, 0, 0x02, 0x00]);
            assert_eq!(
                cpu.step(&mem),
                Step::ProgramInterruption(ProgramException::Operation),
                "{op:04X}"
            );
            let mut old = [0u8; 8];
            mem.read(40, &mut old).unwrap();
            let mut operand = [0u8; 8];
            mem.read(0x300, &mut operand).unwrap();
            assert_eq!(operand, [0xFF; 8], "{op:04X}");
            if ec {
                assert_eq!(old, [0x00, 0x08, 0, 0, 0, 0, 0x02, 0x04], "{op:04X}");
                assert_eq!(mem.read_u32(0x8C).unwrap(), 0x0004_0001, "{op:04X}");
            } else {
                assert_eq!(
                    old,
                    [0x00, 0x00, 0x00, 0x01, 0x80, 0, 0x02, 0x04],
                    "{op:04X}"
                );
            }
        }
    }
}

fn without_dual_address_space() -> FacilitySet {
    let mut set = S370_STANDARD_FACILITIES;
    set.remove(index("dual-address-space"));
    set
}

/// Without the dual-address-space facility its twelve instructions are
/// operation exceptions, in the supervisor and the problem state, whatever
/// its controls in the control registers are: before the special-operation
/// and the privileged-operation exception (GA22-7000-10, pp. 10-7 to 10-43).
#[test]
fn without_dual_address_space_its_instructions_are_operation_exceptions() {
    let twelve: Vec<_> = ferrite_isa::S370_TABLES
        .instructions()
        .iter()
        .filter(|i| i.facility.id == "dual-address-space")
        .collect();
    assert_eq!(twelve.len(), 12);
    for i in twelve {
        let [b0, b1] = i.opcode.to_be_bytes();
        let mut insn = if i.opcode_bytes == 2 {
            vec![b0, b1]
        } else {
            vec![b1, 0]
        };
        insn.resize(ferrite_isa::length(insn[0]), 0);
        for state in [0x08, 0x09] {
            for controls in [0, 0xFFFF_FFFF] {
                let psw = [0x00, state, 0, 0, 0, 0, 0x10, 0x00];
                let code = |facilities| {
                    code_with(facilities, psw, &insn, |cpu| {
                        cpu.cr[0] |= controls & 0x0C00_0000;
                        cpu.cr[3] = controls;
                        cpu.cr[5] = controls & 0x8000_0000;
                        cpu.cr[14] |= controls & 0x0008_0000;
                    })
                };
                let what = format!("{} {state:02X} {controls:08X}", i.mnemonic);
                assert_eq!(code(without_dual_address_space()), 1, "{what}");
                assert_ne!(code(S370_STANDARD_FACILITIES), 1, "{what}");
            }
        }
    }
}

/// INSERT PSW KEY and SET PSW KEY FROM ADDRESS in the problem state are
/// subject to the extraction-authority control and the PSW-key mask with
/// dual address space, and privileged whatever these are without it
/// (GA22-7000-10, pp. 10-8, 10-41).
#[test]
fn without_dual_address_space_ipk_and_spka_are_privileged() {
    for insn in [[0xB2, 0x0B, 0, 0], [0xB2, 0x0A, 0, 0x90]] {
        for (state, allowed, with, without) in [
            (0x08, true, 0, 0),
            (0x08, false, 0, 0),
            (0x09, true, 0, 2),
            (0x09, false, 2, 2),
        ] {
            for (facilities, expected) in [
                (S370_STANDARD_FACILITIES, with),
                (without_dual_address_space(), without),
            ] {
                // One step: the LPSW of `code_with` is privileged.
                let psw = [0x00, state, 0, 0, 0, 0, 0x10, 0x00];
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x1000, &insn).unwrap();
                mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
                    .unwrap();
                let mut cpu = Cpu::new();
                cpu.reset(Reset::InitialCpu);
                cpu.facilities = facilities;
                cpu.state = RunState::Operating;
                cpu.psw = Psw::from_bytes(psw);
                if allowed {
                    cpu.cr[0] |= 0x0800_0000;
                    cpu.cr[3] = 0xFFFF_0000;
                }
                cpu.gpr[2] = 0xFF;
                cpu.step(&mem);
                assert_eq!(
                    mem.read_u16(142).unwrap(),
                    expected,
                    "{insn:02X?} {state:02X} {allowed}"
                );
                if expected == 2 {
                    // Suppressed: the old PSW has the old key.
                    assert_eq!(cpu.gpr[2], 0xFF);
                    assert_eq!(mem.read_u32(40).unwrap() >> 16, 0x0009);
                }
            }
        }
    }
}

/// Bit 16 of an EC-mode PSW must be zero without dual address space: an
/// early specification exception with ILC 0, the PSW stored unchanged
/// (GA22-7000-10, pp. 6-7, 6-9), when LOAD PSW or an interruption loads it
/// or the operator's PSW is started; not in the BC mode, where the bit
/// belongs to the interruption code.
#[test]
fn without_dual_address_space_psw_bit_16_must_be_zero() {
    const SECONDARY: u64 = 0x000A_8000_0000_3000;
    const BC: u64 = 0x0002_8000_0000_3000;
    for (facilities, psw, invalid) in [
        (S370_STANDARD_FACILITIES, SECONDARY, false),
        (without_dual_address_space(), SECONDARY, true),
        (without_dual_address_space(), BC, false),
    ] {
        for by in ["LPSW", "SVC", "operator"] {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x800, &psw.to_be_bytes()).unwrap();
            mem.write(96, &psw.to_be_bytes()).unwrap();
            mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            let insn: &[u8] = if by == "SVC" {
                &[0x0A, 0x01]
            } else {
                &[0x82, 0x00, 0x08, 0x00]
            };
            mem.write(0x1000, insn).unwrap();
            let mut cpu = Cpu::new();
            cpu.reset(Reset::InitialCpu);
            cpu.facilities = facilities;
            if by == "operator" {
                cpu.alter_registers(&mem, ferrite_arch_s370::RegisterSet::Psw, 0, &[psw])
                    .unwrap();
                cpu.start();
            } else {
                cpu.state = RunState::Operating;
                cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            }
            for _ in 0..3 {
                cpu.step(&mem);
            }
            assert_eq!(cpu.step(&mem), Step::Wait, "{by}");
            if invalid {
                assert_eq!(cpu.psw.address, 0x2000, "{by}");
                assert_eq!(mem.read_u32(140).unwrap(), 0x0000_0006, "{by}");
                assert_eq!(mem.read_u64(40).unwrap(), psw, "{by}");
            } else {
                assert_eq!(cpu.psw.address, 0x3000, "{by} {psw:016X}");
                assert_eq!(mem.read_u32(140).unwrap(), 0, "{by} {psw:016X}");
            }
        }
    }
}
