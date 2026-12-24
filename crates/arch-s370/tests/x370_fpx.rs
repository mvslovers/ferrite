//! z/Architecture's floating-point extension on an S/370, as far as it
//! is the binary floating point's: SET BFP ROUNDING MODE with three
//! bits (SRNMB), the conversions with an unsigned integer of 32 bits
//! (CELFBR, CDLFBR, CXLFBR; CLFEBR, CLFDBR, CLFXBR), the rounding to
//! prepare for a shorter precision, the modifiers and the
//! IEEE-inexact-exception control, and the wider floating-point-control
//! register, as SA22-7832-12 defines them.
//!
//! What the instructions compute is tested in `ferrite_arch::bfp`; here
//! are the decoding, the fields, the register, the condition code, the
//! exceptions, EXECUTE and the facility, and that the instructions of
//! the binary floating point are as ESA/390 has them without it.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "floating-point-extension";
/// What the facility requires, and what that requires.
const REQUIRED: [&str; 2] = ["binary-floating-point", "basic-floating-point-extensions"];

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

const ONE_D: u64 = 0x3FF0_0000_0000_0000;
const TWO_D: u64 = 0x4000_0000_0000_0000;
const THREE_D: u64 = 0x4008_0000_0000_0000;
/// 2.5 and its negative as long numbers.
const HALF_PAST_TWO: u64 = 0x4004_0000_0000_0000;
/// 1 + 2^-24 as a long number: between two short ones, nearer the lower.
const ONE_AND_A_BIT: u64 = 0x3FF0_0000_1000_0000;
/// The right half of a register that holds a short number: it stays.
const RIGHT: u64 = 0x5555_6666;

/// The masks and flags of the floating-point-control register.
const IM: u32 = 0x8000_0000;
const OM: u32 = 0x2000_0000;
const XM: u32 = 0x0800_0000;
const QM: u32 = 0x0400_0000;
const SI: u32 = 0x0080_0000;
const SO: u32 = 0x0020_0000;
const SU: u32 = 0x0010_0000;
const SX: u32 = 0x0008_0000;
const SQ: u32 = 0x0004_0000;

/// What floating-point register `r` holds before: a number of its own.
fn before(r: usize) -> u64 {
    0x7A00_0000_0000_00A0 | (r as u64) << 48 | r as u64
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
/// facility and what it requires, with the control bit one, the
/// floating-point-control register zero and the condition code 3; a
/// program interruption leads to a disabled wait at X'2000'. Locations
/// 144-147 have X'EE'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(144, &[0xEE; 4]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    for id in REQUIRED {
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

/// The same without the floating-point extension: ESA/390's binary
/// floating point alone.
fn exec_without(
    text: &[u8],
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    exec(text, |c, m| {
        c.facilities.remove(facility(FACILITY));
        setup(c, m);
    })
}

/// X'B3', the code, two fields in bits 16-23 and two in bits 24-31.
fn rrf(code: u8, a: usize, b: usize, c: usize, d: usize) -> Vec<u8> {
    vec![0xB3, code, (a << 4 | b) as u8, (c << 4 | d) as u8]
}

/// A short number in register `r`, with the right half of the tests.
fn short(cpu: &mut Cpu, r: usize, x: u64) {
    cpu.set_fp_reg(r, x << 32 | RIGHT);
}

/// The data exception with `dxc`: the code at 144-147 and in byte 2 of
/// the floating-point-control register.
fn data(cpu: &Cpu, mem: &MainStorage, step: &Step, dxc: u8) {
    assert_eq!(*step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), u32::from(dxc));
    assert_eq!(cpu.fpc >> 8 & 0xFF, u32::from(dxc));
}

/// The condition code of the program old PSW.
fn old_cc(mem: &MainStorage) -> u8 {
    let mut psw = [0u8; 8];
    mem.read(40, &mut psw).unwrap();
    psw[2] >> 4 & 3
}

/// Every floating-point register but those of `changed` holds what it
/// held before.
fn others_unchanged(cpu: &Cpu, changed: &[usize]) {
    for r in (0..16).filter(|r| !changed.contains(r)) {
        assert_eq!(cpu.fp_reg(r), before(r), "register {r}");
    }
}

#[test]
fn the_register_has_the_quantum_bits_and_a_mode_of_three_bits() {
    // SFPC 5 and LFPC X'20'(3): every bit of X'FCFCFF07'.
    let (cpu, _, step) = exec(&rrf(0x84, 0, 0, 5, 0), |c, _| c.gpr[5] = 0xFCFC_FF07);
    assert_eq!(
        (step, cpu.fpc, cpu.psw.cc),
        (Step::Executed, 0xFCFC_FF07, 3)
    );
    let (cpu, _, step) = exec(&[0xB2, 0x9D, 0x30, 0x20], |_, m| {
        m.write(0x3020, &0x0404_0007u32.to_be_bytes()).unwrap()
    });
    assert_eq!((step, cpu.fpc), (Step::Executed, QM | SQ | 7));
    // EFPC 6 and STFPC X'20'(3) have the register as it is.
    let (cpu, mem, _) = exec(&rrf(0x8C, 0, 0, 6, 0), |c, _| c.fpc = 0xFCFC_0007);
    assert_eq!(cpu.gpr[6], 0xFCFC_0007);
    assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
    let (_, mem, _) = exec(&[0xB2, 0x9C, 0x30, 0x20], |c, _| c.fpc = 0x0404_0007);
    assert_eq!(mem.read_u32(0x3020).unwrap(), 0x0404_0007);
    // The modes 4 to 6 are none, and a bit that is not assigned stays
    // a specification exception: bits 6, 7, 14 and 15, and bits 24 to
    // 28, of which 25-27 are the decimal rounding mode's, which is not
    // here.
    for word in [
        4u32,
        5,
        6,
        0x0200_0000,
        0x0100_0000,
        0x0002_0000,
        0x0001_0000,
        0x80,
        0x40,
        0x20,
        0x10,
        0x08,
    ] {
        let (cpu, _, step) = exec(&rrf(0x84, 0, 0, 5, 0), |c, _| {
            c.gpr[5] = word;
            c.fpc = 0x0000_AA01;
        });
        assert_eq!(
            (step, cpu.fpc),
            (Step::ProgramInterruption(P::Specification), 0x0000_AA01),
            "{word:08X}"
        );
        let (cpu, _, step) = exec(&[0xB2, 0x9D, 0x30, 0x20], |_, m| {
            m.write(0x3020, &word.to_be_bytes()).unwrap()
        });
        assert_eq!(
            (step, cpu.fpc),
            (Step::ProgramInterruption(P::Specification), 0),
            "{word:08X}"
        );
    }
    // Without the facility the register is ESA/390's: the quantum bits
    // and the mode 7 are refused.
    for word in [QM, SQ, 7] {
        let (cpu, _, step) = exec_without(&rrf(0x84, 0, 0, 5, 0), |c, _| c.gpr[5] = word);
        assert_eq!(
            (step, cpu.fpc),
            (Step::ProgramInterruption(P::Specification), 0),
            "{word:08X}"
        );
    }
}

#[test]
fn set_bfp_rounding_mode_with_three_bits() {
    // SRNMB d: the address's bits 29-31, the rest of the register kept.
    for mode in [0u8, 1, 2, 3, 7] {
        let (cpu, mem, step) = exec(&[0xB2, 0xB8, 0x00, mode], |c, _| c.fpc = 0xFCFC_5502);
        assert_eq!(
            (step, cpu.fpc, cpu.psw.cc),
            (Step::Executed, 0xFCFC_5500 | u32::from(mode), 3),
            "{mode}"
        );
        assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
    }
    // The modes 4 to 6 are none; bits 24-28 of the address must be
    // zero. The register stays.
    for byte in [4u8, 5, 6, 0x08, 0x0F, 0x10, 0x87, 0xF8, 0xFF] {
        let (cpu, _, step) = exec(&[0xB2, 0xB8, 0x00, byte], |c, _| c.fpc = 2);
        assert_eq!(
            (step, cpu.fpc),
            (Step::ProgramInterruption(P::Specification), 2),
            "{byte:02X}"
        );
    }
    // The address is base and displacement, and what is left of its
    // last byte is ignored: X'F07'(0), and 4(5) with X'00FFFF03' in
    // register 5.
    let (cpu, _, _) = exec(&[0xB2, 0xB8, 0x0F, 0x07], |_, _| {});
    assert_eq!(cpu.fpc, 7);
    let (cpu, _, _) = exec(&[0xB2, 0xB8, 0x50, 0x04], |c, _| {
        c.gpr[5] = 0x00FF_FF03;
        c.fpc = 2;
    });
    assert_eq!(cpu.fpc, 7);
    // Without the control bit the data exception with the code 2,
    // before the specification exception.
    for byte in [7u8, 4] {
        let (cpu, mem, step) = exec(&[0xB2, 0xB8, 0x00, byte], |c, _| c.cr[0] &= !AFP);
        assert_eq!(step, Step::ProgramInterruption(P::Data));
        assert_eq!((mem.read_u32(144).unwrap(), cpu.fpc), (2, 0));
    }
    // SRNM X'07': bits 30 and 31 of the address, and bit 29 zero.
    let (cpu, _, step) = exec(&[0xB2, 0x99, 0x00, 0x07], |c, _| c.fpc = 0xFCFC_0007);
    assert_eq!((step, cpu.fpc), (Step::Executed, 0xFCFC_0003));
    let (cpu, _, _) = exec(&[0xB2, 0x99, 0x00, 0x00], |c, _| c.fpc = 0x0000_0007);
    assert_eq!(cpu.fpc, 0);
}

#[test]
fn the_rounding_to_prepare_for_a_shorter_precision_as_the_current_mode() {
    // ADBR 1,2 of 1 and 2^-53: the neighbour with an odd last bit, by
    // the mode 7; to the nearest it is 1.
    let tiny = 0x3CA0_0000_0000_0000;
    let (cpu, _, step) = exec(&rrf(0x1A, 0, 0, 1, 2), |c, _| {
        c.set_fp_reg(1, ONE_D);
        c.set_fp_reg(2, tiny);
        c.fpc = 7;
    });
    assert_eq!(
        (step, cpu.fp_reg(1), cpu.fpc, cpu.psw.cc),
        (Step::Executed, ONE_D | 1, SX | 7, 2)
    );
    let (cpu, _, _) = exec(&rrf(0x1A, 0, 0, 1, 2), |c, _| {
        c.set_fp_reg(1, ONE_D);
        c.set_fp_reg(2, tiny);
    });
    assert_eq!(cpu.fp_reg(1), ONE_D);
    // A last bit that is a one already stays: 1 + 2^-52 and 2^-53.
    let (cpu, _, _) = exec(&rrf(0x1A, 0, 0, 1, 2), |c, _| {
        c.set_fp_reg(1, ONE_D | 1);
        c.set_fp_reg(2, tiny);
        c.fpc = 7;
    });
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (ONE_D | 1, SX | 7));
    // An overflow without its mask is the greatest number, never an
    // infinity: MDBR 1,2 of the greatest number and 2.
    let greatest = 0x7FEF_FFFF_FFFF_FFFF;
    let (cpu, _, _) = exec(&rrf(0x1C, 0, 0, 1, 2), |c, _| {
        c.set_fp_reg(1, greatest);
        c.set_fp_reg(2, TWO_D);
        c.fpc = 7;
    });
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (greatest, SO | SX | 7));
    // A difference of zero is +0: SDBR 1,2 of 1 and 1.
    let (cpu, _, _) = exec(&rrf(0x1B, 0, 0, 1, 2), |c, _| {
        c.set_fp_reg(1, ONE_D);
        c.set_fp_reg(2, ONE_D);
        c.fpc = 7;
    });
    assert_eq!((cpu.fp_reg(1), cpu.psw.cc), (0, 0));
    // A tiny value that is not zero does not become zero: DEBR 1,2 of
    // the least number and 2.
    let (cpu, _, _) = exec(&rrf(0x0D, 0, 0, 1, 2), |c, _| {
        short(c, 1, 1);
        short(c, 2, 0x4000_0000);
        c.fpc = 7;
    });
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (1 << 32 | RIGHT, SU | SX | 7));
}

#[test]
fn the_modifier_3() {
    // FIDBR 9,3,11: the odd one of the two integers.
    for (number, integer) in [
        (HALF_PAST_TWO, THREE_D),
        (0x3FE0_0000_0000_0000, ONE_D),
        (0xC023_0000_0000_0000, 0xC022_0000_0000_0000),
        (HALF_PAST_TWO | 1 << 63, THREE_D | 1 << 63),
    ] {
        let (cpu, _, step) = exec(&rrf(0x5F, 3, 0, 9, 11), |c, _| c.set_fp_reg(11, number));
        assert_eq!(
            (step, cpu.fp_reg(9), cpu.fpc),
            (Step::Executed, integer, SX),
            "{number:016X}"
        );
    }
    // CFDBR 5,3,11 of 2.5.
    let (cpu, _, _) = exec(&rrf(0x99, 3, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO)
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (3, 2, SX));
    // DIDBR 0,2,4,3 of 5 and 2: the quotient 3, and the remainder
    // 5 - 2 x 3.
    let (cpu, _, step) = exec(&rrf(0x5B, 2, 3, 0, 4), |c, _| {
        c.set_fp_reg(0, 0x4014_0000_0000_0000);
        c.set_fp_reg(4, TWO_D);
    });
    assert_eq!(
        (step, cpu.fp_reg(0), cpu.fp_reg(2), cpu.psw.cc),
        (Step::Executed, ONE_D | 1 << 63, THREE_D, 0)
    );
    // Without the facility the 3 is no modifier.
    for text in [
        rrf(0x5F, 3, 0, 9, 11),
        rrf(0x99, 3, 0, 5, 11),
        rrf(0x5B, 2, 3, 0, 4),
    ] {
        let (cpu, _, step) = exec_without(&text, |_, _| {});
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        others_unchanged(&cpu, &[]);
    }
    // With it 2 and 8 to 15 are none, as before.
    for modifier in [2, 8, 15] {
        for text in [
            rrf(0x5F, modifier, 0, 9, 11),
            rrf(0x99, modifier, 0, 5, 11),
            rrf(0x5B, 2, modifier, 0, 4),
        ] {
            let (_, _, step) = exec(&text, |_, _| {});
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{text:02X?}"
            );
        }
    }
}

#[test]
fn convert_from_fixed_and_load_rounded_get_a_modifier() {
    // CEFBR 1,M3,5 of 2^24 + 1, which the short format cannot hold: by
    // the modifier the number below or the one above.
    for (modifier, bits) in [
        (0, 0x4B80_0000u64),
        (1, 0x4B80_0001),
        (3, 0x4B80_0001),
        (4, 0x4B80_0000),
        (5, 0x4B80_0000),
        (6, 0x4B80_0001),
        (7, 0x4B80_0000),
    ] {
        let (cpu, _, step) = exec(&rrf(0x94, modifier, 0, 1, 5), |c, _| c.gpr[5] = 0x0100_0001);
        assert_eq!(
            (step, cpu.fp_reg(1), cpu.fpc, cpu.psw.cc),
            (Step::Executed, bits << 32 | before(1) & 0xFFFF_FFFF, SX, 3),
            "{modifier}"
        );
    }
    // The modifier 0 is the register's mode: 2 is toward +infinity.
    let (cpu, _, _) = exec(&rrf(0x94, 0, 0, 1, 5), |c, _| {
        c.gpr[5] = 0x0100_0001;
        c.fpc = 2;
    });
    assert_eq!(cpu.fp_reg(1) >> 32, 0x4B80_0001);
    // LEDBR 1,M3,2 of 1 + 2^-24.
    for (modifier, bits) in [
        (0, 0x3F80_0000u64),
        (1, 0x3F80_0001),
        (3, 0x3F80_0001),
        (4, 0x3F80_0000),
        (5, 0x3F80_0000),
        (6, 0x3F80_0001),
        (7, 0x3F80_0000),
    ] {
        let (cpu, _, step) = exec(&rrf(0x44, modifier, 0, 1, 2), |c, _| {
            short(c, 1, 0);
            c.set_fp_reg(2, ONE_AND_A_BIT);
        });
        assert_eq!(
            (step, cpu.fp_reg(1), cpu.fpc),
            (Step::Executed, bits << 32 | RIGHT, SX),
            "{modifier}"
        );
    }
    // LDXBR 0,6,4 and LEXBR 0,5,4 of an extended number: 1 + 2^-112.
    let (cpu, _, _) = exec(&rrf(0x45, 6, 0, 0, 4), |c, _| {
        c.set_fp_reg(4, 0x3FFF_0000_0000_0000);
        c.set_fp_reg(6, 1);
    });
    assert_eq!((cpu.fp_reg(0), cpu.fpc), (ONE_D | 1, SX));
    let (cpu, _, _) = exec(&rrf(0x46, 5, 0, 0, 4), |c, _| {
        c.set_fp_reg(4, 0x3FFF_0000_0000_0000);
        c.set_fp_reg(6, 1);
    });
    assert_eq!(cpu.fp_reg(0) >> 32, 0x3F80_0000);
    // A modifier that is none is a specification exception now.
    for modifier in [2, 8, 15] {
        for text in [rrf(0x94, modifier, 0, 1, 5), rrf(0x44, modifier, 0, 1, 2)] {
            let (cpu, _, step) = exec(&text, |_, _| {});
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{text:02X?}"
            );
            others_unchanged(&cpu, &[]);
        }
    }
    // Without the facility bits 16-23 are ignored, and the register's
    // mode rounds.
    for bits in [(6, 0), (2, 4), (15, 15)] {
        let (cpu, _, step) = exec_without(&rrf(0x94, bits.0, bits.1, 1, 5), |c, _| {
            c.gpr[5] = 0x0100_0001
        });
        assert_eq!(
            (step, cpu.fp_reg(1) >> 32, cpu.fpc),
            (Step::Executed, 0x4B80_0000, SX),
            "{bits:?}"
        );
        let (cpu, _, step) = exec_without(&rrf(0x44, bits.0, bits.1, 1, 2), |c, _| {
            c.set_fp_reg(2, ONE_AND_A_BIT)
        });
        assert_eq!(
            (step, cpu.fp_reg(1) >> 32, cpu.fpc),
            (Step::Executed, 0x3F80_0000, SX),
            "{bits:?}"
        );
    }
}

#[test]
fn the_inexact_exception_control() {
    // Bit 21 with a result that is not exact: no flag; with the inexact
    // mask no interruption. The bits beside it do nothing.
    for (bits, flag) in [(0, SX), (4, 0), (8, SX), (2, SX), (1, SX), (15, 0)] {
        // LEDBR 1,5,2,M4; CEFBR 1,5,5,M4; FIDBR 9,5,11,M4; CFDBR
        // 5,5,11,M4.
        let (cpu, _, _) = exec(&rrf(0x44, 5, bits, 1, 2), |c, _| {
            c.set_fp_reg(2, ONE_AND_A_BIT)
        });
        assert_eq!(
            (cpu.fp_reg(1) >> 32, cpu.fpc),
            (0x3F80_0000, flag),
            "{bits}"
        );
        let (cpu, _, _) = exec(&rrf(0x94, 5, bits, 1, 5), |c, _| c.gpr[5] = 0x0100_0001);
        assert_eq!(
            (cpu.fp_reg(1) >> 32, cpu.fpc),
            (0x4B80_0000, flag),
            "{bits}"
        );
        let (cpu, _, _) = exec(&rrf(0x5F, 5, bits, 9, 11), |c, _| {
            c.set_fp_reg(11, HALF_PAST_TWO)
        });
        assert_eq!((cpu.fp_reg(9), cpu.fpc), (TWO_D, flag), "{bits}");
        let (cpu, _, _) = exec(&rrf(0x99, 5, bits, 5, 11), |c, _| {
            c.set_fp_reg(11, HALF_PAST_TWO)
        });
        assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (2, 2, flag), "{bits}");
    }
    let (cpu, mem, step) = exec(&rrf(0x99, 5, 4, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO);
        c.fpc = XM;
    });
    assert_eq!((step, cpu.gpr[5], cpu.fpc), (Step::Executed, 2, XM));
    assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
    let (cpu, mem, step) = exec(&rrf(0x99, 5, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO);
        c.fpc = XM;
    });
    data(&cpu, &mem, &step, 0x08);
    assert_eq!(cpu.gpr[5], 2);
    // An overflow keeps its flag, and its interruption its code with
    // the inexact part: LEDBR 1,M3,2,4 of 10^300.
    let big = 0x7E37_E43C_8800_759C;
    let (cpu, _, _) = exec(&rrf(0x44, 6, 4, 1, 2), |c, _| c.set_fp_reg(2, big));
    assert_eq!((cpu.fp_reg(1) >> 32, cpu.fpc), (0x7F80_0000, SO));
    let (cpu, _, _) = exec(&rrf(0x44, 6, 0, 1, 2), |c, _| c.set_fp_reg(2, big));
    assert_eq!((cpu.fp_reg(1) >> 32, cpu.fpc), (0x7F80_0000, SO | SX));
    let (cpu, mem, step) = exec(&rrf(0x44, 0, 4, 1, 2), |c, _| {
        c.set_fp_reg(2, big);
        c.fpc = OM;
    });
    data(&cpu, &mem, &step, 0x28);
    assert_eq!(cpu.fp_reg(1), 0x5E37_E43C_8000_0000);
    // CONVERT TO FIXED's special case: the invalid flag alone.
    let (cpu, _, _) = exec(&rrf(0x99, 5, 4, 5, 11), |c, _| {
        c.set_fp_reg(11, 0x41E0_0000_0000_0000)
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (0x7FFF_FFFF, 3, SI));
    // Without the facility bit 21 is ignored: the flag is set.
    let (cpu, _, _) = exec_without(&rrf(0x99, 5, 4, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO)
    });
    assert_eq!((cpu.gpr[5], cpu.fpc), (2, SX));
}

#[test]
fn convert_from_logical() {
    // CELFBR 1,0,5, CDLFBR, CXLFBR 0,0,5 of X'FFFFFFFF': unsigned, and
    // inexact in the short format alone.
    let (cpu, _, step) = exec(&rrf(0x90, 0, 0, 1, 5), |c, _| c.gpr[5] = 0xFFFF_FFFF);
    assert_eq!(
        (step, cpu.fp_reg(1), cpu.fpc, cpu.psw.cc),
        (
            Step::Executed,
            0x4F80_0000 << 32 | before(1) & 0xFFFF_FFFF,
            SX,
            3
        )
    );
    others_unchanged(&cpu, &[1]);
    let (cpu, _, _) = exec(&rrf(0x91, 0, 0, 1, 5), |c, _| c.gpr[5] = 0xFFFF_FFFF);
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (0x41EF_FFFF_FFE0_0000, 0));
    let (cpu, _, _) = exec(&rrf(0x92, 0, 0, 0, 5), |c, _| c.gpr[5] = 0xFFFF_FFFF);
    assert_eq!(
        (cpu.fp_reg(0), cpu.fp_reg(2), cpu.fpc),
        (0x401E_FFFF_FFFE_0000, 0, 0)
    );
    // The modifier: toward zero and to prepare for a shorter precision
    // give the number below; X'80000000' is a number, not a negative
    // one; zero is +0.
    for modifier in [5, 3, 7] {
        let (cpu, _, _) = exec(&rrf(0x90, modifier, 0, 1, 5), |c, _| c.gpr[5] = 0xFFFF_FFFF);
        assert_eq!(
            (cpu.fp_reg(1) >> 32, cpu.fpc),
            (0x4F7F_FFFF, SX),
            "{modifier}"
        );
    }
    let (cpu, _, _) = exec(&rrf(0x90, 0, 0, 1, 5), |c, _| c.gpr[5] = 0x8000_0000);
    assert_eq!((cpu.fp_reg(1) >> 32, cpu.fpc), (0x4F00_0000, 0));
    let (cpu, _, _) = exec(&rrf(0x91, 0, 0, 1, 5), |c, _| c.gpr[5] = 0);
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (0, 0));
    // The control: no flag, and with the mask no interruption.
    let (cpu, _, step) = exec(&rrf(0x90, 0, 4, 1, 5), |c, _| {
        c.gpr[5] = 0xFFFF_FFFF;
        c.fpc = XM;
    });
    assert_eq!(
        (step, cpu.fp_reg(1) >> 32, cpu.fpc),
        (Step::Executed, 0x4F80_0000, XM)
    );
    let (cpu, mem, step) = exec(&rrf(0x90, 0, 0, 1, 5), |c, _| {
        c.gpr[5] = 0xFFFF_FFFF;
        c.fpc = XM;
    });
    data(&cpu, &mem, &step, 0x0C);
    assert_eq!(cpu.fp_reg(1) >> 32, 0x4F80_0000);
    // A modifier that is none, and for CXLFBR a first operand that is
    // no pair, are specification exceptions.
    for text in [
        rrf(0x90, 2, 0, 1, 5),
        rrf(0x91, 8, 0, 1, 5),
        rrf(0x92, 0, 0, 2, 5),
    ] {
        let (cpu, _, step) = exec(&text, |_, _| {});
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        others_unchanged(&cpu, &[]);
    }
    // Without the control bit the data exception with the code 2.
    let (cpu, mem, step) = exec(&rrf(0x90, 2, 0, 1, 5), |c, _| c.cr[0] &= !AFP);
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), 2);
    others_unchanged(&cpu, &[]);
}

#[test]
fn convert_to_logical() {
    // CLFDBR 5,M3,11 by z's Figure 19-19: the number, the modifier, the
    // register's masks; then the result, the code and the flags, or
    // the data-exception code.
    type Expected = Result<(u32, u8, u32), u8>;
    let cases: [(u64, usize, u32, Expected); 24] = [
        // Zeros.
        (0, 5, 0, Ok((0, 0, 0))),
        (1 << 63, 5, 0, Ok((0, 0, 0))),
        // A number that is an integer, and one that is not.
        (THREE_D, 5, 0, Ok((3, 2, 0))),
        (HALF_PAST_TWO, 4, 0, Ok((2, 2, SX))),
        (HALF_PAST_TWO, 6, 0, Ok((3, 2, SX))),
        (HALF_PAST_TWO, 3, 0, Ok((3, 2, SX))),
        (HALF_PAST_TWO, 1, 0, Ok((3, 2, SX))),
        (HALF_PAST_TWO, 4, XM, Err(0x08)),
        (HALF_PAST_TWO, 6, XM, Err(0x0C)),
        // Below zero: zero if that is the integer, else no unsigned
        // integer.
        (0xBFD0_0000_0000_0000, 5, 0, Ok((0, 1, SX))),
        (0xBFD0_0000_0000_0000, 5, XM, Err(0x08)),
        (0xBFD0_0000_0000_0000, 7, 0, Ok((0, 3, SI | SX))),
        (0xBFF8_0000_0000_0000, 5, 0, Ok((0, 3, SI | SX))),
        (0xBFF8_0000_0000_0000, 5, XM, Err(0x08)),
        // The code is 08 whichever way the rounding went (Figure
        // 19-19; the oracle has 0C for these two, H90).
        (0xBFF8_0000_0000_0000, 1, XM, Err(0x08)),
        (0xBFD0_0000_0000_0000, 3, XM, Err(0x08)),
        (0xBFF8_0000_0000_0000, 5, IM, Err(0x80)),
        // About the greatest integer: 2^32 - 0.5 and 2^32.
        (0x41EF_FFFF_FFF0_0000, 5, 0, Ok((0xFFFF_FFFF, 2, SX))),
        (0x41EF_FFFF_FFF0_0000, 6, 0, Ok((0xFFFF_FFFF, 3, SI | SX))),
        (0x41F0_0000_0000_0000, 5, 0, Ok((0xFFFF_FFFF, 3, SI | SX))),
        (0x41F0_0000_0000_0000, 5, IM, Err(0x80)),
        // The infinities and a NaN.
        (0x7FF0_0000_0000_0000, 5, 0, Ok((0xFFFF_FFFF, 3, SI | SX))),
        (0xFFF0_0000_0000_0000, 5, 0, Ok((0, 3, SI | SX))),
        (0x7FF8_0000_0000_0000, 5, 0, Ok((0, 3, SI | SX))),
    ];
    for (number, modifier, masks, want) in cases {
        let what = format!("{number:016X} {modifier} {masks:08X}");
        let (cpu, mem, step) = exec(&rrf(0x9D, modifier, 0, 5, 11), |c, _| {
            c.set_fp_reg(11, number);
            c.fpc = masks;
        });
        match want {
            Ok((result, cc, flags)) => {
                assert_eq!(step, Step::Executed, "{what}");
                assert_eq!(
                    (cpu.gpr[5], cpu.psw.cc, cpu.fpc),
                    (result, cc, masks | flags),
                    "{what}"
                );
            }
            Err(dxc) => {
                data(&cpu, &mem, &step, dxc);
                // An invalid operation places nothing and leaves the
                // code; an inexact result is placed, with its code.
                if dxc == 0x80 {
                    assert_eq!((cpu.gpr[5], old_cc(&mem)), (general(5), 3), "{what}");
                } else {
                    assert_ne!(cpu.gpr[5], general(5), "{what}");
                    assert_ne!(old_cc(&mem), 0, "{what}");
                }
            }
        }
        others_unchanged(&cpu, &[11]);
    }
    // The inexact result that an interruption reports is placed: 2.5
    // toward +infinity is 3 with the code 0C; -0.25 is 0 with the code
    // 08 and the condition code 1; an integer below zero is 0 with the
    // invalid flag, the code 08 and the condition code 3.
    let (cpu, mem, _) = exec(&rrf(0x9D, 6, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO);
        c.fpc = XM;
    });
    assert_eq!((cpu.gpr[5], old_cc(&mem), cpu.fpc), (3, 2, XM | 0x0C00));
    let (cpu, mem, _) = exec(&rrf(0x9D, 5, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, 0xBFD0_0000_0000_0000);
        c.fpc = XM;
    });
    assert_eq!((cpu.gpr[5], old_cc(&mem)), (0, 1));
    let (cpu, mem, _) = exec(&rrf(0x9D, 5, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, 0xBFF8_0000_0000_0000);
        c.fpc = XM;
    });
    assert_eq!(
        (cpu.gpr[5], old_cc(&mem), cpu.fpc),
        (0, 3, XM | SI | 0x0800)
    );
    // The control: the invalid flag alone in the special case, and no
    // flag for an inexact result.
    let (cpu, _, _) = exec(&rrf(0x9D, 5, 4, 5, 11), |c, _| {
        c.set_fp_reg(11, 0xBFF8_0000_0000_0000)
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (0, 3, SI));
    let (cpu, _, step) = exec(&rrf(0x9D, 4, 4, 5, 11), |c, _| {
        c.set_fp_reg(11, HALF_PAST_TWO);
        c.fpc = XM;
    });
    assert_eq!(
        (step, cpu.gpr[5], cpu.psw.cc, cpu.fpc),
        (Step::Executed, 2, 2, XM)
    );
    // CLFEBR 5,1,2 of 3.5, a half away from zero; CLFXBR 5,5,4 of 3.
    let (cpu, _, _) = exec(&rrf(0x9C, 1, 0, 5, 2), |c, _| short(c, 2, 0x4060_0000));
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (4, 2, SX));
    let (cpu, _, _) = exec(&rrf(0x9E, 5, 0, 5, 4), |c, _| {
        c.set_fp_reg(4, 0x4000_8000_0000_0000);
        c.set_fp_reg(6, 0);
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (3, 2, 0));
    // A modifier that is none, and for CLFXBR a second operand that is
    // no pair, are specification exceptions.
    for text in [
        rrf(0x9D, 2, 0, 5, 11),
        rrf(0x9C, 9, 0, 5, 2),
        rrf(0x9E, 5, 0, 5, 2),
    ] {
        let (cpu, _, step) = exec(&text, |_, _| {});
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(cpu.gpr[5], general(5));
    }
    // Without the control bit the data exception with the code 2.
    let (cpu, mem, step) = exec(&rrf(0x9D, 2, 0, 5, 11), |c, _| c.cr[0] &= !AFP);
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!((mem.read_u32(144).unwrap(), cpu.gpr[5]), (2, general(5)));
}

#[test]
fn convert_to_logical_is_a_per_event_of_its_register() {
    // PER's general-register-alteration event for register 5, which
    // the oracle does not report for these (H50). CLFEBR, CLFDBR and
    // CLFXBR 5,5,R2 of three.
    for (code, r2, number) in [
        (0x9C, 11, 0x4040_0000_0000_0000),
        (0x9D, 11, THREE_D),
        (0x9E, 13, 0x4000_8000_0000_0000),
    ] {
        let per = |cr9: u32| {
            exec(&rrf(code, 5, 0, 5, r2), |cpu, _| {
                cpu.set_fp_reg(r2, number);
                cpu.set_fp_reg(r2 + 2, 0);
                cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
                cpu.cr[9] = cr9;
            })
        };
        let (cpu, mem, step) = per(0x1000_0400);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{code:02X}");
        assert_eq!(cpu.gpr[5], 3, "{code:02X}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{code:02X}");
        // Another register's mask: no event.
        let (cpu, _, step) = per(0x1000_0800);
        assert_eq!((step, cpu.gpr[5]), (Step::Executed, 3), "{code:02X}");
    }
}

#[test]
fn the_sixth_flag_of_lfas_and_sfasr() {
    // The two are the IEEE-exception simulation's instructions.
    let signals = |c: &mut Cpu| c.facilities.insert(facility("ieee-exception-simulation"));
    // SFASR 5 and LFAS X'20'(3): the quantum flag of before with its
    // mask in the source is the simulated quantum exception, the code
    // 07, the last of the six.
    let (cpu, mem, step) = exec(&rrf(0x85, 0, 0, 5, 0), |c, _| {
        signals(c);
        c.gpr[5] = QM | 2;
        c.fpc = SQ;
    });
    data(&cpu, &mem, &step, 0x07);
    assert_eq!(cpu.fpc, QM | SQ | 0x0700 | 2);
    let (cpu, mem, step) = exec(&[0xB2, 0xBD, 0x30, 0x20], |c, m| {
        signals(c);
        m.write(0x3020, &(QM | 7).to_be_bytes()).unwrap();
        c.fpc = SQ;
    });
    data(&cpu, &mem, &step, 0x07);
    assert_eq!(cpu.fpc, QM | SQ | 0x0700 | 7);
    // The inexact flag comes before it.
    let (cpu, mem, step) = exec(&rrf(0x85, 0, 0, 5, 0), |c, _| {
        signals(c);
        c.gpr[5] = QM | XM;
        c.fpc = SQ | SX;
    });
    data(&cpu, &mem, &step, 0x0B);
    assert_eq!(cpu.fpc & 0x00FC_0000, SQ | SX);
    // Without its mask the flag is ORed in, and that is all.
    let (cpu, _, step) = exec(&rrf(0x85, 0, 0, 5, 0), |c, _| {
        signals(c);
        c.gpr[5] = XM | 0x5500;
        c.fpc = SQ;
    });
    assert_eq!((step, cpu.fpc), (Step::Executed, XM | SQ | 0x5500));
    // A mode that is none and a bit that is not assigned are
    // specification exceptions, and the register stays.
    for word in [4u32, 6, 0x40, 0x0200_0000] {
        let (cpu, _, step) = exec(&rrf(0x85, 0, 0, 5, 0), |c, _| {
            signals(c);
            c.gpr[5] = word;
            c.fpc = SQ;
        });
        assert_eq!(
            (step, cpu.fpc),
            (Step::ProgramInterruption(P::Specification), SQ),
            "{word:08X}"
        );
    }
}

#[test]
fn executed_by_execute_and_bound_to_the_facility() {
    // EX 0,X'100'(,3) of CLFDBR 5,5,11.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x31, 0x00], |c, m| {
        m.write(0x3100, &rrf(0x9D, 5, 0, 5, 11)).unwrap();
        c.set_fp_reg(11, THREE_D);
        c.gpr[0] = 0;
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 3, 2));
    assert_eq!(cpu.psw.address, 0x1004);
    // The standard facilities have none of the seven; the facility's
    // name brings what it requires.
    assert!(!S370_STANDARD_FACILITIES.contains(facility(FACILITY)));
    let installed = facilities(&[FACILITY.into()]).unwrap();
    assert!(installed.set.contains(facility(FACILITY)));
    for id in REQUIRED {
        assert!(installed.set.contains(facility(id)), "{id}");
    }
    // Without it each is an operation exception, with the binary
    // floating point there too, and the operator learns the facility.
    let texts: Vec<Vec<u8>> = vec![
        vec![0xB2, 0xB8, 0x00, 0x07],
        rrf(0x90, 0, 0, 1, 5),
        rrf(0x91, 0, 0, 1, 5),
        rrf(0x92, 0, 0, 0, 5),
        rrf(0x9C, 5, 0, 5, 2),
        rrf(0x9D, 5, 0, 5, 11),
        rrf(0x9E, 5, 0, 5, 4),
    ];
    for text in texts {
        let (mut cpu, mem) = machine();
        cpu.facilities.remove(facility(FACILITY));
        mem.write(0x1000, &text).unwrap();
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(P::Operation),
            "{text:02X?}"
        );
        let noted = cpu.not_installed.take().expect("noted");
        assert_eq!(noted.facility.id, FACILITY, "{text:02X?}");
        others_unchanged(&cpu, &[]);
        assert_eq!((cpu.gpr[5], cpu.fpc), (general(5), 0));
    }
}
