//! ESA/390's HFP-extensions facility on an S/370: LPXR, LNXR, LTXR,
//! LCXR, LEXR, FIXR, CXR, LDER, LXDR, LXER, SQXR, MEER, FIER, FIDR,
//! CEFR, CDFR, CXFR (X'B3', two registers), CFER, CFDR, CFXR (X'B3',
//! with a modifier) and LDE, LXD, LXE, SQE, SQD, MEE (X'ED', an operand
//! in storage), as SA22-7201-08 and SA22-7832-12 define them (chapter
//! 18).
//!
//! What they compute is tested in `ferrite_arch::hfpx`; here are the
//! decoding, the operands, the result's place, the condition code, the
//! exceptions, EXECUTE and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "hfp-extensions";
const REGISTERS: &str = "basic-floating-point-extensions";

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

/// Where the second operand of a storage form is: X'20'(,3).
const OPERAND: u64 = 0x3020;

const ONE: u64 = 0x4110_0000_0000_0000;
const TWO: u64 = 0x4120_0000_0000_0000;
const FOUR: u64 = 0x4140_0000_0000_0000;
/// The low-order part of an extended number with the high-order
/// characteristic X'41' and no more digits.
const LOW: u64 = 0x3300_0000_0000_0000;
/// An extended number with a low-order part whose sign and
/// characteristic an instruction has to ignore, and what a result of
/// the same value has there.
const X: (u64, u64) = (0xC112_3456_789A_BCDE, 0x7AFE_DCBA_9876_5432);
const X_LOW: u64 = 0xB3FE_DCBA_9876_5432;

/// What floating-point register `r` holds before: a number of its own.
fn before(r: usize) -> u64 {
    0x4A00_0000_9876_54A0 | (r as u64) << 48 | r as u64
}

/// What general register `r` holds before.
fn general(r: usize) -> u32 {
    if r == 3 {
        0x3000
    } else {
        0xA5A5_0000 | r as u32
    }
}

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility and the registers it requires, with the control bit one
/// and the condition code 3; a program interruption leads to a
/// disabled wait at X'2000'. Locations 144-147 have X'EE'.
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
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[0] |= AFP;
    for r in 0..16 {
        cpu.set_fp_reg(r, before(r));
        cpu.gpr[r] = general(r);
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

/// R1,R2 behind X'B3' and the code.
fn rre(code: u8, r1: usize, r2: usize) -> Vec<u8> {
    vec![0xB3, code, 0x00, (r1 << 4 | r2) as u8]
}

/// R1,M3,R2 behind X'B3' and the code, the modifier in bits 16-19.
fn rrf(code: u8, r1: usize, m3: u8, r2: usize) -> Vec<u8> {
    vec![0xB3, code, m3 << 4, (r1 << 4 | r2) as u8]
}

/// R1,X'20'(,3) with the code in the sixth byte.
fn rxe(code: u8, r1: usize) -> Vec<u8> {
    vec![0xED, (r1 << 4) as u8, 0x30, 0x20, 0x00, code]
}

/// Places an extended number in the pair of register `r`.
fn pair(cpu: &mut Cpu, r: usize, x: (u64, u64)) {
    cpu.set_fp_reg(r, x.0);
    cpu.set_fp_reg(r + 2, x.1);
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

/// The condition code in the program old PSW.
fn old_cc(mem: &MainStorage) -> u32 {
    mem.read_u32(40).unwrap() >> 12 & 3
}

/// Every floating-point register is as it was, but those of `changed`,
/// and every general register but `gpr`, if one is named.
fn registers_are(cpu: &Cpu, changed: &[(usize, u64)], gpr: Option<(usize, u32)>, what: &str) {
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
        let expected = gpr
            .filter(|(register, _)| *register == r)
            .map_or(general(r), |(_, content)| content);
        assert_eq!(cpu.gpr[r], expected, "{what}: general register {r}");
    }
}

/// One form of each of the 26 with S/370's four registers, which is
/// executed whatever the registers hold but for a number less than
/// zero under a square root, and its length.
fn all() -> Vec<(Vec<u8>, u32)> {
    let mut texts = Vec::new();
    for code in [
        0x60u8, 0x61, 0x62, 0x63, 0x66, 0x67, 0x69, 0x24, 0x25, 0x26, 0x36, 0x37, 0x77, 0x7F,
    ] {
        texts.push((rre(code, 0, 4), 4));
    }
    for code in [0xB4u8, 0xB5, 0xB6] {
        texts.push((rre(code, 0, 5), 4));
    }
    for code in [0xB8u8, 0xB9, 0xBA] {
        texts.push((rrf(code, 5, 0, 4), 4));
    }
    for code in [0x24u8, 0x25, 0x26, 0x34, 0x35, 0x37] {
        texts.push((rxe(code, 0), 6));
    }
    assert_eq!(texts.len(), 26);
    texts
}

#[test]
fn the_sign_of_an_extended_number_and_the_condition_code() {
    // LPXR, LNXR, LTXR and LCXR of -1.123..., whose low-order part is
    // made anew, and of the same with the sign off.
    for (code, negative, positive) in [
        (0x60u8, (false, 2), (false, 2)),
        (0x61, (true, 1), (true, 1)),
        (0x62, (true, 1), (false, 2)),
        (0x63, (false, 2), (true, 1)),
    ] {
        for (source, (sign, cc)) in [(X, negative), ((X.0 & !(1 << 63), X.1), positive)] {
            let sign = u64::from(sign) << 63;
            let result = (X.0 & !(1 << 63) | sign, X_LOW & !(1 << 63) | sign);
            // To another pair, to an additional one, and in place.
            for r1 in [0, 9, 4] {
                let (cpu, _, step) = exec(&rre(code, r1, 4), |cpu, _| pair(cpu, 4, source));
                assert_eq!(step, Step::Executed, "{code:02X}");
                registers_are(
                    &cpu,
                    &[
                        (4, source.0),
                        (6, source.1),
                        (r1, result.0),
                        (r1 + 2, result.1),
                    ],
                    None,
                    &format!("{code:02X} {r1}"),
                );
                assert_eq!(cpu.psw.cc, cc, "{code:02X}");
                assert_eq!(cpu.psw.address, 0x1004);
            }
        }
        // A fraction of zero: a true zero with the sign that the
        // instruction gives, and the condition code 0.
        for high in [0xC100_0000_0000_0000u64, 0x4100_0000_0000_0000] {
            let (cpu, _, _) = exec(&rre(code, 0, 4), |cpu, _| {
                pair(cpu, 4, (high, 0x7F00_0000_0000_0000));
            });
            let minus = match code {
                0x60 => false,
                0x61 => true,
                0x62 => high >> 63 != 0,
                _ => high >> 63 == 0,
            };
            let zero = u64::from(minus) << 63;
            assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (zero, zero), "{code:02X}");
            assert_eq!(cpu.psw.cc, 0, "{code:02X}");
        }
    }
}

#[test]
fn a_register_that_is_no_pair_is_a_specification_exception() {
    // Each field that names an extended operand.
    for text in [
        rre(0x60, 2, 4),
        rre(0x60, 0, 6),
        rre(0x61, 6, 4),
        rre(0x61, 4, 2),
        rre(0x62, 3, 4),
        rre(0x62, 0, 7),
        rre(0x63, 10, 4),
        rre(0x63, 0, 15),
        rre(0x66, 0, 6),
        rre(0x67, 2, 4),
        rre(0x67, 0, 6),
        rre(0x69, 2, 4),
        rre(0x69, 0, 6),
        rre(0x25, 2, 4),
        rre(0x26, 6, 4),
        rre(0x36, 2, 4),
        rre(0x36, 0, 6),
        rre(0xB6, 2, 5),
        rrf(0xBA, 5, 0, 6),
        rxe(0x25, 2),
        rxe(0x26, 14),
    ] {
        let length = text.len() as u32;
        let (cpu, mem, step) = exec(&text, |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(interruption(&mem), length << 16 | 0x0006, "{text:02X?}");
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
        registers_are(&cpu, &[], None, "a specification exception");
        assert_eq!(old_cc(&mem), 3);
    }
    // A short or a long operand is in any register, and so is the
    // result of the like.
    for text in [
        rre(0x66, 2, 4),
        rre(0x66, 15, 4),
        rre(0x25, 0, 6),
        rre(0x26, 0, 15),
        rre(0x24, 2, 6),
        rre(0x77, 6, 2),
        rre(0x7F, 3, 7),
        rre(0x37, 2, 6),
        rre(0xB4, 2, 5),
        rre(0xB5, 6, 5),
        rrf(0xB8, 5, 0, 6),
        rrf(0xB9, 5, 0, 2),
        rxe(0x24, 2),
        rxe(0x34, 6),
        rxe(0x35, 15),
        rxe(0x37, 2),
    ] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn an_extended_number_rounded_to_a_short_one() {
    // LEXR 2,4: the left half of register 2, by the 25th bit of the
    // fraction; the right half stays.
    let right = before(2) & 0xFFFF_FFFF;
    for (source, short) in [
        ((0x4112_3456_8000_0000u64, 0u64), 0x4112_3457u64),
        ((0x4112_3456_7FFF_FFFF, 0x00FF_FFFF_FFFF_FFFF), 0x4112_3456),
        ((0x41FF_FFFF_8000_0000, 0), 0x4210_0000),
        ((0xC100_0000_0000_0000, 0x7F00_0000_0000_0000), 0xC100_0000),
    ] {
        let (cpu, _, step) = exec(&rre(0x66, 2, 4), |cpu, _| pair(cpu, 4, source));
        assert_eq!(step, Step::Executed);
        registers_are(
            &cpu,
            &[(4, source.0), (6, source.1), (2, short << 32 | right)],
            None,
            "LEXR",
        );
        assert_eq!(cpu.psw.cc, 3);
    }
    // The carry at the characteristic 127: the result with a
    // characteristic 128 too small, and the exponent overflow.
    let (cpu, mem, step) = exec(&rre(0x66, 2, 4), |cpu, _| {
        pair(cpu, 4, (0xFFFF_FFFF_8000_0000, 0));
    });
    assert_eq!(step, Step::ProgramInterruption(P::ExponentOverflow));
    assert_eq!(interruption(&mem), 4 << 16 | 0x000C);
    assert_eq!(cpu.fp_reg(2), 0x8010_0000 << 32 | right);
}

#[test]
fn the_integer_of_a_number_in_the_three_formats() {
    // FIDR, FIER and FIXR of 123456.789, of -0.5 and of a number that
    // is not normalized.
    for (source, long, short) in [
        (
            0x451E_240C_9FBE_76C9u64,
            0x451E_2400_0000_0000u64,
            0x451E_2400u64,
        ),
        (0xC080_0000_0000_0000, 0, 0),
        (0x4300_1800_0000_0000, ONE, 0x4110_0000),
    ] {
        let (cpu, _, step) = exec(&rre(0x7F, 0, 4), |cpu, _| cpu.set_fp_reg(4, source));
        assert_eq!(step, Step::Executed);
        registers_are(&cpu, &[(4, source), (0, long)], None, "FIDR");
        let (cpu, _, _) = exec(&rre(0x77, 0, 4), |cpu, _| cpu.set_fp_reg(4, source));
        let right = before(0) & 0xFFFF_FFFF;
        registers_are(&cpu, &[(4, source), (0, short << 32 | right)], None, "FIER");
        let (cpu, _, _) = exec(&rre(0x67, 0, 4), |cpu, _| {
            pair(cpu, 4, (source, 0x7A00_0000_0000_0001));
        });
        let low = if long == 0 {
            0
        } else {
            ((long >> 56) - 14) << 56 | long & 1 << 63
        };
        registers_are(
            &cpu,
            &[(4, source), (6, 0x7A00_0000_0000_0001), (0, long), (2, low)],
            None,
            "FIXR",
        );
        assert_eq!(cpu.psw.cc, 3);
    }
    // FIXR with the integer's end in the low-order part, to an
    // additional pair.
    let (cpu, _, _) = exec(&rre(0x67, 13, 4), |cpu, _| {
        pair(cpu, 4, (0x4F12_3456_789A_BCDE, 0x41F0_0000_0000_0008));
    });
    assert_eq!(
        (cpu.fp_reg(13), cpu.fp_reg(15)),
        (0x4F12_3456_789A_BCDE, 0x41F0_0000_0000_0000)
    );
}

#[test]
fn extended_numbers_compared() {
    let one = (ONE, 0u64);
    for (first, second, cc) in [
        (one, one, 0),
        (one, (TWO, 0), 1),
        ((TWO, 0), one, 2),
        ((ONE | 1 << 63, 0), one, 1),
        // The low-order part's digits count; its sign and
        // characteristic do not.
        ((ONE, 1), (ONE, 2), 1),
        ((ONE, 0xFF00_0000_0000_0001), (ONE, 1), 0),
        ((0xC500_0000_0000_0000, 0x7F00_0000_0000_0000), (0, 0), 0),
    ] {
        let (cpu, _, step) = exec(&rre(0x69, 0, 4), |cpu, _| {
            pair(cpu, 0, first);
            pair(cpu, 4, second);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.psw.cc, cc, "{first:X?} {second:X?}");
        registers_are(
            &cpu,
            &[(0, first.0), (2, first.1), (4, second.0), (6, second.1)],
            None,
            "CXR",
        );
    }
    // Additional pairs, and a number with itself.
    let (cpu, _, _) = exec(&rre(0x69, 9, 13), |cpu, _| {
        pair(cpu, 9, (TWO, 0));
        pair(cpu, 13, one);
    });
    assert_eq!(cpu.psw.cc, 2);
    let (cpu, _, _) = exec(&rre(0x69, 8, 8), |_, _| ());
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn a_number_lengthened_from_a_register_and_from_storage() {
    // The source is a short number with other things beside it, or a
    // long one; the results by the source's sign and characteristic.
    for (source, zero) in [
        (0xC112_3456_789A_BCDEu64, false),
        (0xC100_0000_0000_0000, true),
    ] {
        let short = source & 0xFFFF_FFFF_0000_0000;
        let low = if zero {
            1 << 63
        } else {
            0xB300_0000_0000_0000u64
        };
        let high = |v: u64| if zero { 1u64 << 63 } else { v };
        let place = |cpu: &mut Cpu, mem: &MainStorage| {
            cpu.set_fp_reg(4, source);
            mem.write(OPERAND, &source.to_be_bytes()).unwrap();
        };
        // LDER and LDE keep a zero's characteristic.
        for text in [rre(0x24, 3, 4), rxe(0x24, 3)] {
            let (cpu, _, step) = exec(&text, place);
            assert_eq!(step, Step::Executed, "{text:02X?}");
            registers_are(&cpu, &[(4, source), (3, short)], None, "LDER, LDE");
        }
        // LXDR and LXD, LXER and LXE, to S/370's and to an additional
        // pair.
        for r1 in [0, 13] {
            for (text, value) in [
                (rre(0x25, r1, 4), source),
                (rxe(0x25, r1), source),
                (rre(0x26, r1, 4), short),
                (rxe(0x26, r1), short),
            ] {
                let (cpu, _, step) = exec(&text, place);
                assert_eq!(step, Step::Executed, "{text:02X?}");
                registers_are(
                    &cpu,
                    &[(4, source), (r1, high(value)), (r1 + 2, low)],
                    None,
                    &format!("{text:02X?}"),
                );
                assert_eq!(cpu.psw.cc, 3);
                assert_eq!(cpu.psw.address, 0x1000 + text.len() as u32);
            }
        }
    }
    // In place: LXDR 4,4 and LXER 4,6.
    let (cpu, _, _) = exec(&rre(0x25, 4, 4), |cpu, _| cpu.set_fp_reg(4, ONE));
    registers_are(&cpu, &[(4, ONE), (6, LOW)], None, "LXDR 4,4");
    let (cpu, _, _) = exec(&rre(0x26, 4, 6), |cpu, _| cpu.set_fp_reg(6, TWO | 0xFFFF));
    registers_are(&cpu, &[(4, TWO), (6, LOW)], None, "LXER 4,6");
}

/// The low-order part that belongs to a long result as the high-order
/// part of an extended one without more digits.
fn low_of(long: u64) -> u64 {
    if long & 0x00FF_FFFF_FFFF_FFFF == 0 {
        long & 1 << 63
    } else {
        long & 1 << 63 | ((long >> 56 & 0x7F).wrapping_sub(14) & 0x7F) << 56
    }
}

#[test]
fn the_square_roots_of_the_facility() {
    // SQXR: the root of 4, to S/370's and to an additional pair; the
    // low-order part's sign and characteristic are ignored.
    let source = (FOUR, 0xFF00_0000_0000_0000);
    for r1 in [0, 9] {
        let (cpu, _, step) = exec(&rre(0x36, r1, 4), |cpu, _| pair(cpu, 4, source));
        assert_eq!(step, Step::Executed);
        registers_are(
            &cpu,
            &[(4, source.0), (6, source.1), (r1, TWO), (r1 + 2, LOW)],
            None,
            "SQXR",
        );
        assert_eq!(cpu.psw.cc, 3);
    }
    let (cpu, _, _) = exec(&rre(0x36, 0, 4), |cpu, _| pair(cpu, 4, (TWO, 0)));
    assert_eq!(
        (cpu.fp_reg(0), cpu.fp_reg(2)),
        (0x4116_A09E_667F_3BCC, 0x3390_8B2F_B136_6EA9)
    );
    // SQD and SQE: the operand in storage, eight bytes or four.
    let place = |v: u64| {
        move |_: &mut Cpu, mem: &MainStorage| mem.write(OPERAND, &v.to_be_bytes()).unwrap()
    };
    let (cpu, _, step) = exec(&rxe(0x35, 9), place(FOUR));
    assert_eq!(step, Step::Executed);
    registers_are(&cpu, &[(9, TWO)], None, "SQD");
    let (cpu, _, _) = exec(&rxe(0x35, 0), place(TWO));
    assert_eq!(cpu.fp_reg(0), 0x4116_A09E_667F_3BCD);
    let (cpu, _, step) = exec(&rxe(0x34, 2), place(FOUR | 0xFFFF_FFFF));
    assert_eq!(step, Step::Executed);
    let right = before(2) & 0xFFFF_FFFF;
    registers_are(&cpu, &[(2, TWO & !0xFFFF_FFFF | right)], None, "SQE");
    assert_eq!(cpu.psw.address, 0x1006);
    // A zero of either sign is the positive true zero.
    let (cpu, _, _) = exec(&rre(0x36, 0, 4), |cpu, _| {
        pair(cpu, 4, (0xC100_0000_0000_0000, 0x7F00_0000_0000_0000));
    });
    assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (0, 0));
    // A number less than zero: the HFP-square-root exception, and
    // nothing is changed.
    let minus = FOUR | 1 << 63;
    for text in [rre(0x36, 0, 4), rxe(0x35, 0), rxe(0x34, 0)] {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            pair(cpu, 4, (minus, 0));
            mem.write(OPERAND, &minus.to_be_bytes()).unwrap();
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::SquareRoot),
            "{text:02X?}"
        );
        assert_eq!(interruption(&mem), (text.len() as u32) << 16 | 0x001D);
        registers_are(&cpu, &[(4, minus), (6, 0)], None, "a square root exception");
    }
}

#[test]
fn short_numbers_multiplied_to_a_short_product() {
    // 2 * 3: the registers' right halves stay, the second operand's is
    // no part of it.
    let run = |a: u64, b: u64, mask: u8| {
        [rre(0x37, 0, 4), rxe(0x37, 0)].map(|text| {
            exec(&text, |cpu, mem| {
                cpu.set_fp_reg(0, a);
                cpu.set_fp_reg(4, b);
                mem.write(OPERAND, &b.to_be_bytes()).unwrap();
                cpu.psw.program_mask = mask;
            })
        })
    };
    let (a, b) = (0x4120_0000_1234_5678u64, 0x4130_0000_9ABC_DEF0u64);
    for (cpu, _, step) in run(a, b, 0) {
        assert_eq!(step, Step::Executed);
        registers_are(
            &cpu,
            &[(4, b), (0, 0x4160_0000_1234_5678)],
            None,
            "MEER, MEE",
        );
        assert_eq!(cpu.psw.cc, 3);
    }
    // A zero is the positive true zero, with the significance mask
    // too.
    for (cpu, _, step) in run(0xC100_0000_1234_5678, b, 0x1) {
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fp_reg(0), 0x0000_0000_1234_5678);
    }
    // An exponent overflow places the result and interrupts.
    let big = 0x7F10_0000_1234_5678u64;
    for (length, (cpu, mem, step)) in [4u32, 6].into_iter().zip(run(big, big, 0)) {
        assert_eq!(step, Step::ProgramInterruption(P::ExponentOverflow));
        assert_eq!(interruption(&mem), length << 16 | 0x000C);
        assert_eq!(cpu.fp_reg(0), 0x3D10_0000_1234_5678);
    }
    // An exponent underflow follows the mask.
    let small = 0x0010_0000_1234_5678u64;
    for (cpu, _, step) in run(small, small, 0x1) {
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fp_reg(0), 0x0000_0000_1234_5678);
        assert_eq!(cpu.psw.cc, 3);
    }
    for (length, (cpu, mem, step)) in [4u32, 6].into_iter().zip(run(small, small, 0x2)) {
        assert_eq!(step, Step::ProgramInterruption(P::ExponentUnderflow));
        assert_eq!(interruption(&mem), length << 16 | 0x000D);
        assert_eq!(cpu.fp_reg(0), 0x3F10_0000_1234_5678);
    }
}

#[test]
fn a_general_register_as_an_hfp_number() {
    for (value, short, long) in [
        (0u32, 0u64, 0u64),
        (1, 0x4110_0000, ONE),
        (0xFFFF_FFFF, 0xC110_0000, ONE | 1 << 63),
        (0x7FFF_FFFF, 0x487F_FFFF, 0x487F_FFFF_FF00_0000),
        (0x8000_0000, 0xC880_0000, 0xC880_0000_0000_0000),
        (0x0100_0001, 0x4710_0000, 0x4710_0000_1000_0000),
    ] {
        // The second operand is a general register, any of them.
        for r2 in [5usize, 0, 15] {
            let set = |cpu: &mut Cpu, _: &MainStorage| cpu.gpr[r2] = value;
            let (cpu, _, step) = exec(&rre(0xB4, 2, r2), set);
            assert_eq!(step, Step::Executed);
            let right = before(2) & 0xFFFF_FFFF;
            registers_are(&cpu, &[(2, short << 32 | right)], Some((r2, value)), "CEFR");
            let (cpu, _, _) = exec(&rre(0xB5, 9, r2), set);
            registers_are(&cpu, &[(9, long)], Some((r2, value)), "CDFR");
            let (cpu, _, _) = exec(&rre(0xB6, 13, r2), set);
            registers_are(
                &cpu,
                &[(13, long), (15, low_of(long))],
                Some((r2, value)),
                "CXFR",
            );
            assert_eq!(cpu.psw.cc, 3);
        }
    }
}

#[test]
fn an_hfp_number_as_a_general_register() {
    // 2.5 and -2.5 by each modifier, in the three formats.
    let junk = 0xFF00_0000_0000_0000u64;
    for (m3, plus, minus) in [
        (0u8, 2i32, -2i32),
        (1, 3, -3),
        (4, 2, -2),
        (5, 2, -2),
        (6, 3, -2),
        (7, 2, -3),
    ] {
        for (source, value, cc) in [
            (0x4128_0000_0000_0000u64, plus, 2),
            (0xC128_0000_0000_0000, minus, 1),
        ] {
            for code in [0xB8u8, 0xB9, 0xBA] {
                let (cpu, _, step) =
                    exec(&rrf(code, 5, m3, 4), |cpu, _| pair(cpu, 4, (source, junk)));
                assert_eq!(step, Step::Executed, "{code:02X} {m3}");
                registers_are(
                    &cpu,
                    &[(4, source), (6, junk)],
                    Some((5, value as u32)),
                    &format!("{code:02X} {m3}"),
                );
                assert_eq!(cpu.psw.cc, cc, "{code:02X} {m3}");
            }
        }
    }
    // A zero has the code 0; a number out of the range the greatest
    // of its sign and the code 3. The result is in any general
    // register.
    for (source, value, cc) in [
        (0xC500_0000_0000_0000u64, 0u32, 0),
        (0x4880_0000_0000_0000, 0x7FFF_FFFF, 3),
        (0xC880_0000_0100_0000, 0x8000_0000, 3),
        (0xC880_0000_0000_0000, 0x8000_0000, 1),
    ] {
        for r1 in [0usize, 15] {
            for code in [0xB8u8, 0xB9, 0xBA] {
                let (cpu, _, step) = exec(&rrf(code, r1, 0, 4), |cpu, _| {
                    pair(cpu, 4, (source, 0));
                    cpu.psw.program_mask = 0xF;
                });
                assert_eq!(step, Step::Executed);
                // -2^31 - 1 has more digits than a short number.
                let short = code == 0xB8 && source == 0xC880_0000_0100_0000;
                assert_eq!(cpu.gpr[r1], value, "{code:02X} {source:016X}");
                assert_eq!(cpu.psw.cc, if short { 1 } else { cc });
            }
        }
    }
    // A modifier that is none: a specification exception, before the
    // register is looked at.
    for m3 in [2u8, 3, 8, 9, 15] {
        for code in [0xB8u8, 0xB9, 0xBA] {
            for clear in [false, true] {
                let (cpu, mem, step) = exec(&rrf(code, 5, m3, 9), |cpu, _| {
                    if clear {
                        cpu.cr[0] &= !AFP;
                    }
                });
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Specification),
                    "{code:02X} {m3}"
                );
                assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
                assert_eq!(dxc(&mem), 0xEEEE_EEEE);
                registers_are(&cpu, &[], None, "a specification exception");
                assert_eq!(old_cc(&mem), 3);
            }
        }
    }
    // Bits 20-23 are no part of the modifier.
    let (cpu, _, step) = exec(&[0xB3, 0xB9, 0x1F, 0x54], |cpu, _| {
        cpu.set_fp_reg(4, 0x4128_0000_0000_0000);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.gpr[5], 3);
}

#[test]
fn a_general_register_that_is_placed_is_a_per_event() {
    // PER's general-register-alteration event for register 5.
    let per = |text: &[u8]| {
        exec(text, |cpu, _| {
            cpu.set_fp_reg(4, 0x4128_0000_0000_0000);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x1000_0400;
        })
    };
    for code in [0xB8u8, 0xB9, 0xBA] {
        let (cpu, mem, step) = per(&rrf(code, 5, 0, 4));
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{code:02X}");
        assert_eq!(cpu.gpr[5], 2);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{code:02X}");
        // Another register is none.
        let (cpu, _, step) = per(&rrf(code, 6, 0, 4));
        assert_eq!((step, cpu.gpr[6]), (Step::Executed, 2), "{code:02X}");
    }
    // A register that gets what it held is replaced all the same.
    let (_, _, step) = exec(&rrf(0xB9, 5, 0, 4), |cpu, _| {
        cpu.set_fp_reg(4, 0x4128_0000_0000_0000);
        cpu.gpr[5] = 2;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x1000_0400;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    // The others place no general register: CONVERT FROM FIXED reads
    // one.
    for text in [
        rre(0xB4, 0, 5),
        rre(0xB5, 0, 5),
        rre(0xB6, 0, 5),
        rre(0x62, 0, 4),
    ] {
        let (_, _, step) = per(&text);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

/// Whether the instruction of `text` sets the condition code.
fn sets_the_code(text: &[u8]) -> bool {
    text[0] == 0xB3 && matches!(text[1], 0x60..=0x63 | 0x69 | 0xB8..=0xBA)
}

#[test]
fn the_condition_code_stays_for_those_that_do_not_set_it() {
    let mut stay = 0;
    for (text, _) in all() {
        if sets_the_code(&text) {
            continue;
        }
        stay += 1;
        for cc in 0..4 {
            let (cpu, _, step) = exec(&text, |cpu, _| cpu.psw.cc = cc);
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!(cpu.psw.cc, cc, "{text:02X?}");
        }
    }
    assert_eq!(stay, 18);
}

#[test]
fn the_bits_that_are_no_field_are_ignored() {
    for (text, _) in all() {
        // Bits 16-23 of the forms with two registers, bits 20-23 of
        // those with a modifier, bits 32-39 of those with storage.
        let mut ones = text.clone();
        match (text[0], text[1]) {
            (0xB3, 0xB8..=0xBA) => ones[2] |= 0x0F,
            (0xB3, _) => ones[2] = 0xFF,
            _ => ones[4] = 0xFF,
        }
        assert_ne!(ones, text);
        let place = |cpu: &mut Cpu, mem: &MainStorage| {
            pair(cpu, 4, (0x4128_0000_0000_0000, 0x7F00_0000_0000_0001));
            mem.write(OPERAND, &FOUR.to_be_bytes()).unwrap();
        };
        let ((a, _, step_a), (b, _, step_b)) = (exec(&text, place), exec(&ones, place));
        assert_eq!(
            (step_a, step_b),
            (Step::Executed, Step::Executed),
            "{text:02X?}"
        );
        for r in 0..16 {
            assert_eq!(a.fp_reg(r), b.fp_reg(r), "{text:02X?}");
            assert_eq!(a.gpr[r], b.gpr[r], "{text:02X?}");
        }
        assert_eq!(a.psw.cc, b.psw.cc, "{text:02X?}");
    }
}

#[test]
fn the_storage_operand_has_an_index_and_needs_no_boundary() {
    for code in [0x24u8, 0x25, 0x26, 0x34, 0x35, 0x37] {
        // R1 0, X'123'(5,3): at X'3528', and the same at X'3020'.
        let indexed = [0xED, 0x05, 0x31, 0x23, 0x00, code];
        let (a, mem, step) = exec(&indexed, |cpu, mem| {
            cpu.gpr[5] = 0x0405;
            mem.write(0x3528, &FOUR.to_be_bytes()).unwrap();
        });
        assert_eq!(step, Step::Executed, "{code:02X}");
        let (b, _, _) = exec(&rxe(code, 0), |_, mem| {
            mem.write(OPERAND, &FOUR.to_be_bytes()).unwrap();
        });
        assert_eq!(
            (a.fp_reg(0), a.fp_reg(2)),
            (b.fp_reg(0), b.fp_reg(2)),
            "{code:02X}"
        );
        assert_ne!(a.fp_reg(0), before(0), "{code:02X}");
        // The operand is fetched only.
        assert_eq!(mem.read_u32(0x3528).unwrap(), (FOUR >> 32) as u32);
        // An operand beyond storage: an addressing exception, with
        // every register as it was.
        let (cpu, mem, step) = exec(&rxe(code, 0), |cpu, _| cpu.gpr[3] = 0x00FF_FF00);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{code:02X}");
        assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
        assert_eq!(cpu.fp_reg(0), before(0));
        // The last four bytes of storage are a short operand, and no
        // long one.
        let (_, _, step) = exec(&rxe(code, 0), |cpu, _| cpu.gpr[3] = 0xFFDC);
        let long = matches!(code, 0x25 | 0x35);
        assert_eq!(
            step,
            if long {
                Step::ProgramInterruption(P::Addressing)
            } else {
                Step::Executed
            },
            "{code:02X}"
        );
    }
}

#[test]
fn without_the_control_bit_an_additional_register_is_a_data_exception_with_the_code_1() {
    let clear = |cpu: &mut Cpu, _: &MainStorage| cpu.cr[0] &= !AFP;
    // An additional register in each field that names a
    // floating-point register.
    let texts = [
        rre(0x60, 1, 4),
        rre(0x61, 0, 5),
        rre(0x62, 8, 0),
        rre(0x63, 0, 12),
        rre(0x66, 9, 4),
        rre(0x66, 0, 13),
        rre(0x67, 1, 0),
        rre(0x67, 0, 9),
        rre(0x69, 5, 0),
        rre(0x69, 0, 9),
        rre(0x24, 1, 0),
        rre(0x24, 0, 3),
        rre(0x25, 5, 0),
        rre(0x25, 0, 7),
        rre(0x26, 8, 0),
        rre(0x26, 0, 11),
        rre(0x36, 9, 0),
        rre(0x36, 0, 13),
        rre(0x37, 3, 0),
        rre(0x37, 0, 5),
        rre(0x77, 7, 0),
        rre(0x77, 0, 10),
        rre(0x7F, 14, 0),
        rre(0x7F, 0, 10),
        rre(0xB4, 1, 5),
        rre(0xB5, 15, 5),
        rre(0xB6, 12, 5),
        rrf(0xB8, 5, 0, 1),
        rrf(0xB9, 5, 0, 14),
        rrf(0xBA, 5, 0, 13),
        rxe(0x24, 1),
        rxe(0x25, 9),
        rxe(0x26, 5),
        rxe(0x34, 3),
        rxe(0x35, 11),
        rxe(0x37, 15),
    ];
    for text in texts {
        let length = text.len() as u32;
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(interruption(&mem), length << 16 | 0x0007, "{text:02X?}");
        assert_eq!(dxc(&mem), 0x0000_0001, "{text:02X?}");
        registers_are(&cpu, &[], None, "a data exception");
        assert_eq!(old_cc(&mem), 3);
        // With the bit it is executed.
        let (_, mem, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    // The register comes before the operand in storage.
    for code in [0x24u8, 0x25, 0x26, 0x34, 0x35, 0x37] {
        let (_, mem, step) = exec(&rxe(code, 9), |cpu, _| {
            cpu.cr[0] &= !AFP;
            cpu.gpr[3] = 0x00FF_FF00;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{code:02X}");
        assert_eq!(dxc(&mem), 1);
    }
    // S/370's four need no bit, and a general register is none of the
    // sixteen.
    for (text, _) in all() {
        let (_, _, step) = exec(&text, clear);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    for text in [
        rre(0xB4, 0, 9),
        rre(0xB5, 2, 15),
        rre(0xB6, 4, 1),
        rrf(0xB8, 9, 0, 4),
        rrf(0xBA, 15, 0, 0),
    ] {
        let (_, _, step) = exec(&text, clear);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // A register that is no pair comes before one that is not
    // allowed: "it is unpredictable which exception is reported"
    // (SA22-7201-08, p. 9-3); the specification exception by the
    // model's choice.
    for text in [
        rre(0x62, 2, 9),
        rre(0x66, 3, 6),
        rre(0x25, 2, 9),
        rre(0x69, 11, 0),
        rxe(0x26, 7),
    ] {
        let (_, mem, step) = exec(&text, clear);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
}

#[test]
fn by_execute_and_in_the_problem_state() {
    // EX 0,X'40'(,3) of LTXR 0,4 and of LXD 0,X'20'(,3).
    let ex = [0x44, 0x00, 0x30, 0x40];
    let (cpu, _, step) = exec(&ex, |cpu, mem| {
        pair(cpu, 4, X);
        mem.write(0x3040, &rre(0x62, 0, 4)).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (X.0, X_LOW));
    assert_eq!(cpu.psw.cc, 1);
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&ex, |_, mem| {
        mem.write(OPERAND, &ONE.to_be_bytes()).unwrap();
        mem.write(0x3040, &rxe(0x25, 0)).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (ONE, LOW));
    // An exception has EXECUTE's length.
    let (_, mem, step) = exec(&ex, |_, mem| {
        mem.write(OPERAND, &(FOUR | 1 << 63).to_be_bytes()).unwrap();
        mem.write(0x3040, &rxe(0x35, 0)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::SquareRoot));
    assert_eq!(interruption(&mem), 4 << 16 | 0x001D);
    // The 26 are no privilege.
    for (text, _) in all() {
        let (_, _, step) = exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for (text, length) in all() {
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
                        "hfp-unnormalized-extensions",
                    ] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            registers_are(&cpu, &[], None, "an operation exception");
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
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
        rre(0x7F, 1, 0),
        rre(0x62, 0, 8),
        rrf(0xB9, 5, 0, 3),
        rxe(0x24, 9),
    ] {
        let (_, mem, step) = exec(&text, |cpu, _| cpu.facilities.remove(facility(REGISTERS)));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    for (text, _) in all() {
        let (_, _, step) = exec(&text, |cpu, _| cpu.facilities.remove(facility(REGISTERS)));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // Codes between the facility's that it does not have: of the
    // binary floating point, of z/Architecture alone, or not assigned.
    for second in [0x27u8, 0x35, 0x64, 0x65, 0x68, 0x6A, 0x76, 0x78, 0xB7, 0xBB] {
        let (cpu, _, step) = exec(&[0xB3, second, 0x00, 0x04], |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "B3{second:02X}"
        );
        registers_are(&cpu, &[], None, "an operation exception");
    }
    for sixth in [0x23u8, 0x27, 0x33, 0x36, 0x3E] {
        let (cpu, _, step) = exec(&[0xED, 0x00, 0x30, 0x20, 0x00, sixth], |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "ED{sixth:02X}"
        );
        registers_are(&cpu, &[], None, "an operation exception");
    }
}
