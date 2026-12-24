//! z/Architecture's HFP-unnormalized-extensions facility on an S/370:
//! MULTIPLY AND ADD UNNORMALIZED (MAYLR, X'B338'; MAYR, X'B33A'; MAYHR,
//! X'B33C'; MAYL, X'ED38'; MAY, X'ED3A'; MAYH, X'ED3C') and MULTIPLY
//! UNNORMALIZED (MYLR, X'B339'; MYR, X'B33B'; MYHR, X'B33D'; MYL,
//! X'ED39'; MY, X'ED3B'; MYH, X'ED3D'), as SA22-7832-12 defines them
//! (pp. 18-20 to 18-23).
//!
//! What they compute is tested in `ferrite_arch::hfp`; here are the
//! decoding, the operands, the result's place, the condition code, the
//! exceptions, EXECUTE and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "hfp-unnormalized-extensions";
const REGISTERS: &str = "basic-floating-point-extensions";

/// The second parts of the operation codes: bit 7 is the
/// multiplication alone; bits 5 and 6 are B'00' for the low-order
/// part, B'01' for both parts and B'10' for the high-order part.
const ADD_LOW: u8 = 0x38;
const LOW: u8 = 0x39;
const ADD_BOTH: u8 = 0x3A;
const BOTH: u8 = 0x3B;
const ADD_HIGH: u8 = 0x3C;
const HIGH: u8 = 0x3D;
const CODES: [u8; 6] = [ADD_LOW, LOW, ADD_BOTH, BOTH, ADD_HIGH, HIGH];

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

/// Where the second operand of a storage form is: X'20'(,3).
const OPERAND: u64 = 0x3020;

const ONE: u64 = 0x4110_0000_0000_0000;
const TWO: u64 = 0x4120_0000_0000_0000;
const THREE: u64 = 0x4130_0000_0000_0000;
/// 2 * 3 and 2 * 3 + 1 with 28 digits that are not normalized: the
/// high-order and the low-order part.
const SIX: (u64, u64) = (0x4206_0000_0000_0000, 0x3400_0000_0000_0000);
const SEVEN: (u64, u64) = (0x4207_0000_0000_0000, 0x3400_0000_0000_0000);
/// 16^62, whose square has the characteristic 190, and 16^-65, whose
/// square has the characteristic -64.
const BIG: u64 = 0x7F10_0000_0000_0000;
const SMALL: u64 = 0x0010_0000_0000_0000;

/// What register `r` of the sixteen holds before: a number of its own.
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

/// Both forms of `code` with R1, with R3 and with the second operand
/// in register `r2` or at X'3020', and the length of each.
fn forms(code: u8, r1: usize, r3: usize, r2: usize) -> [(Vec<u8>, u32); 2] {
    [(registers(code, r1, r3, r2), 4), (storage(code, r1, r3), 6)]
}

/// Places the operands of [`forms`]: the first in register `r1`, the
/// third in `r3`, the second in `r2` and at X'3020'.
fn place(
    (r1, r3, r2): (usize, usize, usize),
    first: u64,
    second: u64,
    third: u64,
) -> impl FnOnce(&mut Cpu, &MainStorage) {
    move |cpu, mem| {
        cpu.set_fp_reg(r1, first);
        cpu.set_fp_reg(r3, third);
        cpu.set_fp_reg(r2, second);
        mem.write(OPERAND, &second.to_be_bytes()).unwrap();
    }
}

/// What the registers have after an instruction with `code` and R1
/// that came to the parts `high` and `low`: the register and its
/// content, one or two.
fn placed(code: u8, r1: usize, (high, low): (u64, u64)) -> Vec<(usize, u64)> {
    match code {
        ADD_BOTH | BOTH => vec![(r1 & !2, high), (r1 | 2, low)],
        ADD_HIGH | HIGH => vec![(r1, high)],
        _ => vec![(r1, low)],
    }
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

/// Every register is as it was, but those of `changed`, which have
/// what it says.
fn registers_are(cpu: &Cpu, changed: &[(usize, u64)], what: &str) {
    for r in 0..16 {
        let expected = changed
            .iter()
            .rev()
            .find(|(register, _)| *register == r)
            .map_or(before(r), |(_, content)| *content);
        assert_eq!(
            cpu.fp_reg(r),
            expected,
            "{what}: register {r}: {:016X} for {expected:016X}",
            cpu.fp_reg(r)
        );
    }
}

#[test]
fn the_product_and_the_sum_in_the_parts_that_the_code_names() {
    for code in CODES {
        let add = code & 1 == 0;
        let parts = if add { SEVEN } else { SIX };
        for (text, length) in forms(code, 4, 9, 2) {
            // 2 * 3, with 1 added to it by the six that add: the
            // second operand is 2, in register 2 or in storage, the
            // third is 3, in register 9.
            let (cpu, _, step) = exec(&text, place((4, 9, 2), ONE, TWO, THREE));
            assert_eq!(step, Step::Executed, "{text:02X?}");
            let mut expected = vec![(4, ONE), (9, THREE), (2, TWO)];
            expected.extend(placed(code, 4, parts));
            registers_are(&cpu, &expected, &format!("{text:02X?}"));
            assert_eq!(cpu.psw.address, 0x1000 + length);
        }
    }
    // The first operand is the one that is added, and only by the six
    // that add: 1 * 2 + 3 is 5, and 1 * 2 is 2.
    for code in CODES {
        let high = if code & 1 == 0 {
            0x4205_0000_0000_0000
        } else {
            0x4202_0000_0000_0000
        };
        for (text, _) in forms(code, 4, 9, 2) {
            let (cpu, _, _) = exec(&text, place((4, 9, 2), THREE, ONE, TWO));
            let mut expected = vec![(4, THREE), (9, TWO), (2, ONE)];
            expected.extend(placed(code, 4, (high, SIX.1)));
            registers_are(&cpu, &expected, &format!("{text:02X?}"));
        }
    }
}

#[test]
fn the_product_goes_to_a_pair_that_r1_must_name_by_its_lower_register() {
    for r1 in 0..16 {
        // The other operands are in registers of the other eight.
        let (r3, r2) = (r1 ^ 8, r1 ^ 8 ^ 2);
        for (text, length) in forms(BOTH, r1, r3, r2) {
            let (cpu, mem, step) = exec(&text, place((r1, r3, r2), ONE, TWO, THREE));
            let operands = [(r1, ONE), (r3, THREE), (r2, TWO)];
            if r1 & 2 == 0 {
                assert_eq!(step, Step::Executed, "{text:02X?}");
                let mut expected = operands.to_vec();
                expected.extend([(r1, SIX.0), (r1 + 2, SIX.1)]);
                registers_are(&cpu, &expected, &format!("{text:02X?}"));
            } else {
                // "The R1 field for MY and MYR must designate a valid
                // floating-point-register pair. Otherwise, a
                // specification exception is recognized."
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Specification),
                    "{text:02X?}"
                );
                assert_eq!(interruption(&mem), length << 16 | 0x0006, "{text:02X?}");
                assert_eq!(dxc(&mem), 0xEEEE_EEEE);
                registers_are(&cpu, &operands, &format!("{text:02X?}"));
            }
        }
    }
}

#[test]
fn the_sum_goes_to_the_pair_of_which_r1_names_either_register() {
    for r1 in 0..16 {
        let (r3, r2) = (r1 ^ 8, r1 ^ 8 ^ 2);
        for (text, _) in forms(ADD_BOTH, r1, r3, r2) {
            // "The first operand is located in the floating-point
            // register designated by the R1 field": 1 is there, and
            // the pair's other register has another number. The
            // high-order part goes to the lower-numbered register.
            let (cpu, mem, step) = exec(&text, place((r1, r3, r2), ONE, TWO, THREE));
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(dxc(&mem), 0xEEEE_EEEE);
            registers_are(
                &cpu,
                &[
                    (r3, THREE),
                    (r2, TWO),
                    (r1 & !2, SEVEN.0),
                    (r1 | 2, SEVEN.1),
                ],
                &format!("{text:02X?}"),
            );
        }
    }
}

#[test]
fn a_part_alone_goes_to_any_register() {
    for code in [ADD_LOW, LOW, ADD_HIGH, HIGH] {
        let parts = if code & 1 == 0 { SEVEN } else { SIX };
        for r1 in 0..16 {
            let (r3, r2) = (r1 ^ 8, r1 ^ 8 ^ 2);
            for (text, _) in forms(code, r1, r3, r2) {
                let (cpu, _, step) = exec(&text, place((r1, r3, r2), ONE, TWO, THREE));
                assert_eq!(step, Step::Executed, "{text:02X?}");
                let mut expected = vec![(r3, THREE), (r2, TWO)];
                expected.extend(placed(code, r1, parts));
                registers_are(&cpu, &expected, &format!("{text:02X?}"));
            }
        }
    }
}

#[test]
fn the_operands_are_read_before_the_result_is_placed() {
    // One register in all three fields: 2 * 2 is 4, and 2 * 2 + 2 is 6.
    let four = (0x4204_0000_0000_0000, SIX.1);
    for code in CODES {
        let parts = if code & 1 == 0 { SIX } else { four };
        let (cpu, _, step) = exec(&registers(code, 4, 4, 4), |cpu, _| cpu.set_fp_reg(4, TWO));
        assert_eq!(step, Step::Executed, "{code:02X}");
        let mut expected = vec![(4, TWO)];
        expected.extend(placed(code, 4, parts));
        registers_are(&cpu, &expected, &format!("{code:02X}"));
    }
    // The pair's higher register in all three fields, and the pair's
    // two registers as the factors.
    let (cpu, _, _) = exec(&registers(ADD_BOTH, 6, 6, 6), |cpu, _| {
        cpu.set_fp_reg(6, TWO)
    });
    registers_are(&cpu, &[(4, SIX.0), (6, SIX.1)], "MAYR 6,6,6");
    let (cpu, _, _) = exec(&registers(BOTH, 4, 4, 6), |cpu, _| {
        cpu.set_fp_reg(4, TWO);
        cpu.set_fp_reg(6, THREE);
    });
    registers_are(&cpu, &[(4, SIX.0), (6, SIX.1)], "MYR 4,4,6");
    let (cpu, _, _) = exec(&registers(ADD_BOTH, 7, 5, 7), |cpu, _| {
        cpu.set_fp_reg(5, THREE);
        cpu.set_fp_reg(7, TWO);
    });
    // 3 * 2 + 2.
    registers_are(
        &cpu,
        &[(5, 0x4208_0000_0000_0000), (7, SIX.1)],
        "MAYR 7,5,7",
    );
}

#[test]
fn the_signs_and_the_characteristics_of_the_two_parts() {
    // (-2) * 3 with nothing added: the product has its sign in both
    // parts, the sum too.
    for code in CODES {
        for (text, _) in forms(code, 4, 9, 2) {
            let (cpu, _, _) = exec(&text, place((4, 9, 2), 0, TWO | 1 << 63, THREE));
            let expected = placed(code, 4, (SIX.0 | 1 << 63, SIX.1 | 1 << 63));
            for (r, content) in expected {
                assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
            }
        }
    }
    // (-0) * 3: the product keeps the sign and the characteristics 1
    // and 115 over its zeros; the sum of zeros is positive.
    for code in CODES {
        let sign = if code & 1 == 0 { 0 } else { 1 << 63 };
        for (text, _) in forms(code, 4, 9, 2) {
            let (cpu, _, _) = exec(&text, place((4, 9, 2), 0, 1 << 63, THREE));
            let parts = (sign | 0x0100_0000_0000_0000, sign | 0x7300_0000_0000_0000);
            for (r, content) in placed(code, 4, parts) {
                assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
            }
        }
    }
    // 2 * 3 - 16^13 and 2 * 3 - 16^-33: the first operand lies to the
    // left and to the right of the product's 28 digits, and what the
    // 28 places of the exact difference have is placed.
    for (first, parts) in [
        (
            0xCE10_0000_0000_0000,
            (0xC2FA_0000_0000_0000, 0xB400_0000_0000_0000),
        ),
        (
            0xA010_0000_0000_0000,
            (0x4205_FFFF_FFFF_FFFF, 0x34FF_FFFF_FFFF_FFFF),
        ),
    ] {
        for code in [ADD_LOW, ADD_BOTH, ADD_HIGH] {
            for (text, _) in forms(code, 4, 9, 2) {
                let (cpu, _, _) = exec(&text, place((4, 9, 2), first, TWO, THREE));
                for (r, content) in placed(code, 4, parts) {
                    assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
                }
            }
        }
    }
}

#[test]
fn the_characteristics_wrap_and_nothing_is_an_exception() {
    // 16^62 squared has the characteristic 190, which is 62, and the
    // low-order part 48; 16^-65 squared has -64, which is 64, and 50,
    // and so has zero squared. No overflow, no underflow, and for the
    // zero no significance, whatever the PSW's masks are.
    for (factor, parts) in [
        (BIG, (0x3E01_0000_0000_0000, 0x3000_0000_0000_0000)),
        (SMALL, (0x4001_0000_0000_0000, 0x3200_0000_0000_0000)),
        (0, (0x4000_0000_0000_0000, 0x3200_0000_0000_0000)),
    ] {
        for mask in [0x0, 0xF] {
            for code in CODES {
                for (text, _) in forms(code, 4, 9, 2) {
                    let (cpu, mem, step) = exec(&text, |cpu, mem| {
                        place((4, 9, 2), 0, factor, factor)(cpu, mem);
                        cpu.psw.program_mask = mask;
                    });
                    assert_eq!(step, Step::Executed, "{text:02X?}");
                    assert_eq!(dxc(&mem), 0xEEEE_EEEE);
                    for (r, content) in placed(code, 4, parts) {
                        assert_eq!(cpu.fp_reg(r), content, "{text:02X?} {factor:016X}");
                    }
                }
            }
        }
    }
    // The first operand is compared with the characteristic that has
    // not wrapped: 16^62 times 16^3 has the characteristic 131, and
    // 15 * 16^62 lies four digits into its window; against the
    // characteristic 3 it would be far to the left.
    for code in [ADD_LOW, ADD_BOTH, ADD_HIGH] {
        for (text, _) in forms(code, 4, 9, 2) {
            let (cpu, _, step) = exec(&text, |cpu, mem| {
                place((4, 9, 2), 0x7FF0_0000_0000_0000, BIG, 0x4410_0000_0000_0000)(cpu, mem);
                cpu.psw.program_mask = 0xF;
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
            let parts = (0x0301_00F0_0000_0000, 0x7500_0000_0000_0000);
            for (r, content) in placed(code, 4, parts) {
                assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
            }
        }
    }
}

#[test]
fn the_condition_code_stays() {
    for code in CODES {
        for cc in 0..4 {
            for (text, _) in forms(code, 4, 9, 2) {
                let (cpu, _, step) = exec(&text, |cpu, mem| {
                    // A sum of zero and a negative product.
                    place((4, 9, 2), 0, u64::from(cc & 1) << 63, THREE)(cpu, mem);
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
        let parts = if code & 1 == 0 { SEVEN } else { SIX };
        // Bits 20-23 of the register form and bits 36-39 of the
        // storage form.
        let mut text = registers(code, 4, 9, 2);
        text[2] |= 0x0F;
        let (cpu, _, step) = exec(&text, place((4, 9, 2), ONE, TWO, THREE));
        assert_eq!(step, Step::Executed, "{text:02X?}");
        for (r, content) in placed(code, 4, parts) {
            assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
        }
        let mut text = storage(code, 4, 9);
        text[4] |= 0x0F;
        let (cpu, _, step) = exec(&text, place((4, 9, 2), ONE, TWO, THREE));
        assert_eq!(step, Step::Executed, "{text:02X?}");
        for (r, content) in placed(code, 4, parts) {
            assert_eq!(cpu.fp_reg(r), content, "{text:02X?}");
        }
    }
}

#[test]
fn the_storage_operand_has_an_index_and_needs_no_boundary() {
    for code in [ADD_LOW, LOW, ADD_BOTH, BOTH, ADD_HIGH, HIGH] {
        let parts = if code & 1 == 0 { SEVEN } else { SIX };
        // R1 4, R3 9, X'123'(5,3): eight bytes at X'3528'.
        let text = [0xED, 0x95, 0x31, 0x23, 0x40, code];
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            cpu.gpr[5] = 0x0405;
            cpu.set_fp_reg(4, ONE);
            cpu.set_fp_reg(9, THREE);
            mem.write(0x3528, &TWO.to_be_bytes()).unwrap();
        });
        assert_eq!(step, Step::Executed, "{code:02X}");
        for (r, content) in placed(code, 4, parts) {
            assert_eq!(cpu.fp_reg(r), content, "{code:02X}");
        }
        // The operand is fetched only.
        assert_eq!(mem.read_u32(0x3528).unwrap(), (TWO >> 32) as u32);
        // An operand beyond storage: an addressing exception, with
        // every register as it was.
        let (cpu, mem, step) = exec(&storage(code, 4, 9), |cpu, _| cpu.gpr[3] = 0x00FF_FF00);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{code:02X}");
        assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
        registers_are(&cpu, &[], "an addressing exception");
        // Its last byte alone is enough.
        let (cpu, _, step) = exec(&storage(code, 4, 9), |cpu, _| cpu.gpr[3] = 0xFFD9);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{code:02X}");
        registers_are(&cpu, &[], "an addressing exception");
    }
}

#[test]
fn without_the_control_bit_an_additional_register_is_a_data_exception_with_the_code_1() {
    let clear = |cpu: &mut Cpu, _: &MainStorage| cpu.cr[0] &= !AFP;
    let mut texts = Vec::new();
    for code in CODES {
        // In any field, one is enough.
        for (r1, r3, r2) in [(1, 0, 2), (0, 9, 2), (0, 2, 15), (5, 9, 13)] {
            texts.push((registers(code, r1, r3, r2), 4));
        }
        for (r1, r3) in [(1, 0), (0, 8), (13, 11)] {
            texts.push((storage(code, r1, r3), 6));
        }
    }
    // The pair of which R1 is the higher register.
    texts.push((registers(ADD_BOTH, 3, 0, 2), 4));
    texts.push((storage(ADD_BOTH, 15, 0), 6));
    for (text, length) in texts {
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(interruption(&mem), length << 16 | 0x0007, "{text:02X?}");
        assert_eq!(dxc(&mem), 0x0000_0001, "{text:02X?}");
        registers_are(&cpu, &[], "a data exception");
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
    // S/370's four need no bit, as a pair too, by either register.
    let mut texts = Vec::new();
    for code in CODES {
        texts.extend(forms(code, 4, 6, 2));
        texts.extend(forms(code, 0, 2, 4));
    }
    texts.extend(forms(ADD_BOTH, 2, 4, 6));
    texts.extend(forms(ADD_BOTH, 6, 0, 2));
    for (text, _) in texts {
        let (_, _, step) = exec(&text, clear);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // A pair that is none comes before the register: "if the
    // conditions for both a data exception and a specification
    // exception exist, it is unpredictable which exception is
    // reported" (SA22-7201-08, p. 9-3); the specification exception
    // by the model's choice.
    for text in [
        registers(BOTH, 2, 9, 6),
        registers(BOTH, 3, 0, 2),
        registers(BOTH, 15, 0, 2),
        storage(BOTH, 6, 9),
        storage(BOTH, 11, 0),
    ] {
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
        registers_are(&cpu, &[], "a specification exception");
    }
    // And before the operand in storage.
    let (_, _, step) = exec(&storage(BOTH, 6, 0), |cpu, _| cpu.gpr[3] = 0x00FF_FF00);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
}

#[test]
fn by_execute_and_in_the_problem_state() {
    // EX 0,X'40'(,3) of MYR 4,9,2 and of MAYL 4,9,X'20'(,3).
    let ex = [0x44, 0x00, 0x30, 0x40];
    let (cpu, _, step) = exec(&ex, |cpu, mem| {
        place((4, 9, 2), ONE, TWO, THREE)(cpu, mem);
        mem.write(0x3040, &registers(BOTH, 4, 9, 2)).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), SIX);
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&ex, |cpu, mem| {
        place((4, 9, 2), ONE | 1 << 63, TWO, THREE)(cpu, mem);
        mem.write(0x3040, &storage(ADD_LOW, 4, 9)).unwrap();
    });
    assert_eq!(step, Step::Executed);
    // 2 * 3 - 1 is 5, whose low-order part is zeros.
    assert_eq!(cpu.fp_reg(4), SIX.1);
    // An exception has EXECUTE's length.
    let (_, mem, step) = exec(&ex, |_, mem| {
        mem.write(0x3040, &storage(BOTH, 6, 9)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
    // The twelve are no privilege.
    for code in CODES {
        for (text, _) in forms(code, 4, 9, 2) {
            let (_, _, step) = exec(&text, |cpu, mem| {
                place((4, 9, 2), ONE, TWO, THREE)(cpu, mem);
                cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0]);
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for code in CODES {
        // A pair that is none too: the operation exception is first.
        for (text, length) in forms(code, 6, 9, 2) {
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
                            "hfp-multiply-add-subtract",
                        ] {
                            cpu.facilities.insert(facility(id));
                        }
                    }
                });
                assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
                assert_eq!(interruption(&mem), length << 16 | 0x0001);
                registers_are(&cpu, &[], "an operation exception");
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
        registers(BOTH, 1, 0, 2),
        registers(ADD_BOTH, 3, 0, 2),
        registers(LOW, 0, 2, 8),
        storage(ADD_HIGH, 0, 3),
    ] {
        let (_, mem, step) = exec(&text, |cpu, _| cpu.facilities.remove(facility(REGISTERS)));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    // The four make two pairs.
    let (cpu, _, step) = exec(&registers(ADD_BOTH, 6, 2, 0), |cpu, mem| {
        place((6, 2, 0), ONE, TWO, THREE)(cpu, mem);
        cpu.facilities.remove(facility(REGISTERS));
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), SEVEN);
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // X'B337' is of the HFP extensions and X'B33E' of HFP
    // multiply-and-add/subtract; X'ED30' and X'ED40' of others still:
    // not built, not installed here, or not assigned.
    for (first, second) in [(0xB3, 0x37), (0xB3, 0x3E), (0xED, 0x30), (0xED, 0x37)] {
        let text = if first == 0xB3 {
            vec![0xB3, second, 0x40, 0x92]
        } else {
            vec![0xED, 0x90, 0x30, 0x20, 0x40, second]
        };
        let (cpu, _, step) = exec(&text, |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "{first:02X}{second:02X}"
        );
        registers_are(&cpu, &[], "an operation exception");
    }
}
