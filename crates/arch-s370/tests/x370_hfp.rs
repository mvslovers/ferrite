//! ESA/390's HFP multiply-add/subtract facility on an S/370: MAER
//! (X'B32E'), MSER (X'B32F'), MADR (X'B33E'), MSDR (X'B33F'), MAE
//! (X'ED2E'), MSE (X'ED2F'), MAD (X'ED3E') and MSD (X'ED3F'), as
//! SA22-7201-08 defines them (p. 18-20).
//!
//! What they compute is tested in `ferrite_arch::hfp`; here are the
//! decoding, the operands, the result's place, the condition code, the
//! exceptions, EXECUTE and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "hfp-multiply-add-subtract";
const REGISTERS: &str = "basic-floating-point-extensions";

/// The second parts of the operation codes: bit 3 is the long format,
/// bit 7 the subtraction.
const SHORT_ADD: u8 = 0x2E;
const SHORT_SUBTRACT: u8 = 0x2F;
const LONG_ADD: u8 = 0x3E;
const LONG_SUBTRACT: u8 = 0x3F;
const CODES: [u8; 4] = [SHORT_ADD, SHORT_SUBTRACT, LONG_ADD, LONG_SUBTRACT];

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;
/// The HFP-exponent-underflow and HFP-significance masks of the PSW.
const UNDERFLOW_MASK: u8 = 0x2;
const SIGNIFICANCE_MASK: u8 = 0x1;

/// Where the second operand of a storage form is: X'20'(,3).
const OPERAND: u64 = 0x3020;

const ONE: u64 = 0x4110_0000_0000_0000;
const TWO: u64 = 0x4120_0000_0000_0000;
const THREE: u64 = 0x4130_0000_0000_0000;
const FIVE: u64 = 0x4150_0000_0000_0000;
const SEVEN: u64 = 0x4170_0000_0000_0000;
/// 16^62, whose square has the characteristic 189, and 16^-65, whose
/// square has the characteristic -65.
const BIG: u64 = 0x7F10_0000_0000_0000;
const SMALL: u64 = 0x0010_0000_0000_0000;

/// What register `r` of the sixteen holds before: a number of its own,
/// with a right half that no short operand has.
fn before(r: usize) -> u64 {
    0x4A00_0000_9876_54A0 | (r as u64) << 48 | r as u64
}

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility and the registers it requires, and with the control bit
/// one; a program interruption leads to a disabled wait at X'2000'.
/// Locations 144-147 have X'EE'. Register r has [`before`]; general
/// register 3 has X'3000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(144, &[0xEE; 4]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in [FACILITY, REGISTERS] {
        cpu.facilities.insert(facility(id));
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[0] |= AFP;
    cpu.gpr[3] = 0x3000;
    for r in 0..16 {
        cpu.set_fp_reg(r, before(r));
    }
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

/// A register form, R1,R3,R2: R1 in bits 16-19, R3 and R2 in the
/// fourth byte.
fn registers(code: u8, r1: usize, r3: usize, r2: usize) -> Vec<u8> {
    vec![0xB3, code, (r1 << 4) as u8, (r3 << 4 | r2) as u8]
}

/// A storage form, R1,R3,X'20'(,3): R3 in bits 8-11, R1 in bits 32-35,
/// the code in the sixth byte.
fn storage(code: u8, r1: usize, r3: usize) -> Vec<u8> {
    vec![0xED, (r3 << 4) as u8, 0x30, 0x20, (r1 << 4) as u8, code]
}

/// A long number as the operand of an instruction with `code`: itself,
/// or its left half over a right half that must not matter.
fn operand(code: u8, long: u64) -> u64 {
    if code & 0x10 != 0 {
        long
    } else {
        long & 0xFFFF_FFFF_0000_0000 | 0x0BAD_F00D
    }
}

/// The first operand's register after an instruction with `code` whose
/// result is `long` (a number of at most six digits), when `first` was
/// in it before: the number, or its left half over what the register's
/// right half was.
fn result(code: u8, long: u64, first: u64) -> u64 {
    if code & 0x10 != 0 {
        long
    } else {
        long & 0xFFFF_FFFF_0000_0000 | first & 0xFFFF_FFFF
    }
}

/// Places the operands of the form with R1 4, R3 6 and the second
/// operand in register 2 and at X'3020'.
fn place(code: u8, first: u64, second: u64, third: u64) -> impl FnOnce(&mut Cpu, &MainStorage) {
    move |cpu, mem| {
        cpu.set_fp_reg(4, operand(code, first));
        cpu.set_fp_reg(6, operand(code, third));
        cpu.set_fp_reg(2, operand(code, second));
        mem.write(
            OPERAND,
            &operand(code, second).to_be_bytes()[..if code & 0x10 != 0 { 8 } else { 4 }],
        )
        .unwrap();
    }
}

/// Both forms of `code` with R1 4, R3 6 and the second operand in
/// register 2 or at X'3020', and the length of each.
fn forms(code: u8) -> [(Vec<u8>, u32); 2] {
    [(registers(code, 4, 6, 2), 4), (storage(code, 4, 6), 6)]
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

/// Locations 144-147, where a data exception's code is stored.
fn dxc(mem: &MainStorage) -> u32 {
    mem.read_u32(144).unwrap()
}

/// Every register but those in `changed` is as it was.
fn others_unchanged(cpu: &Cpu, changed: &[usize], what: &str) {
    for r in 0..16 {
        if !changed.contains(&r) {
            assert_eq!(cpu.fp_reg(r), before(r), "{what}: {r}");
        }
    }
}

#[test]
fn the_third_operand_times_the_second_plus_or_minus_the_first() {
    for code in CODES {
        let expected = if code & 1 != 0 { FIVE } else { SEVEN };
        for (text, length) in forms(code) {
            // 2 * 3 + 1 and 2 * 3 - 1: the second operand is 2, in
            // register 2 or in storage, the third is 3, in register 6.
            let (cpu, _, step) = exec(&text, place(code, ONE, TWO, THREE));
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, expected, operand(code, ONE)),
                "{text:02X?}"
            );
            assert_eq!(cpu.fp_reg(6), operand(code, THREE), "{text:02X?}");
            assert_eq!(cpu.fp_reg(2), operand(code, TWO), "{text:02X?}");
            others_unchanged(&cpu, &[2, 4, 6], "the result");
            assert_eq!(cpu.psw.address, 0x1000 + length);
            // The first operand is the one that is added: 1 * 2 + 3 and
            // 1 * 2 - 3.
            let expected = if code & 1 != 0 { ONE | 1 << 63 } else { FIVE };
            let (cpu, _, _) = exec(&text, place(code, THREE, ONE, TWO));
            assert_eq!(
                cpu.fp_reg(4),
                result(code, expected, operand(code, THREE)),
                "{text:02X?}"
            );
        }
    }
}

#[test]
fn a_zero_is_the_positive_true_zero() {
    // 2 * 3 - 6, and (-2) * 3 + 6.
    let six = 0x4160_0000_0000_0000;
    for code in CODES {
        let (first, second) = if code & 1 != 0 {
            (six, TWO)
        } else {
            (six, TWO | 1 << 63)
        };
        for (text, _) in forms(code) {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                place(code, first, second, THREE)(cpu, mem);
                // "The HFP-significance exception is not recognized."
                cpu.psw.program_mask = SIGNIFICANCE_MASK;
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, 0, operand(code, first)),
                "{text:02X?}"
            );
            assert_eq!(interruption(&mem), 0);
        }
    }
}

#[test]
fn the_condition_code_stays() {
    for cc in 0..4 {
        for code in CODES {
            for (text, _) in forms(code) {
                let (cpu, _, step) = exec(&text, |cpu, mem| {
                    place(code, SEVEN, TWO, THREE)(cpu, mem);
                    cpu.psw.cc = cc;
                });
                assert_eq!(step, Step::Executed);
                assert_eq!(cpu.psw.cc, cc, "{text:02X?}");
            }
        }
    }
}

#[test]
fn the_bits_that_are_no_field_are_ignored() {
    for code in CODES {
        let expected = if code & 1 != 0 { FIVE } else { SEVEN };
        // Bits 20-23 of a register form, bits 36-39 of a storage form.
        let mut with_register = registers(code, 4, 6, 2);
        with_register[2] |= 0x0F;
        let mut with_storage = storage(code, 4, 6);
        with_storage[4] |= 0x0F;
        for text in [with_register, with_storage] {
            let (cpu, _, step) = exec(&text, place(code, ONE, TWO, THREE));
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, expected, operand(code, ONE)),
                "{text:02X?}"
            );
            others_unchanged(&cpu, &[2, 4, 6], "the result");
        }
    }
}

#[test]
fn every_register_of_the_sixteen_is_an_operand() {
    for code in CODES {
        let expected = if code & 1 != 0 { FIVE } else { SEVEN };
        for r1 in 0..16 {
            let (r3, r2) = ((r1 + 5) % 16, (r1 + 11) % 16);
            let (cpu, _, step) = exec(&registers(code, r1, r3, r2), |cpu, _| {
                cpu.set_fp_reg(r1, operand(code, ONE));
                cpu.set_fp_reg(r3, operand(code, THREE));
                cpu.set_fp_reg(r2, operand(code, TWO));
            });
            assert_eq!(step, Step::Executed);
            assert_eq!(
                cpu.fp_reg(r1),
                result(code, expected, operand(code, ONE)),
                "{code:02X} {r1}"
            );
            others_unchanged(&cpu, &[r1, r3, r2], "the result");
            let (cpu, _, step) = exec(&storage(code, r1, r3), |cpu, mem| {
                cpu.set_fp_reg(r1, operand(code, ONE));
                cpu.set_fp_reg(r3, operand(code, THREE));
                mem.write(OPERAND, &operand(code, TWO).to_be_bytes())
                    .unwrap();
            });
            assert_eq!(step, Step::Executed);
            assert_eq!(
                cpu.fp_reg(r1),
                result(code, expected, operand(code, ONE)),
                "{code:02X} {r1}"
            );
            others_unchanged(&cpu, &[r1, r3], "the result");
        }
    }
    // One register for all three: 3 * 3 + 3 and 3 * 3 - 3.
    for (code, expected) in [
        (LONG_ADD, 0x41C0_0000_0000_0000u64),
        (LONG_SUBTRACT, 0x4160_0000_0000_0000),
        (SHORT_ADD, 0x41C0_0000_0000_0000),
        (SHORT_SUBTRACT, 0x4160_0000_0000_0000),
    ] {
        let (cpu, _, _) = exec(&registers(code, 9, 9, 9), |cpu, _| {
            cpu.set_fp_reg(9, operand(code, THREE))
        });
        assert_eq!(
            cpu.fp_reg(9),
            result(code, expected, operand(code, THREE)),
            "{code:02X}"
        );
    }
}

#[test]
fn the_storage_operand_has_an_index_and_needs_no_boundary() {
    // MAD 4,6,X'21'(3,0): the index register for the base, an address
    // off every boundary.
    let (cpu, _, step) = exec(&[0xED, 0x63, 0x00, 0x21, 0x40, LONG_ADD], |cpu, mem| {
        cpu.set_fp_reg(4, ONE);
        cpu.set_fp_reg(6, THREE);
        mem.write(0x3021, &TWO.to_be_bytes()).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), SEVEN);
    // Index and base: X'21' + X'3000' + X'100'.
    let (cpu, _, step) = exec(
        &[0xED, 0x63, 0x50, 0x21, 0x40, LONG_SUBTRACT],
        |cpu, mem| {
            cpu.gpr[5] = 0x100;
            cpu.set_fp_reg(4, ONE);
            cpu.set_fp_reg(6, THREE);
            mem.write(0x3121, &TWO.to_be_bytes()).unwrap();
        },
    );
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), FIVE);
    // A short operand is four bytes: the fifth may be beyond storage.
    let (cpu, _, step) = exec(&[0xED, 0x63, 0x00, 0x00, 0x40, SHORT_ADD], |cpu, mem| {
        cpu.gpr[3] = 0xFFFC;
        cpu.set_fp_reg(4, ONE);
        cpu.set_fp_reg(6, THREE);
        mem.write(0xFFFC, &TWO.to_be_bytes()[..4]).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4) >> 32, SEVEN >> 32);
    // A long one beyond storage is an addressing exception, and nothing
    // is changed.
    for (code, at) in [
        (LONG_ADD, 0xFFFCu32),
        (LONG_SUBTRACT, 0xFFF9),
        (SHORT_ADD, 0xFFFD),
        (SHORT_SUBTRACT, 0x1_0000),
    ] {
        let (cpu, mem, step) = exec(&[0xED, 0x63, 0x00, 0x00, 0x40, code], |cpu, _| {
            cpu.gpr[3] = at
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{code:02X}");
        assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
        others_unchanged(&cpu, &[], "an addressing exception");
    }
}

#[test]
fn an_exponent_overflow_places_the_result_and_interrupts() {
    for code in CODES {
        // 16^62 * 16^62 + 0, or - 0: the characteristic 189 is placed
        // as 61.
        for (text, length) in forms(code) {
            let (cpu, mem, step) = exec(&text, place(code, 0, BIG, BIG));
            assert_eq!(
                step,
                Step::ProgramInterruption(P::ExponentOverflow),
                "{text:02X?}"
            );
            assert_eq!(interruption(&mem), length << 16 | 0x000C, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, 0x3D10_0000_0000_0000, operand(code, 0)),
                "{text:02X?}"
            );
            assert_eq!(dxc(&mem), 0xEEEE_EEEE);
            others_unchanged(&cpu, &[2, 4, 6], "an overflow");
        }
    }
    // The intermediate product's characteristic is beyond 127 and the
    // result's is not: no exception.
    let (cpu, _, step) = exec(
        &registers(LONG_ADD, 4, 6, 2),
        place(LONG_ADD, 0, 0x7F00_0000_0000_0001, 0x4E10_0000_0000_0000),
    );
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), 0x7F10_0000_0000_0000);
}

#[test]
fn an_exponent_underflow_follows_the_mask() {
    for code in CODES {
        for (text, length) in forms(code) {
            // 16^-65 * 16^-65: with the mask the characteristic -65 is
            // placed as 63, and the interruption follows.
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                place(code, 0, SMALL, SMALL)(cpu, mem);
                cpu.psw.program_mask = UNDERFLOW_MASK;
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::ExponentUnderflow),
                "{text:02X?}"
            );
            assert_eq!(interruption(&mem), length << 16 | 0x000D, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, 0x3F10_0000_0000_0000, operand(code, 0)),
                "{text:02X?}"
            );
            // Without it "the operation is completed by making the
            // result a positive true zero", and a short one leaves the
            // register's right half. The other masks are not this one.
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                place(code, 1 << 63, SMALL, SMALL | 1 << 63)(cpu, mem);
                cpu.psw.program_mask = !UNDERFLOW_MASK & 0xF;
                cpu.psw.cc = 3;
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(cpu.psw.cc, 3, "{text:02X?}");
            assert_eq!(
                cpu.fp_reg(4),
                result(code, 0, operand(code, 0)),
                "{text:02X?}"
            );
            assert_eq!(interruption(&mem), 0);
            others_unchanged(&cpu, &[2, 4, 6], "an underflow");
        }
    }
}

#[test]
fn without_the_control_bit_an_additional_register_is_a_data_exception_with_the_code_1() {
    let clear = |cpu: &mut Cpu, _: &MainStorage| cpu.cr[0] &= !AFP;
    let mut texts = Vec::new();
    for code in CODES {
        // In any field, one is enough.
        for (r1, r3, r2) in [(1, 0, 2), (0, 9, 2), (0, 2, 15), (3, 5, 7)] {
            texts.push((registers(code, r1, r3, r2), 4));
        }
        for (r1, r3) in [(1, 0), (0, 8), (13, 11)] {
            texts.push((storage(code, r1, r3), 6));
        }
    }
    for (text, length) in texts {
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(interruption(&mem), length << 16 | 0x0007, "{text:02X?}");
        assert_eq!(dxc(&mem), 0x0000_0001, "{text:02X?}");
        others_unchanged(&cpu, &[], "a data exception");
        // With the bit it is executed.
        let (_, mem, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    // The register comes before the operand in storage.
    for code in CODES {
        let (_, mem, step) = exec(&storage(code, 4, 9), |cpu, _| {
            cpu.cr[0] &= !AFP;
            cpu.gpr[3] = 0x00FF_FF00;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{code:02X}");
        assert_eq!(dxc(&mem), 1);
    }
    // S/370's four need no bit.
    for code in CODES {
        for (text, _) in forms(code) {
            let (_, _, step) = exec(&text, |cpu, mem| {
                place(code, ONE, TWO, THREE)(cpu, mem);
                cpu.cr[0] &= !AFP;
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
    }
}

#[test]
fn by_execute_and_in_the_problem_state() {
    // EX 0,X'40'(,3) of MSDR 4,6,2 and of MAE 4,6,X'20'(,3).
    let ex = [0x44, 0x00, 0x30, 0x40];
    let (cpu, _, step) = exec(&ex, |cpu, mem| {
        place(LONG_SUBTRACT, ONE, TWO, THREE)(cpu, mem);
        mem.write(0x3040, &registers(LONG_SUBTRACT, 4, 6, 2))
            .unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), FIVE);
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&ex, |cpu, mem| {
        place(SHORT_ADD, ONE, TWO, THREE)(cpu, mem);
        mem.write(0x3040, &storage(SHORT_ADD, 4, 6)).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4) >> 32, SEVEN >> 32);
    // An exception has EXECUTE's length.
    let (_, mem, step) = exec(&ex, |cpu, mem| {
        place(LONG_ADD, 0, BIG, BIG)(cpu, mem);
        mem.write(0x3040, &storage(LONG_ADD, 4, 6)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::ExponentOverflow));
    assert_eq!(interruption(&mem), 4 << 16 | 0x000C);
    // The eight are no privilege.
    for code in CODES {
        for (text, _) in forms(code) {
            let (_, _, step) = exec(&text, |cpu, mem| {
                place(code, ONE, TWO, THREE)(cpu, mem);
                cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0]);
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for code in CODES {
        for (text, length) in forms(code) {
            // On an S/370 with the standard facilities, and with the
            // registers and the other floating point beyond S/370.
            for others in [false, true] {
                let (cpu, mem, step) = exec(&text, |cpu, _| {
                    cpu.facilities = S370_STANDARD_FACILITIES;
                    if others {
                        for id in [
                            REGISTERS,
                            "square-root",
                            "hercules-ipm-dxr",
                            "fps-sign-handling",
                            "hfp-unnormalized-extensions",
                        ] {
                            cpu.facilities.insert(facility(id));
                        }
                    }
                });
                assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
                assert_eq!(interruption(&mem), length << 16 | 0x0001);
                others_unchanged(&cpu, &[], "an operation exception");
                // The operator learns which facility has the
                // instruction (FE0213I).
                let noted = cpu.not_installed.expect("noted");
                assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
                assert_eq!(noted.text[..text.len()], text[..]);
            }
        }
    }
}

#[test]
fn the_facility_requires_the_registers_and_the_extension_has_it() {
    let own = S370_FACILITIES.iter().find(|f| f.id == FACILITY).unwrap();
    assert!(!Cpu::new().facilities.contains(own.index));
    assert_eq!(own.requires, [REGISTERS]);
    // By its own name it brings the registers with it.
    let installed = facilities(&[FACILITY.into()]).unwrap();
    assert!(installed.set.contains(own.index));
    assert!(installed.set.contains(facility(REGISTERS)));
    assert_eq!(installed.with.to_vec(), [(REGISTERS, FACILITY)]);
    // Hercules' extension has the facility.
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
    // A CPU that was given the facility without the registers has
    // S/370's four, and another is a specification exception
    // (SA22-7201-08, p. 9-3).
    for text in [
        registers(LONG_ADD, 1, 0, 2),
        registers(SHORT_SUBTRACT, 0, 2, 8),
        storage(LONG_SUBTRACT, 0, 3),
    ] {
        let (_, mem, step) = exec(&text, |cpu, _| cpu.facilities.remove(facility(REGISTERS)));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    let (cpu, _, step) = exec(&registers(LONG_ADD, 4, 6, 2), |cpu, mem| {
        place(LONG_ADD, ONE, TWO, THREE)(cpu, mem);
        cpu.facilities.remove(facility(REGISTERS));
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), SEVEN);
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // X'B32D' is of the binary floating point and X'B33D' of the HFP
    // unnormalized extensions, X'B330' and X'B340' of others still: not
    // built, not installed here, or not assigned.
    for second in [0x2D, 0x30, 0x3D, 0x40] {
        let (cpu, _, step) = exec(&[0xB3, second, 0x40, 0x62], |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "B3{second:02X}"
        );
        others_unchanged(&cpu, &[], "an operation exception");
        let (cpu, _, step) = exec(&[0xED, 0x60, 0x30, 0x20, 0x40, second], |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "ED{second:02X}"
        );
        others_unchanged(&cpu, &[], "an operation exception");
    }
}
