//! ESA/390's square-root facility on an S/370: SQDR (X'B244') and SQER
//! (X'B245'), SQUARE ROOT of a long and of a short HFP number in a
//! register, as SA22-7201-08 defines them (pp. 18-21 and 18-22), with
//! the HFP-square-root exception (p. 6-24).
//!
//! What the root is, is tested in `ferrite_arch::hfp`; here are the
//! decoding, the registers, the right half of a register with a short
//! root, the condition code, the exception, EXECUTE, PER and the
//! facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "square-root";

const SQDR: u8 = 0x44;
const SQER: u8 = 0x45;

/// The long HFP numbers 2 and 4, and the root of 2.
const TWO: u64 = 0x4120_0000_0000_0000;
const FOUR: u64 = 0x4140_0000_0000_0000;
const ROOT_OF_TWO: u64 = 0x4116_A09E_667F_3BCD;

/// What the floating-point registers 0, 2, 4 and 6 hold before.
const BEFORE: [u64; 4] = [
    0x1111_1111_1111_1111,
    0x2222_2222_2222_2222,
    0x3333_3333_3333_3333,
    0x4444_4444_4444_4444,
];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility; a program interruption leads to a disabled wait at
/// X'2000'. The floating-point registers have [`BEFORE`].
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
    cpu.fpr = BEFORE;
    (cpu, mem)
}

/// One step of `text` at X'1000' after `setup`.
fn exec(text: &[u8], setup: impl FnOnce(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine();
    mem.write(0x1000, text).unwrap();
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        step => (cpu, mem, step),
    }
}

/// SQDR or SQER (RRE): R1 and R2 in the fourth byte.
fn rre(op: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB2, op, 0x00, r1 << 4 | r2]
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

#[test]
fn the_long_root_of_the_second_operand_is_placed_in_the_first() {
    let (cpu, _, step) = exec(&rre(SQDR, 4, 2), |cpu, _| cpu.fpr[1] = TWO);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fpr, [BEFORE[0], TWO, ROOT_OF_TWO, BEFORE[3]]);
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, _) = exec(&rre(SQDR, 0, 6), |cpu, _| cpu.fpr[3] = FOUR);
    assert_eq!(cpu.fpr, [TWO, BEFORE[1], BEFORE[2], FOUR]);
}

#[test]
fn a_short_root_takes_the_left_half_and_leaves_the_right_half() {
    // The operand's right half is no part of it: all ones there.
    let (cpu, _, step) = exec(&rre(SQER, 4, 2), |cpu, _| cpu.fpr[1] = TWO | 0xFFFF_FFFF);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fpr[2], 0x4116_A09E_3333_3333);
    assert_eq!(cpu.fpr[1], TWO | 0xFFFF_FFFF);
    // A long operand of such bits has another root (as on the oracle).
    let (cpu, _, _) = exec(&rre(SQDR, 4, 2), |cpu, _| cpu.fpr[1] = FOUR | 0xFFFF_FFFF);
    assert_eq!(cpu.fpr[2], 0x4120_0000_3FFF_FFC0);
    // A short operand that is zero in its left half: a true zero, and
    // the right half of the result's register stays.
    let (cpu, _, _) = exec(&rre(SQER, 6, 0), |cpu, _| {
        cpu.fpr[0] = 0xC500_0000_0000_0001
    });
    assert_eq!(cpu.fpr[3], 0x0000_0000_4444_4444);
}

#[test]
fn a_register_is_its_own_operand() {
    for (op, root) in [(SQDR, ROOT_OF_TWO), (SQER, 0x4116_A09E_0000_0000)] {
        let (cpu, _, step) = exec(&rre(op, 6, 6), |cpu, _| cpu.fpr[3] = TWO);
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fpr, [BEFORE[0], BEFORE[1], BEFORE[2], root]);
    }
}

#[test]
fn the_condition_code_stays() {
    for cc in 0..4u8 {
        for op in [SQDR, SQER] {
            let (cpu, _, step) = exec(&rre(op, 0, 2), |cpu, _| {
                cpu.psw.cc = cc;
                cpu.fpr[1] = FOUR;
            });
            assert_eq!(step, Step::Executed);
            assert_eq!(cpu.psw.cc, cc);
            // A zero too.
            let (cpu, _, _) = exec(&rre(op, 0, 2), |cpu, _| {
                cpu.psw.cc = cc;
                cpu.fpr[1] = 0;
            });
            assert_eq!(cpu.psw.cc, cc);
        }
    }
}

#[test]
fn the_third_byte_is_ignored() {
    for op in [SQDR, SQER] {
        let mut text = rre(op, 4, 2);
        text[2] = 0xFF;
        let (cpu, _, step) = exec(&text, |cpu, _| cpu.fpr[1] = FOUR);
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fpr[2] >> 32, TWO >> 32);
    }
}

#[test]
fn an_operand_less_than_zero_is_the_square_root_exception() {
    for op in [SQDR, SQER] {
        let (cpu, mem, step) = exec(&rre(op, 4, 2), |cpu, mem| {
            cpu.fpr[1] = FOUR | 1 << 63;
            cpu.psw.cc = 2;
            mem.write(144, &[0xEE; 4]).unwrap();
        });
        assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
        // The code X'1D', the length 4; the operation is suppressed:
        // the old PSW points behind the instruction, and the register
        // is as it was.
        assert_eq!(interruption(&mem), 4 << 16 | 0x001D);
        assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
        assert_eq!(cpu.fpr, [BEFORE[0], FOUR | 1 << 63, BEFORE[2], BEFORE[3]]);
        // Nothing at 144-147: it is no data exception.
        assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
    }
    // A negative zero is a zero: its sign is ignored. For the short
    // form the left half decides.
    let (cpu, _, step) = exec(&rre(SQDR, 4, 2), |cpu, _| {
        cpu.fpr[1] = 0xC500_0000_0000_0000
    });
    assert_eq!((step, cpu.fpr[2]), (Step::Executed, 0));
    let (_, _, step) = exec(&rre(SQDR, 4, 2), |cpu, _| {
        cpu.fpr[1] = 0xC500_0000_0000_0001
    });
    assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
    let (_, _, step) = exec(&rre(SQER, 4, 2), |cpu, _| {
        cpu.fpr[1] = 0xC500_0000_0000_0001
    });
    assert_eq!(step, Step::Executed);
}

#[test]
fn the_exception_in_the_bc_mode() {
    let (_, mem, step) = exec(&rre(SQDR, 4, 2), |cpu, mem| {
        cpu.psw = Psw::from_bytes([0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00]);
        mem.write(104, &[0x00, 0x02, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        cpu.fpr[1] = FOUR | 1 << 63;
    });
    assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
    // The BC-mode old PSW: the code in bits 16-31, the length code 2 in
    // bits 32-33.
    let old = mem.read_u64(40).unwrap();
    assert_eq!(old >> 32 & 0xFFFF, 0x001D);
    assert_eq!(old >> 30 & 3, 2);
    assert_eq!(old & 0xFF_FFFF, 0x1004);
}

#[test]
fn a_register_other_than_0_2_4_6_is_a_specification_exception() {
    // Without the basic-floating-point-extensions facility (SA22-7201-08,
    // p. 18-22): "otherwise, a specification exception is recognized".
    for op in [SQDR, SQER] {
        for (r1, r2) in [
            (1, 0),
            (0, 1),
            (3, 2),
            (4, 5),
            (7, 7),
            (8, 0),
            (0, 15),
            (9, 13),
        ] {
            let (cpu, mem, step) = exec(&rre(op, r1, r2), |cpu, _| cpu.fpr = [FOUR; 4]);
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{r1},{r2}"
            );
            assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
            assert_eq!(cpu.fpr, [FOUR; 4]);
        }
        // It comes before the operand is looked at.
        let (_, _, step) = exec(&rre(op, 1, 2), |cpu, _| cpu.fpr[1] = FOUR | 1 << 63);
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        // And each of the four is a register.
        for r1 in [0u8, 2, 4, 6] {
            for r2 in [0u8, 2, 4, 6] {
                let (cpu, _, step) = exec(&rre(op, r1, r2), |cpu, _| cpu.fpr = [FOUR; 4]);
                assert_eq!(step, Step::Executed);
                assert_eq!(cpu.fpr[usize::from(r1 / 2)] >> 32, TWO >> 32);
            }
        }
    }
}

#[test]
fn by_execute() {
    // EX 0,X'300' with the target SQDR 4,2, and with R1 = X'04' in a
    // register that is ORed into the target's second byte: SQER.
    for (r1, value, root) in [(0u8, 0u32, ROOT_OF_TWO), (5, 0x01, 0x4116_A09E_3333_3333)] {
        let (cpu, _, step) = exec(&[0x44, r1 << 4, 0x03, 0x00], |cpu, mem| {
            mem.write(0x300, &rre(SQDR, 4, 2)).unwrap();
            cpu.gpr[usize::from(r1)] = value;
            cpu.fpr[1] = TWO;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fpr[2], root);
        assert_eq!(cpu.psw.address, 0x1004);
    }
    // The exception under EXECUTE has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x03, 0x00], |cpu, mem| {
        mem.write(0x300, &rre(SQDR, 4, 2)).unwrap();
        cpu.fpr[1] = FOUR | 1 << 63;
    });
    assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
    assert_eq!(interruption(&mem), 4 << 16 | 0x001D);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
}

#[test]
fn a_per_event_comes_with_the_exception() {
    // PER's instruction-fetching event for X'1000' to X'1FFF', enabled
    // in the PSW: the code is X'9D', the square root with the event.
    let (_, mem, step) = exec(&rre(SQDR, 4, 2), |cpu, _| {
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x4000_0000;
        cpu.cr[10] = 0x1000;
        cpu.cr[11] = 0x1FFF;
        cpu.fpr[1] = FOUR | 1 << 63;
    });
    assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
    assert_eq!(interruption(&mem), 4 << 16 | 0x009D);
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for op in [SQDR, SQER] {
        let text = rre(op, 4, 2);
        // On an S/370 with the standard facilities, and with the
        // facilities of the instructions of X'B2' beside these.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [
                        "hercules-ipm-dxr",
                        "immediate-and-relative",
                        "hercules-cuse",
                    ] {
                        cpu.facilities.insert(facility(id));
                    }
                }
                cpu.fpr[1] = FOUR;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            assert_eq!(interruption(&mem), 4 << 16 | 0x0001);
            assert_eq!(cpu.fpr, [BEFORE[0], FOUR, BEFORE[2], BEFORE[3]]);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..4], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them_and_the_extension_has_the_facility() {
    for op in [SQDR, SQER] {
        let (cpu, _, step) = exec(&rre(op, 4, 2), |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
            cpu.fpr[1] = FOUR;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fpr[2] >> 32, TWO >> 32);
    }
    // DXR beside them stays its facility's.
    let (cpu, _, step) = exec(&[0xB2, 0x2D, 0x00, 0x04], |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.facilities.insert(facility(FACILITY));
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(
        cpu.not_installed.expect("noted").facility.id,
        "hercules-ipm-dxr"
    );
    // It requires no other facility.
    let own = S370_FACILITIES.iter().find(|f| f.id == FACILITY).unwrap();
    assert!(own.requires.is_empty(), "{:?}", own.requires);
    // And Hercules' extension has the facility.
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // X'B246' and X'B247' are not assigned. Not in the catalogue: an
    // operation exception, and nothing for the operator.
    for text in [vec![0xB2, 0x46, 0x00, 0x42], vec![0xB2, 0x47, 0x00, 0x42]] {
        let (cpu, _, step) = exec(&text, |_, _| {});
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
    // The square roots of the HFP-extensions facility (SQXR X'B336',
    // SQE X'ED34', SQD X'ED35') are another facility's: an operation
    // exception without it, and the operator is told which.
    for text in [
        vec![0xB3, 0x36, 0x00, 0x40],
        vec![0xED, 0x40, 0x30, 0x00, 0x00, 0x34],
        vec![0xED, 0x40, 0x30, 0x00, 0x00, 0x35],
    ] {
        let (cpu, _, step) = exec(&text, |_, _| {});
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            cpu.not_installed.expect("noted").facility.id,
            "hfp-extensions",
            "{text:02X?}"
        );
    }
}
