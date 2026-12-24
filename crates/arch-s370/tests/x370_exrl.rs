//! z/Architecture's execute-extensions facility on an S/370: EXECUTE
//! RELATIVE LONG (X'C6x0'), as SA22-7832-12 defines it (pp. 7-255 and
//! 7-256). It is EXECUTE with its target at an address relative to the
//! instruction.
//!
//! Here are the target's address, the byte of R1, the length that an
//! interruption and the link information have, the execute exception,
//! the addresses that the target itself counts, the space of the
//! target, PER, the access exceptions and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "execute-extensions";

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with
/// condition code 3 and the facility; a program interruption and a
/// supervisor call lead to a disabled wait at X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    for new in [96, 104] {
        mem.write(new, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    (cpu, mem)
}

/// One step of `text` at X'1000' with `target` at X'1800', after
/// `setup`.
fn exec(
    text: &[u8],
    target: &[u8],
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine();
    mem.write(0x1000, text).unwrap();
    mem.write(0x1800, target).unwrap();
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        step => (cpu, mem, step),
    }
}

/// EXRL R1,I2: the target is I2 halfwords from the instruction.
fn exrl(r1: u8, i2: i32) -> [u8; 6] {
    let i = i2.to_be_bytes();
    [0xC6, r1 << 4, i[0], i[1], i[2], i[3]]
}

/// EXRL R1 of the target at X'1800'.
fn there(r1: u8) -> [u8; 6] {
    exrl(r1, 0x400)
}

/// EX 0,X'800'(,9), with X'1000' in register 9: the target at X'1800'.
const EX: [u8; 4] = [0x44, 0x00, 0x98, 0x00];

/// LA 3,X'123'.
const LA: [u8; 4] = [0x41, 0x30, 0x01, 0x23];

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

fn none(_: &mut Cpu, _: &MainStorage) {}

#[test]
fn the_target_is_executed_with_a_byte_of_r1() {
    // R1 zero: the target as it is in storage.
    let (cpu, mem, step) = exec(&there(0), &LA, |cpu, _| cpu.gpr[0] = 0xFF);
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
    // The instruction after EXECUTE RELATIVE LONG is next, and the
    // condition code is as the target leaves it.
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 3));
    assert_eq!(mem.read_u32(0x1800).unwrap(), 0x4130_0123);
    // Bits 24-31 of R1 are ORed into the target's second byte: LA 7.
    let (cpu, mem, step) = exec(&there(5), &LA, |cpu, _| cpu.gpr[5] = 0xFFFF_FF40);
    assert_eq!((step, cpu.gpr[3], cpu.gpr[7]), (Step::Executed, 0, 0x123));
    // Neither the register nor the instruction in storage changes.
    assert_eq!(cpu.gpr[5], 0xFFFF_FF40);
    assert_eq!(mem.read_u32(0x1800).unwrap(), 0x4130_0123);
    // A target that sets the condition code: LTR 1,1.
    let (cpu, _, step) = exec(&there(0), &[0x12, 0x11], |cpu, _| cpu.gpr[1] = 0x8000_0000);
    assert_eq!(
        (step, cpu.psw.cc, cpu.psw.address),
        (Step::Executed, 1, 0x1006)
    );
}

#[test]
fn the_target_is_relative_to_the_instruction() {
    // Halfwords back: X'1000' - X'800'.
    let (cpu, _, step) = exec(&exrl(0, -0x400), &[0, 0], |_, mem| {
        mem.write(0x0800, &LA).unwrap();
    });
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
    // Itself and the next instruction.
    let (cpu, _, step) = exec(
        &[&exrl(0, 3)[..], &[0x41, 0x40, 0x04, 0x56]].concat(),
        &LA,
        none,
    );
    assert_eq!(
        (step, cpu.gpr[4], cpu.psw.address),
        (Step::Executed, 0x456, 0x1006)
    );
    // The address is of 24 bits: X'1000' and X'1000800' is X'1800'.
    let (cpu, _, step) = exec(&exrl(0, 0x0080_0400), &LA, none);
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
    // The sign of I2: X'1000' - 2 * X'7FFFFC00' is X'1800' too.
    let (cpu, _, step) = exec(&exrl(0, -0x7FFF_FC00), &LA, none);
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
}

#[test]
fn the_target_may_be_far_from_the_instruction() {
    // I2 has 32 bits: X'10400' halfwords from X'1000' is X'21800', in a
    // storage of 256K.
    let mem = MainStorage::new(256 * 1024);
    mem.write(0x1000, &exrl(0, 0x0001_0400)).unwrap();
    mem.write(0x1800, &[0x41, 0x40, 0x04, 0x56]).unwrap();
    mem.write(0x2_1800, &LA).unwrap();
    let (mut cpu, _) = machine();
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[3], cpu.gpr[4]), (0x123, 0));
    // And back from X'21000': -X'10000' halfwords is X'1000', which
    // has the instruction above; X'1800' has LA 4,X'456'.
    mem.write(0x2_1000, &exrl(0, -0x0000_FC00)).unwrap();
    let (mut cpu, _) = machine();
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0x02, 0x10, 0x00]);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[3], cpu.gpr[4]), (0, 0x456));
}

#[test]
fn the_length_is_that_of_execute_relative_long() {
    // "The instruction-length code is 3" for what EXECUTE RELATIVE LONG
    // executes (SA22-7832-12, p. 6-7): a supervisor call of two bytes.
    let (_, mem, step) = exec(&there(0), &[0x0A, 0x05], none);
    assert_eq!(step, Step::SupervisorCall(5));
    assert_eq!(mem.read_u32(136).unwrap(), 6 << 16 | 5);
    assert_eq!(mem.read_u32(36).unwrap(), 0x1006);
    // A byte of R1 is the supervisor call's number.
    let (_, mem, step) = exec(&there(5), &[0x0A, 0x05], |cpu, _| cpu.gpr[5] = 0x30);
    assert_eq!(step, Step::SupervisorCall(0x35));
    assert_eq!(mem.read_u32(136).unwrap(), 6 << 16 | 0x35);
    // An operation exception of the target.
    let (_, mem, step) = exec(&there(0), &[0, 0], none);
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(interruption(&mem), 6 << 16 | 1);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1006);
    // A privileged target in the problem state.
    let (_, mem, step) = exec(&there(0), &[0x80, 0x00, 0x03, 0x00], |cpu, _| {
        cpu.psw.problem = true;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PrivilegedOperation));
    assert_eq!(interruption(&mem), 6 << 16 | 2);
    // The link information of BAL and BALR has the length and the next
    // instruction's address.
    for target in [&[0x05, 0x12][..], &[0x45, 0x10, 0x20, 0x00]] {
        let (cpu, _, step) = exec(&there(0), target, |cpu, _| cpu.gpr[2] = 0x3000);
        assert_eq!(step, Step::Executed, "{target:02X?}");
        assert_eq!((cpu.gpr[1], cpu.psw.address), (0xF000_1006, 0x3000));
    }
    // By EXECUTE the length is 2.
    let (cpu, _, step) = exec(&EX, &[0x05, 0x12], |cpu, _| {
        cpu.gpr[9] = 0x1000;
        cpu.gpr[2] = 0x3000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xB000_1004));
}

#[test]
fn a_target_that_executes_is_an_execute_exception() {
    // "An execute exception is recognized" when the target is EXECUTE
    // or EXECUTE RELATIVE LONG; the operation is suppressed.
    let (cpu, mem, step) = exec(&there(0), &[0x44, 0x00, 0x30, 0x00], |_, mem| {
        mem.write(0x3000, &LA).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Execute));
    assert_eq!(interruption(&mem), 6 << 16 | 3);
    assert_eq!((mem.read_u32(44).unwrap(), cpu.gpr[3]), (0x1006, 0));
    let (_, mem, step) = exec(&there(0), &exrl(0, 0x800), |_, mem| {
        mem.write(0x2800, &LA).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Execute));
    assert_eq!(interruption(&mem), 6 << 16 | 3);
    // Itself.
    let (_, mem, step) = exec(&exrl(0, 0), &[0, 0], none);
    assert_eq!(step, Step::ProgramInterruption(P::Execute));
    assert_eq!(interruption(&mem), 6 << 16 | 3);
    // EXECUTE of EXECUTE RELATIVE LONG.
    let (_, mem, step) = exec(&EX, &exrl(0, 0x800), |cpu, _| cpu.gpr[9] = 0x1000);
    assert_eq!(step, Step::ProgramInterruption(P::Execute));
    assert_eq!(interruption(&mem), 4 << 16 | 3);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
}

#[test]
fn the_target_is_what_r1_makes_of_it() {
    // X'C6x0' with a byte of R1 ORed into it is another instruction of
    // X'C6' and no execute-type instruction: PFDRL (X'C6x2'), which
    // does nothing, and CRL (X'C6xD').
    let gie = |cpu: &mut Cpu| {
        cpu.facilities
            .insert(facility("general-instructions-extension"));
    };
    for outer in [&there(5)[..], &[0x44, 0x50, 0x98, 0x00]] {
        let (cpu, _, step) = exec(outer, &exrl(0, 0x800), |cpu, _| {
            gie(cpu);
            cpu.gpr[5] = 0x02;
            cpu.gpr[9] = 0x1000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 3), "{outer:02X?}");
        // CRL 1,X'2800': equal.
        let (cpu, _, step) = exec(outer, &exrl(0, 0x800), |cpu, mem| {
            gie(cpu);
            cpu.gpr[5] = 0x1D;
            cpu.gpr[9] = 0x1000;
            cpu.gpr[1] = 0x0102_0304;
            mem.write(0x2800, &[1, 2, 3, 4]).unwrap();
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{outer:02X?}");
    }
    // The register number alone leaves it EXECUTE RELATIVE LONG.
    let (_, _, step) = exec(&there(5), &exrl(0, 0x800), |cpu, _| cpu.gpr[5] = 0x70);
    assert_eq!(step, Step::ProgramInterruption(P::Execute));
}

#[test]
fn what_the_target_counts_from_its_own_address() {
    // A relative branch, a relative-long operand and LARL count from
    // the target, not from the execute-type instruction (SA22-7832-12,
    // p. 5-13 and the notes of each instruction).
    let all = |cpu: &mut Cpu, mem: &MainStorage| {
        for id in [
            "immediate-and-relative",
            "n3-instructions",
            "general-instructions-extension",
        ] {
            cpu.facilities.insert(facility(id));
        }
        mem.write(0x2800, &[1, 2, 3, 4]).unwrap();
        mem.write(0x2000, &[9, 9, 9, 9]).unwrap();
    };
    // BRC 15,*+X'20'.
    let (cpu, _, step) = exec(&there(0), &[0xA7, 0xF4, 0x00, 0x10], all);
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1820));
    // BRAS 1,*+X'20': the link is the instruction after EXRL.
    let (cpu, _, step) = exec(&there(0), &[0xA7, 0x15, 0x00, 0x10], all);
    assert_eq!(
        (step, cpu.psw.address, cpu.gpr[1]),
        (Step::Executed, 0x1820, 0x1006)
    );
    // LRL 1,*+X'1000'.
    let (cpu, _, step) = exec(&there(0), &[0xC4, 0x1D, 0, 0, 0x08, 0x00], all);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0102_0304));
    // LARL 1,*+X'100'.
    let (cpu, _, step) = exec(&there(0), &[0xC0, 0x10, 0, 0, 0x00, 0x80], all);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x1900));
}

/// 64K: page X'2000' is real X'6000' in the primary space, with LA
/// 3,X'AAA', and real X'7000' in the secondary space, with LA 4,X'BBB';
/// the other pages of segment 0 are the same in both.
fn two_spaces(cpu: &mut Cpu, mem: &MainStorage) {
    let pt = |second: u16| -> Vec<u8> {
        (0..16u16)
            .flat_map(|p| (if p == 2 { second } else { p << 4 }).to_be_bytes())
            .collect()
    };
    mem.write(0x8000, &0xF000_8100u32.to_be_bytes()).unwrap();
    mem.write(0x8040, &0xF000_8140u32.to_be_bytes()).unwrap();
    mem.write(0x8100, &pt(0x0060)).unwrap();
    mem.write(0x8140, &pt(0x0070)).unwrap();
    mem.write(0x6000, &[0x41, 0x30, 0x0A, 0xAA]).unwrap();
    mem.write(0x7000, &[0x41, 0x40, 0x0B, 0xBB]).unwrap();
    cpu.cr[0] = 0x0480_0000;
    cpu.cr[1] = 0x0000_8000;
    cpu.cr[7] = 0x0000_8040;
    // DAT on, the secondary-space mode.
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0xB0, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn the_target_is_fetched_where_instructions_are() {
    // In the secondary-space mode the target is in the space that
    // instructions are fetched from, the primary space here, as
    // EXECUTE's (GA22-7000-10, p. 3-6; measured on Hercules).
    let (cpu, _, step) = exec(&exrl(0, 0x800), &[0, 0], two_spaces);
    assert_eq!((step, cpu.gpr[3], cpu.gpr[4]), (Step::Executed, 0xAAA, 0));
    // A page that is invalid in the primary space alone: the exception
    // nullifies, and the old PSW has the instruction's address.
    let (_, mem, step) = exec(&exrl(0, 0x800), &[0, 0], |cpu, mem| {
        two_spaces(cpu, mem);
        mem.write(0x8104, &[0x00, 0x68]).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(interruption(&mem), 6 << 16 | 0x11);
    assert_eq!(mem.read_u32(144).unwrap() & 0x00FF_FFFF, 0x2000);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
}

#[test]
fn the_fetch_of_the_target_is_a_per_event() {
    let per = |area: (u32, u32)| {
        exec(&there(0), &LA, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x4000_0000;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    // The target alone in the area, and the instruction alone: the
    // event, with the address of EXECUTE RELATIVE LONG.
    for area in [(0x1800, 0x1801), (0x1000, 0x1005)] {
        let (cpu, mem, step) = per(area);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{area:X?}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x4, "{area:X?}");
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        assert_eq!((interruption(&mem), cpu.gpr[3]), (6 << 16 | 0x80, 0x123));
        assert_eq!(mem.read_u32(44).unwrap(), 0x1006);
    }
    // Neither of them.
    let (_, _, step) = per((0x1006, 0x17FF));
    assert_eq!(step, Step::Executed);
    // The target's address is one of 24 bits for the event too: by
    // X'800400' halfwords the target is X'1800' again.
    let (_, mem, step) = exec(&exrl(0, 0x0080_0400), &LA, |cpu, _| {
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x4000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x1800, 0x1801);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x4);
}

#[test]
fn in_the_problem_state() {
    let (cpu, _, step) = exec(&there(0), &LA, |cpu, _| cpu.psw.problem = true);
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
}

#[test]
fn without_the_facility_it_is_an_operation_exception() {
    let (mut cpu, mem, step) = exec(&there(0), &LA, |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!((interruption(&mem), cpu.gpr[3]), (6 << 16 | 1, 0));
    // The operator hears of the facility that has it (FE0213I).
    let noted = cpu.not_installed.take().expect("noted");
    assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
    // The general-instructions extension does not have it.
    let (_, _, step) = exec(&there(0), &LA, |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.facilities
            .insert(facility("general-instructions-extension"));
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    // As EXECUTE's target it is no instruction either, and no execute
    // exception: an operation exception with EXECUTE's length.
    let (_, mem, step) = exec(&EX, &exrl(0, 0x800), |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.gpr[9] = 0x1000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(interruption(&mem), 4 << 16 | 1);
}

#[test]
fn the_facility_alone_has_it() {
    let (cpu, _, step) = exec(&there(0), &LA, |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.facilities.insert(facility(FACILITY));
    });
    assert_eq!((step, cpu.gpr[3]), (Step::Executed, 0x123));
    // And Hercules' extension has the facility.
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
}
