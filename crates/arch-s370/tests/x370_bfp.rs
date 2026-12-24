//! ESA/390's binary floating point on an S/370: the
//! floating-point-control register with EFPC, SFPC, LFPC, STFPC and
//! SRNM, and the 82 instructions on binary floating-point numbers, as
//! SA22-7201-08 defines them (chapter 19).
//!
//! What they compute is tested in `ferrite_arch::bfp`; here are the
//! decoding, the operands, the result's place, the register, the
//! condition code, the exceptions, EXECUTE and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "binary-floating-point";
const REGISTERS: &str = "basic-floating-point-extensions";

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

/// Where the second operand of a storage form is: X'20'(,3).
const OPERAND: u64 = 0x3020;

const ONE_E: u64 = 0x3F80_0000;
const TWO_E: u64 = 0x4000_0000;
const THREE_E: u64 = 0x4040_0000;
const ONE_D: u64 = 0x3FF0_0000_0000_0000;
const TWO_D: u64 = 0x4000_0000_0000_0000;
const THREE_D: u64 = 0x4008_0000_0000_0000;
const ONE_X: (u64, u64) = (0x3FFF_0000_0000_0000, 0);
const TWO_X: (u64, u64) = (0x4000_0000_0000_0000, 0);
const THREE_X: (u64, u64) = (0x4000_8000_0000_0000, 0);
const SNAN_E: u64 = 0x7F81_2345;
const SNAN_D: u64 = 0x7FF4_0000_0000_0000;
/// The right half of a register that holds a short number: it stays.
const RIGHT: u64 = 0x5555_6666;

/// The masks and flags of the floating-point-control register.
const IM: u32 = 0x8000_0000;
const OM: u32 = 0x2000_0000;
const UM: u32 = 0x1000_0000;
const XM: u32 = 0x0800_0000;
const SI: u32 = 0x0080_0000;
const SX: u32 = 0x0008_0000;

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
/// facility and the registers it requires, with the control bit one,
/// the floating-point-control register zero and the condition code 3;
/// a program interruption leads to a disabled wait at X'2000'.
/// Locations 144-147 have X'EE'.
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

/// X'B3', the code, two fields in bits 16-23 and two in bits 24-31.
fn rrf(code: u8, a: usize, b: usize, c: usize, d: usize) -> Vec<u8> {
    vec![0xB3, code, (a << 4 | b) as u8, (c << 4 | d) as u8]
}

/// R1,X'20'(,3) with the code in the sixth byte.
fn rxe(code: u8, r1: usize) -> Vec<u8> {
    vec![0xED, (r1 << 4) as u8, 0x30, 0x20, 0x00, code]
}

/// R1,R3,X'20'(,3) with the code in the sixth byte.
fn rxf(code: u8, r1: usize, r3: usize) -> Vec<u8> {
    vec![0xED, (r3 << 4) as u8, 0x30, 0x20, (r1 << 4) as u8, code]
}

/// A short number in register `r`, with the right half of the tests.
fn short(cpu: &mut Cpu, r: usize, x: u64) {
    cpu.set_fp_reg(r, x << 32 | RIGHT);
}

/// An extended number in the pair of register `r`.
fn pair(cpu: &mut Cpu, r: usize, x: (u64, u64)) {
    cpu.set_fp_reg(r, x.0);
    cpu.set_fp_reg(r + 2, x.1);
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
fn the_floating_point_control_register() {
    // SFPC 5 and EFPC 6; the condition code stays.
    let (cpu, _, step) = exec(&rre(0x84, 5, 0), |c, _| c.gpr[5] = 0xF8F8_5503);
    assert_eq!(
        (step, cpu.fpc, cpu.psw.cc),
        (Step::Executed, 0xF8F8_5503, 3)
    );
    let (cpu, _, _) = exec(&rre(0x8C, 6, 0), |c, _| c.fpc = 0xF8F8_5503);
    assert_eq!(
        (cpu.gpr[6], cpu.fpc, cpu.psw.cc),
        (0xF8F8_5503, 0xF8F8_5503, 3)
    );
    // Bits 16-23 and 28-31 of the two are ignored.
    let (cpu, _, _) = exec(&[0xB3, 0x8C, 0xFF, 0x6F], |c, _| c.fpc = 0x0000_0002);
    assert_eq!((cpu.gpr[6], cpu.gpr[15]), (2, general(15)));
    // LFPC X'20'(3) and STFPC X'20'(3), on no boundary.
    let lfpc = [0xB2, 0x9D, 0x30, 0x21];
    let (cpu, _, step) = exec(&lfpc, |_, m| {
        m.write(0x3021, &[0x80, 0x08, 0xFF, 0x01]).unwrap()
    });
    assert_eq!(
        (step, cpu.fpc, cpu.psw.cc),
        (Step::Executed, 0x8008_FF01, 3)
    );
    let (cpu, mem, _) = exec(&[0xB2, 0x9C, 0x30, 0x21], |c, _| c.fpc = 0x1234_5603);
    assert_eq!(mem.read_u32(0x3021).unwrap(), 0x1234_5603);
    assert_eq!(cpu.psw.cc, 3);
    // SRNM: bits 30-31 of the address, and nothing else of it.
    for (text, mode) in [
        ([0xB2, 0x99, 0x00, 0x03], 3),
        ([0xB2, 0x99, 0x0F, 0xFE], 2),
        ([0xB2, 0x99, 0x50, 0x00], 1),
        ([0xB2, 0x99, 0x50, 0x03], 0),
    ] {
        let (cpu, _, step) = exec(&text, |c, _| {
            c.fpc = 0xF8F8_5502;
            c.gpr[5] = 0x00FF_FFFD;
        });
        assert_eq!((step, cpu.fpc), (Step::Executed, 0xF8F8_5500 | mode));
    }
    // A bit that the register does not assign is a specification
    // exception for SFPC and LFPC, and the register stays.
    for bit in [
        0x0400_0000u32,
        0x0200_0000,
        0x0100_0000,
        0x0004_0000,
        0x0002_0000,
        0x0001_0000,
        0x0000_0080,
        0x0000_0004,
    ] {
        let (cpu, _, step) = exec(&rre(0x84, 5, 0), |c, _| {
            c.gpr[5] = bit;
            c.fpc = 3;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{bit:08X}"
        );
        assert_eq!(cpu.fpc, 3);
        let (cpu, _, step) = exec(&lfpc, |_, m| m.write(0x3021, &bit.to_be_bytes()).unwrap());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{bit:08X}"
        );
        assert_eq!(cpu.fpc, 0);
    }
    // The data-exception code's byte takes any value.
    let (cpu, _, _) = exec(&rre(0x84, 5, 0), |c, _| c.gpr[5] = 0x0000_FF00);
    assert_eq!(cpu.fpc, 0x0000_FF00);
    // An access exception of LFPC and of STFPC.
    let (cpu, _, step) = exec(&[0xB2, 0x9D, 0x40, 0x00], |c, _| c.gpr[4] = 0x00FF_FFFC);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(cpu.fpc, 0);
    let (_, _, step) = exec(&[0xB2, 0x9C, 0x40, 0x00], |c, _| c.gpr[4] = 0x00FF_FFFC);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    // A CPU reset and an initial CPU reset keep the register.
    let (mut cpu, _) = machine();
    cpu.fpc = 0xF8F8_5503;
    cpu.reset(Reset::Cpu);
    assert_eq!(cpu.fpc, 0xF8F8_5503);
    cpu.reset(Reset::InitialCpu);
    assert_eq!(cpu.fpc, 0xF8F8_5503);
}

#[test]
fn without_the_control_bit_every_one_is_a_data_exception_with_the_code_2() {
    // One of each form; the registers named are no pairs, the storage
    // operand cannot be reached, the modifier is none: the code 2 comes
    // first.
    let texts: Vec<Vec<u8>> = vec![
        rre(0x8C, 5, 0),
        rre(0x84, 5, 0),
        vec![0xB2, 0x9D, 0x40, 0x00],
        vec![0xB2, 0x9C, 0x40, 0x00],
        vec![0xB2, 0x99, 0x00, 0x03],
        rre(0x42, 1, 2),
        rre(0x05, 2, 4),
        rre(0x49, 2, 6),
        rre(0x4A, 2, 6),
        rre(0x16, 1, 2),
        rre(0x45, 2, 6),
        rre(0x96, 2, 5),
        rrf(0x1E, 0, 0, 2, 4),
        rrf(0x47, 2, 0, 1, 2),
        rrf(0x9A, 3, 0, 5, 2),
        rrf(0x5B, 0, 3, 0, 0),
        vec![0xED, 0x20, 0x40, 0x00, 0x00, 0x05],
        vec![0xED, 0x20, 0x40, 0x00, 0x00, 0x12],
        vec![0xED, 0x00, 0x40, 0x00, 0x00, 0x19],
        vec![0xED, 0x20, 0x40, 0x00, 0x00, 0x07],
        vec![0xED, 0x00, 0x40, 0x00, 0x00, 0x1A],
        vec![0xED, 0x00, 0x40, 0x00, 0x00, 0x1E],
    ];
    for text in texts {
        let (cpu, mem, step) = exec(&text, |c, _| {
            c.cr[0] &= !AFP;
            c.gpr[4] = 0x00FF_FFFC;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        // The code at 147, and not in the register: its byte stays
        // while the control bit is zero.
        assert_eq!(mem.read_u32(144).unwrap(), 2);
        assert_eq!((cpu.fpc, old_cc(&mem)), (0, 3));
        others_unchanged(&cpu, &[]);
        assert_eq!(cpu.gpr[5], general(5));
    }
}

#[test]
fn the_loads_with_a_sign_and_load_and_test() {
    // LPEBR, LNEBR, LTEBR, LCEBR 1,2: the left half, the code.
    for (code, bits, cc) in [
        (0x00, 0x3FC0_0000, 2),
        (0x01, 0xBFC0_0000, 1),
        (0x02, 0xBFC0_0000, 1),
        (0x03, 0x3FC0_0000, 2),
    ] {
        let (cpu, _, step) = exec(&[0xB3, code, 0xFF, 0x12], |c, _| {
            short(c, 2, 0xBFC0_0000);
            short(c, 1, 0x1111_1111);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.fp_reg(1), cpu.psw.cc), (bits << 32 | RIGHT, cc));
        others_unchanged(&cpu, &[1, 2]);
    }
    // Long: -0 by the four.
    for (code, bits, cc) in [
        (0x10, 0u64, 0),
        (0x11, 1 << 63, 0),
        (0x12, 1 << 63, 0),
        (0x13, 0, 0),
    ] {
        let (cpu, _, _) = exec(&rre(code, 9, 15), |c, _| c.set_fp_reg(15, 1 << 63));
        assert_eq!((cpu.fp_reg(9), cpu.psw.cc), (bits, cc));
    }
    // Extended: the pair, a NaN's code 3; the sign in the first part.
    let nan = (0xFFFF_8000_0000_0000, 0x0000_0000_0000_0001);
    for (code, high) in [
        (0x40, 0x7FFF_8000_0000_0000u64),
        (0x41, nan.0),
        (0x43, 0x7FFF_8000_0000_0000),
    ] {
        let (cpu, _, _) = exec(&rre(code, 0, 13), |c, _| pair(c, 13, nan));
        assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2), cpu.psw.cc), (high, 1, 3));
    }
    // A register that is no pair.
    for text in [rre(0x42, 2, 4), rre(0x42, 4, 3), rre(0x40, 14, 0)] {
        let (cpu, _, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        others_unchanged(&cpu, &[]);
    }
    // LOAD AND TEST of a signaling NaN: the quiet one, the flag, the
    // code 3; with the mask the interruption, and nothing placed.
    let (cpu, _, step) = exec(&rre(0x02, 1, 2), |c, _| short(c, 2, SNAN_E));
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(1) >> 32, 0x7FC1_2345);
    assert_eq!((cpu.fpc, cpu.psw.cc), (SI, 3));
    let (cpu, mem, step) = exec(&rre(0x12, 1, 2), |c, _| {
        c.set_fp_reg(2, SNAN_D);
        c.fpc = IM | 1;
        c.psw.cc = 1;
    });
    data(&cpu, &mem, &step, 0x80);
    assert_eq!((cpu.fpc, old_cc(&mem)), (IM | 0x8001, 1));
    others_unchanged(&cpu, &[2]);
    // The other three do nothing to a signaling NaN but the sign.
    let (cpu, _, step) = exec(&rre(0x13, 1, 2), |c, _| {
        c.set_fp_reg(2, SNAN_D);
        c.fpc = IM;
    });
    assert_eq!(
        (step, cpu.fp_reg(1), cpu.fpc),
        (Step::Executed, SNAN_D | 1 << 63, IM)
    );
}

#[test]
fn load_lengthened_and_load_rounded() {
    // LDEBR 1,2, LXDBR 4,2, LXEBR 4,2 and the forms with storage.
    let (cpu, _, _) = exec(&rre(0x04, 1, 2), |c, _| short(c, 2, 0xBFC0_0000));
    assert_eq!((cpu.fp_reg(1), cpu.psw.cc), (0xBFF8_0000_0000_0000, 3));
    let (cpu, _, _) = exec(&rre(0x05, 4, 2), |c, _| c.set_fp_reg(2, THREE_D));
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), THREE_X);
    let (cpu, _, _) = exec(&rre(0x06, 4, 2), |c, _| short(c, 2, 1));
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), (0x3F6A_0000_0000_0000, 0));
    let (cpu, _, step) = exec(&rxe(0x04, 1), |_, m| {
        m.write(OPERAND + 1, &[0x40, 0x40, 0, 0]).unwrap()
    });
    let _ = (cpu, step);
    let (cpu, _, step) = exec(&[0xED, 0x10, 0x30, 0x21, 0xFF, 0x04], |_, m| {
        m.write(OPERAND + 1, &[0x40, 0x40, 0, 0]).unwrap();
    });
    assert_eq!((step, cpu.fp_reg(1)), (Step::Executed, THREE_D));
    let (cpu, _, _) = exec(&rxe(0x05, 8), |_, m| {
        m.write(OPERAND, &TWO_D.to_be_bytes()).unwrap()
    });
    assert_eq!((cpu.fp_reg(8), cpu.fp_reg(10)), TWO_X);
    let (cpu, _, _) = exec(&rxe(0x06, 8), |_, m| {
        m.write(OPERAND, &[0x3F, 0x80, 0, 0]).unwrap()
    });
    assert_eq!((cpu.fp_reg(8), cpu.fp_reg(10)), ONE_X);
    // R1 of an extended result is a pair; the operand in storage is not
    // fetched before.
    for text in [rre(0x05, 2, 4), rre(0x06, 2, 4)] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
    }
    let (_, _, step) = exec(&[0xED, 0x20, 0x40, 0x00, 0x00, 0x05], |c, _| {
        c.gpr[4] = 0x00FF_FFFC
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    let (cpu, _, step) = exec(&[0xED, 0x10, 0x40, 0x00, 0x00, 0x04], |c, _| {
        c.gpr[4] = 0x00FF_FFFE
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    others_unchanged(&cpu, &[]);
    // A signaling NaN in storage: the access first, then the condition.
    let (cpu, mem, step) = exec(&rxe(0x04, 1), |c, m| {
        m.write(OPERAND, &[0x7F, 0x81, 0x23, 0x45]).unwrap();
        c.fpc = IM;
    });
    data(&cpu, &mem, &step, 0x80);
    others_unchanged(&cpu, &[]);

    // LEDBR 1,2: the left half; LDXBR 0,4: the first register of the
    // pair; LEXBR 0,4.
    let (cpu, _, step) = exec(&rre(0x44, 1, 2), |c, _| {
        short(c, 1, 0x1111_1111);
        c.set_fp_reg(2, ONE_D | 1 << 28);
    });
    assert_eq!((step, cpu.fp_reg(1)), (Step::Executed, ONE_E << 32 | RIGHT));
    assert_eq!((cpu.fpc, cpu.psw.cc), (SX, 3));
    let (cpu, _, _) = exec(&rre(0x45, 0, 4), |c, _| pair(c, 4, (THREE_X.0, 1)));
    assert_eq!(
        (cpu.fp_reg(0), cpu.fp_reg(2), cpu.fpc),
        (THREE_D, before(2), SX)
    );
    let (cpu, _, _) = exec(&rre(0x46, 0, 4), |c, _| {
        short(c, 0, 0);
        pair(c, 4, THREE_X);
    });
    assert_eq!(
        (cpu.fp_reg(0), cpu.fp_reg(2), cpu.fpc),
        (THREE_E << 32 | RIGHT, before(2), 0)
    );
    // Both registers of LDXBR and LEXBR are pairs, LEXBR's short R1
    // too; LEDBR has none.
    for text in [
        rre(0x45, 2, 4),
        rre(0x45, 0, 6),
        rre(0x46, 2, 4),
        rre(0x46, 0, 2),
    ] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
    }
    let (_, _, step) = exec(&rre(0x44, 3, 14), |c, _| c.set_fp_reg(14, ONE_D));
    assert_eq!(step, Step::Executed);
    // A wrapped result has the source's format: LEDBR the whole
    // register, LEXBR the pair.
    let (cpu, mem, step) = exec(&rre(0x44, 1, 2), |c, _| {
        short(c, 1, 0x1111_1111);
        c.set_fp_reg(2, 0x47F0_0000_0000_0000);
        c.fpc = OM;
    });
    data(&cpu, &mem, &step, 0x20);
    assert_eq!(cpu.fp_reg(1), 0x27F0_0000_0000_0000);
    let (cpu, mem, step) = exec(&rre(0x46, 0, 4), |c, _| {
        pair(c, 4, (0x3F00_0000_0000_0000, 0));
        c.fpc = UM;
    });
    data(&cpu, &mem, &step, 0x10);
    assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (0x5F00_0000_0000_0000, 0));
}

#[test]
fn the_comparisons_and_test_data_class() {
    // CEBR and KEBR 1,2; CDBR, KDBR; CXBR, KXBR 0,4.
    for (code, cc) in [(0x09, 1), (0x08, 1)] {
        let (cpu, _, step) = exec(&[0xB3, code, 0xFF, 0x12], |c, _| {
            short(c, 1, ONE_E);
            short(c, 2, TWO_E);
        });
        assert_eq!((step, cpu.psw.cc, cpu.fpc), (Step::Executed, cc, 0));
        others_unchanged(&cpu, &[1, 2]);
    }
    for code in [0x19, 0x18] {
        let (cpu, _, _) = exec(&rre(code, 9, 11), |c, _| {
            c.set_fp_reg(9, THREE_D);
            c.set_fp_reg(11, TWO_D | 1 << 63);
        });
        assert_eq!(cpu.psw.cc, 2);
    }
    for code in [0x49, 0x48] {
        let (cpu, _, _) = exec(&rre(code, 0, 4), |c, _| {
            pair(c, 0, (0, 0));
            pair(c, 4, (1 << 63, 0));
        });
        assert_eq!(cpu.psw.cc, 0);
        let (cpu, _, _) = exec(&rre(code, 0, 4), |c, _| {
            pair(c, 0, (ONE_X.0, 1));
            pair(c, 4, ONE_X);
        });
        assert_eq!(cpu.psw.cc, 2);
        for text in [rre(code, 2, 4), rre(code, 4, 10)] {
            let (_, _, step) = exec(&text, |_, _| ());
            assert_eq!(step, Step::ProgramInterruption(P::Specification));
        }
    }
    // With storage: CEB, KEB, CDB, KDB 1,X'20'(,3).
    for (code, operand, cc) in [
        (0x09, TWO_E << 32, 1),
        (0x08, ONE_E << 32, 0),
        (0x19, 0xBFF0_0000_0000_0000, 2),
        (0x18, ONE_D | 1, 1),
    ] {
        let (cpu, _, step) = exec(&rxe(code, 1), |c, m| {
            c.set_fp_reg(
                1,
                if code & 0x10 == 0 {
                    ONE_E << 32 | RIGHT
                } else {
                    ONE_D
                },
            );
            m.write(OPERAND, &operand.to_be_bytes()).unwrap();
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc), "{code:02X}");
    }
    // A quiet NaN in storage: unordered, and KEB and KDB signal.
    for (code, flags) in [(0x09, 0), (0x08, SI), (0x19, 0), (0x18, SI)] {
        let (cpu, _, step) = exec(&rxe(code, 1), |c, m| {
            c.set_fp_reg(1, ONE_D);
            m.write(OPERAND, &0x7FF8_0000_7FC0_0000u64.to_be_bytes())
                .unwrap();
            if code & 0x10 == 0 {
                m.write(OPERAND, &0x7FC0_0000u32.to_be_bytes()).unwrap();
            }
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.fpc), (3, flags), "{code:02X}");
    }
    // A quiet NaN: unordered; for COMPARE AND SIGNAL the condition.
    let quiet = |c: &mut Cpu, _: &MainStorage| {
        c.set_fp_reg(1, 0x7FF8_0000_0000_0000);
        c.set_fp_reg(2, ONE_D);
        c.psw.cc = 1;
    };
    let (cpu, _, _) = exec(&rre(0x19, 1, 2), quiet);
    assert_eq!((cpu.psw.cc, cpu.fpc), (3, 0));
    let (cpu, _, _) = exec(&rre(0x18, 1, 2), quiet);
    assert_eq!((cpu.psw.cc, cpu.fpc), (3, SI));
    let (cpu, mem, step) = exec(&rre(0x18, 1, 2), |c, m| {
        quiet(c, m);
        c.fpc = IM;
    });
    data(&cpu, &mem, &step, 0x80);
    assert_eq!(old_cc(&mem), 1);
    // The operand in storage is fetched before the comparison.
    let (cpu, _, step) = exec(&[0xED, 0x10, 0x40, 0x00, 0x00, 0x19], |c, _| {
        c.set_fp_reg(1, SNAN_D);
        c.gpr[4] = 0x00FF_FFFC;
    });
    assert_eq!(
        (step, cpu.fpc),
        (Step::ProgramInterruption(P::Addressing), 0)
    );

    // TCEB, TCDB, TCXB: the bit of the class in the address; no access.
    for (text, cc) in [
        (vec![0xED, 0x10, 0x00, 0x20, 0x00, 0x10], 0),
        (vec![0xED, 0x10, 0x02, 0x00, 0xFF, 0x10], 1),
        (vec![0xED, 0x14, 0x50, 0x00, 0x00, 0x10], 1),
        (vec![0xED, 0x14, 0x5B, 0x00, 0x00, 0x10], 0),
    ] {
        let (cpu, _, step) = exec(&text, |c, _| {
            short(c, 1, ONE_E);
            c.gpr[4] = 0x00FF_F100;
            c.gpr[5] = 0x00FF_F100;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc), "{text:02X?}");
    }
    // TCEB 2,X'020': the short number of a register that begins no
    // pair, an infinity.
    let (cpu, _, step) = exec(&[0xED, 0x20, 0x00, 0x20, 0x00, 0x10], |c, _| {
        short(c, 2, 0x7F80_0000)
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
    let (cpu, _, _) = exec(&[0xED, 0x90, 0x00, 0x02, 0x00, 0x11], |c, _| {
        c.set_fp_reg(9, SNAN_D)
    });
    assert_eq!((cpu.psw.cc, cpu.fpc), (1, 0));
    let (cpu, _, _) = exec(&[0xED, 0x40, 0x04, 0x00, 0x00, 0x12], |c, _| {
        pair(c, 4, (1 << 63, 0))
    });
    assert_eq!(cpu.psw.cc, 1);
    let (cpu, _, _) = exec(&[0xED, 0x40, 0x00, 0x40, 0x00, 0x12], |c, _| {
        pair(c, 4, (1 << 63, 1))
    });
    assert_eq!(cpu.psw.cc, 1);
    let (_, _, step) = exec(&[0xED, 0x20, 0x0F, 0xFF, 0x00, 0x12], |_, _| ());
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
}

#[test]
fn the_arithmetic_of_two_operands() {
    // Short: AEBR, SEBR, MEEBR, DEBR 1,2 of 3 and 2.
    for (code, bits, cc, flags) in [
        (0x0A, 0x40A0_0000u64, 2, 0),
        (0x0B, ONE_E, 2, 0),
        (0x17, 0x40C0_0000, 3, 0),
        (0x0D, 0x3FC0_0000, 3, 0),
    ] {
        let (cpu, _, step) = exec(&[0xB3, code, 0xFF, 0x12], |c, _| {
            short(c, 1, THREE_E);
            short(c, 2, TWO_E);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.fp_reg(1), cpu.psw.cc, cpu.fpc),
            (bits << 32 | RIGHT, cc, flags)
        );
        others_unchanged(&cpu, &[1, 2]);
        // With storage, on no boundary.
        let (cpu, _, step) = exec(&[0xED, 0x10, 0x30, 0x21, 0xFF, code], |c, m| {
            short(c, 1, THREE_E);
            m.write(OPERAND + 1, &(TWO_E as u32).to_be_bytes()).unwrap();
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.fp_reg(1), cpu.psw.cc),
            (bits << 32 | RIGHT, cc),
            "{code:02X}"
        );
    }
    // Long: ADBR, SDBR, MDBR, DDBR 9,11 of 3 and 2.
    for (code, bits, cc) in [
        (0x1A, 0x4014_0000_0000_0000u64, 2),
        (0x1B, ONE_D, 2),
        (0x1C, 0x4018_0000_0000_0000, 3),
        (0x1D, 0x3FF8_0000_0000_0000, 3),
    ] {
        let (cpu, _, _) = exec(&rre(code, 9, 11), |c, _| {
            c.set_fp_reg(9, THREE_D);
            c.set_fp_reg(11, TWO_D);
        });
        assert_eq!((cpu.fp_reg(9), cpu.psw.cc), (bits, cc));
        let (cpu, _, _) = exec(&rxe(code, 9), |c, m| {
            c.set_fp_reg(9, THREE_D);
            m.write(OPERAND, &TWO_D.to_be_bytes()).unwrap();
        });
        assert_eq!((cpu.fp_reg(9), cpu.psw.cc), (bits, cc));
    }
    // An index register and a displacement of three digits:
    // ADB 9,X'FE4'(4,3) and AEB 1,X'FE4'(4,3).
    let (cpu, _, step) = exec(&[0xED, 0x94, 0x3F, 0xE4, 0x00, 0x1A], |c, m| {
        c.gpr[4] = 0x40;
        c.set_fp_reg(9, THREE_D);
        m.write(0x4024, &TWO_D.to_be_bytes()).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(9), 0x4014_0000_0000_0000);
    let (cpu, _, step) = exec(&[0xED, 0x14, 0x3F, 0xE4, 0x00, 0x0A], |c, m| {
        c.gpr[4] = 0x40;
        short(c, 1, THREE_E);
        m.write(0x4024, &(TWO_E as u32).to_be_bytes()).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(1), 0x40A0_0000 << 32 | RIGHT);
    // Extended: AXBR, SXBR, MXBR, DXBR 0,4.
    for (code, high, cc) in [
        (0x4A, 0x4001_4000_0000_0000u64, 2),
        (0x4B, ONE_X.0, 2),
        (0x4C, 0x4001_8000_0000_0000, 3),
        (0x4D, 0x3FFF_8000_0000_0000, 3),
    ] {
        let (cpu, _, _) = exec(&rre(code, 0, 4), |c, _| {
            pair(c, 0, THREE_X);
            pair(c, 4, TWO_X);
        });
        assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2), cpu.psw.cc), (high, 0, cc));
        for text in [rre(code, 2, 4), rre(code, 0, 6)] {
            let (_, _, step) = exec(&text, |_, _| ());
            assert_eq!(step, Step::ProgramInterruption(P::Specification));
        }
    }
    // SUBTRACT of equal numbers: +0 and the code 0, -0 by the mode.
    let (cpu, _, _) = exec(&rre(0x1B, 1, 1), |c, _| c.set_fp_reg(1, THREE_D));
    assert_eq!((cpu.fp_reg(1), cpu.psw.cc), (0, 0));
    let (cpu, _, _) = exec(&rre(0x1B, 1, 1), |c, _| {
        c.set_fp_reg(1, THREE_D);
        c.fpc = 3;
    });
    assert_eq!((cpu.fp_reg(1), cpu.psw.cc), (1 << 63, 0));
    // MDEBR 1,2 and MDEB: a long product of short numbers; MXDBR 4,2
    // and MXDB: an extended one of long numbers, R1 a pair.
    let (cpu, _, _) = exec(&rre(0x0C, 1, 2), |c, _| {
        short(c, 1, 0x7F7F_FFFF);
        short(c, 2, 0x7F7F_FFFF);
    });
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (0x4FEF_FFFF_C000_0020, 0));
    let (cpu, _, _) = exec(&rxe(0x0C, 1), |c, m| {
        short(c, 1, THREE_E);
        m.write(OPERAND, &(TWO_E as u32).to_be_bytes()).unwrap();
    });
    assert_eq!(cpu.fp_reg(1), 0x4018_0000_0000_0000);
    let (cpu, _, _) = exec(&rre(0x07, 4, 2), |c, _| {
        c.set_fp_reg(4, THREE_D);
        c.set_fp_reg(2, TWO_D);
    });
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), (0x4001_8000_0000_0000, 0));
    let (cpu, _, _) = exec(&rxe(0x07, 4), |c, m| {
        c.set_fp_reg(4, THREE_D);
        m.write(OPERAND, &THREE_D.to_be_bytes()).unwrap();
    });
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), (0x4002_2000_0000_0000, 0));
    for text in [rre(0x07, 2, 4), rxe(0x07, 6)] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
    }
    // An inexact result: the flag; with the mask the result placed and
    // the interruption, the code in the register's byte.
    let third = |c: &mut Cpu, _: &MainStorage| {
        short(c, 1, ONE_E);
        short(c, 2, THREE_E);
    };
    let (cpu, _, step) = exec(&rre(0x0D, 1, 2), third);
    assert_eq!(
        (step, cpu.fp_reg(1) >> 32, cpu.fpc),
        (Step::Executed, 0x3EAA_AAAB, SX)
    );
    let (cpu, mem, step) = exec(&rre(0x0D, 1, 2), |c, m| {
        third(c, m);
        c.fpc = XM | SI | 1;
    });
    data(&cpu, &mem, &step, 0x08);
    assert_eq!(
        (cpu.fp_reg(1) >> 32, cpu.fpc),
        (0x3EAA_AAAA, XM | SI | 0x0801)
    );
    // A flag is added to those that are one.
    let (cpu, _, _) = exec(&rre(0x0D, 1, 2), |c, m| {
        third(c, m);
        c.fpc = SI | 0x5500;
    });
    assert_eq!(cpu.fpc, SI | SX | 0x5500);
    // A division by zero with its mask: nothing placed, the code 40.
    let (cpu, mem, step) = exec(&rre(0x1D, 1, 2), |c, _| {
        c.set_fp_reg(1, ONE_D);
        c.set_fp_reg(2, 0);
        c.fpc = 0x4000_0000;
    });
    data(&cpu, &mem, &step, 0x40);
    assert_eq!(cpu.fp_reg(1), ONE_D);
    // ADD's condition code with a completed interruption.
    let (cpu, mem, step) = exec(&rre(0x0A, 1, 2), |c, _| {
        short(c, 1, 0xFF7F_FFFF);
        short(c, 2, 0xFF7F_FFFF);
        c.fpc = OM;
    });
    data(&cpu, &mem, &step, 0x20);
    assert_eq!((cpu.fp_reg(1) >> 32, old_cc(&mem)), (0x9FFF_FFFF, 1));
    // The operand in storage: the access before the arithmetic.
    let (cpu, _, step) = exec(&[0xED, 0x10, 0x40, 0x00, 0x00, 0x1A], |c, _| {
        c.set_fp_reg(1, SNAN_D);
        c.gpr[4] = 0x00FF_FFFC;
    });
    assert_eq!(
        (step, cpu.fpc, cpu.fp_reg(1)),
        (Step::ProgramInterruption(P::Addressing), 0, SNAN_D)
    );
}

#[test]
fn the_square_roots() {
    // SQEBR 1,2, SQDBR 9,11, SQXBR 0,4; SQEB, SQDB.
    let (cpu, _, step) = exec(&[0xB3, 0x14, 0xFF, 0x12], |c, _| {
        short(c, 1, 0);
        short(c, 2, 0x4080_0000);
    });
    assert_eq!(
        (step, cpu.fp_reg(1), cpu.psw.cc),
        (Step::Executed, TWO_E << 32 | RIGHT, 3)
    );
    let (cpu, _, _) = exec(&rre(0x15, 9, 11), |c, _| c.set_fp_reg(11, TWO_D));
    assert_eq!((cpu.fp_reg(9), cpu.fpc), (0x3FF6_A09E_667F_3BCD, SX));
    let (cpu, _, _) = exec(&rre(0x16, 0, 4), |c, _| pair(c, 4, TWO_X));
    assert_eq!(cpu.fp_reg(0), 0x3FFF_6A09_E667_F3BC);
    assert_eq!(cpu.fp_reg(2), 0xC908_B2FB_1366_EA95);
    let (cpu, _, _) = exec(&rxe(0x14, 1), |c, m| {
        short(c, 1, 0);
        m.write(OPERAND, &[0x41, 0x10, 0, 0]).unwrap();
    });
    assert_eq!(cpu.fp_reg(1), THREE_E << 32 | RIGHT);
    let (cpu, _, _) = exec(&rxe(0x15, 1), |_, m| {
        m.write(OPERAND, &0x4010_0000_0000_0000u64.to_be_bytes())
            .unwrap()
    });
    assert_eq!(cpu.fp_reg(1), TWO_D);
    for text in [rre(0x16, 2, 4), rre(0x16, 0, 6)] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
    }
    // Of a number less than zero: the default NaN and the flag, or the
    // interruption.
    let (cpu, _, _) = exec(&rre(0x15, 9, 11), |c, _| c.set_fp_reg(11, ONE_D | 1 << 63));
    assert_eq!((cpu.fp_reg(9), cpu.fpc), (0x7FF8_0000_0000_0000, SI));
    let (cpu, mem, step) = exec(&rre(0x15, 9, 11), |c, _| {
        c.set_fp_reg(11, ONE_D | 1 << 63);
        c.fpc = IM;
    });
    data(&cpu, &mem, &step, 0x80);
    assert_eq!(cpu.fp_reg(9), before(9));
}

#[test]
fn multiply_and_add_and_multiply_and_subtract() {
    // MAEBR 1,3,2 = 3 * 2 + 1, MSEBR = 3 * 2 - 1; R1 in bits 16-19.
    for (code, bits) in [(0x0E, 0x40E0_0000u64), (0x0F, 0x40A0_0000)] {
        let (cpu, _, step) = exec(&rrf(code, 1, 15, 3, 2), |c, _| {
            short(c, 1, ONE_E);
            short(c, 3, THREE_E);
            short(c, 2, TWO_E);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.fp_reg(1), cpu.psw.cc, cpu.fpc),
            (bits << 32 | RIGHT, 3, 0)
        );
        others_unchanged(&cpu, &[1, 2, 3]);
        // MAEB, MSEB 1,3,X'20'(,3): R1 in bits 32-35.
        let (cpu, _, _) = exec(&[0xED, 0x30, 0x30, 0x21, 0x1F, code], |c, m| {
            short(c, 1, ONE_E);
            short(c, 3, THREE_E);
            m.write(OPERAND + 1, &(TWO_E as u32).to_be_bytes()).unwrap();
        });
        assert_eq!(cpu.fp_reg(1), bits << 32 | RIGHT);
    }
    for (code, bits) in [
        (0x1E, 0x401C_0000_0000_0000u64),
        (0x1F, 0x4014_0000_0000_0000),
    ] {
        let (cpu, _, _) = exec(&rrf(code, 8, 0, 9, 10), |c, _| {
            c.set_fp_reg(8, ONE_D);
            c.set_fp_reg(9, THREE_D);
            c.set_fp_reg(10, TWO_D);
        });
        assert_eq!(cpu.fp_reg(8), bits);
        let (cpu, _, _) = exec(&rxf(code, 8, 9), |c, m| {
            c.set_fp_reg(8, ONE_D);
            c.set_fp_reg(9, THREE_D);
            m.write(OPERAND, &TWO_D.to_be_bytes()).unwrap();
        });
        assert_eq!(cpu.fp_reg(8), bits);
    }
    // The product is not rounded: (1 + u)^2 - (1 + 2u) = u^2.
    let (cpu, _, _) = exec(&rrf(0x0F, 1, 0, 3, 2), |c, _| {
        short(c, 1, ONE_E + 2);
        short(c, 3, ONE_E + 1);
        short(c, 2, ONE_E + 1);
    });
    assert_eq!((cpu.fp_reg(1) >> 32, cpu.fpc), (0x2880_0000, 0));
    // The operand in storage: the access before the arithmetic.
    let (cpu, _, step) = exec(&[0xED, 0x30, 0x40, 0x00, 0x10, 0x1E], |c, _| {
        c.set_fp_reg(1, SNAN_D);
        c.gpr[4] = 0x00FF_FFFC;
    });
    assert_eq!(
        (step, cpu.fpc),
        (Step::ProgramInterruption(P::Addressing), 0)
    );
}

#[test]
fn load_fp_integer_and_the_conversions() {
    // FIEBR 1,M3,2, FIDBR, FIXBR 0,M3,4 of 2.5.
    let (cpu, _, step) = exec(&rrf(0x57, 4, 15, 1, 2), |c, _| {
        short(c, 1, 0);
        short(c, 2, 0x4020_0000);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.fp_reg(1), cpu.fpc, cpu.psw.cc),
        (TWO_E << 32 | RIGHT, SX, 3)
    );
    let (cpu, _, _) = exec(&rrf(0x5F, 1, 0, 9, 11), |c, _| {
        c.set_fp_reg(11, 0x4004_0000_0000_0000)
    });
    assert_eq!(cpu.fp_reg(9), THREE_D);
    let (cpu, _, _) = exec(&rrf(0x47, 7, 0, 0, 4), |c, _| {
        pair(c, 4, (0xC000_4000_0000_0000, 0))
    });
    assert_eq!((cpu.fp_reg(0), cpu.fp_reg(2)), (THREE_X.0 | 1 << 63, 0));
    // The modifier 0 is the register's mode.
    let (cpu, _, _) = exec(&rrf(0x5F, 0, 0, 9, 11), |c, _| {
        c.set_fp_reg(11, 0x4004_0000_0000_0000);
        c.fpc = 2;
    });
    assert_eq!(cpu.fp_reg(9), THREE_D);
    // CFEBR 5,M3,2, CFDBR, CFXBR: the general register, the code.
    let (cpu, _, step) = exec(&rrf(0x98, 5, 15, 5, 2), |c, _| short(c, 2, 0xC020_0000));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (0xFFFF_FFFE, 1, SX));
    others_unchanged(&cpu, &[2]);
    let (cpu, _, _) = exec(&rrf(0x99, 6, 0, 5, 11), |c, _| {
        c.set_fp_reg(11, 0x4004_0000_0000_0000)
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc), (3, 2));
    let (cpu, _, _) = exec(&rrf(0x9A, 4, 0, 5, 4), |c, _| pair(c, 4, (0, 0)));
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (0, 0, 0));
    // The special case: the greatest integer, the code 3, two flags;
    // with the invalid mask nothing.
    let (cpu, _, _) = exec(&rrf(0x99, 5, 0, 5, 2), |c, _| {
        c.set_fp_reg(2, 0x41E0_0000_0000_0000)
    });
    assert_eq!((cpu.gpr[5], cpu.psw.cc, cpu.fpc), (0x7FFF_FFFF, 3, SI | SX));
    let (cpu, mem, step) = exec(&rrf(0x99, 5, 0, 5, 2), |c, _| {
        c.set_fp_reg(2, 0x41E0_0000_0000_0000);
        c.fpc = IM;
    });
    data(&cpu, &mem, &step, 0x80);
    assert_eq!((cpu.gpr[5], old_cc(&mem)), (general(5), 3));
    // An inexact result with its mask: placed, and the interruption.
    let (cpu, mem, step) = exec(&rrf(0x98, 6, 0, 5, 2), |c, _| {
        short(c, 2, 0x3F33_3333);
        c.fpc = XM;
    });
    data(&cpu, &mem, &step, 0x0C);
    assert_eq!((cpu.gpr[5], old_cc(&mem)), (1, 2));
    // A modifier that is none: 2, 3 and 8 to 15, before the registers.
    for modifier in [2, 3, 8, 15] {
        for text in [
            rrf(0x57, modifier, 0, 1, 2),
            rrf(0x98, modifier, 0, 5, 2),
            rrf(0x9A, modifier, 0, 5, 2),
        ] {
            let (cpu, _, step) = exec(&text, |c, _| short(c, 2, 0x4020_0000));
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{text:02X?}"
            );
            assert_eq!(
                (cpu.gpr[5], cpu.fp_reg(1), cpu.fpc),
                (general(5), before(1), 0)
            );
        }
    }
    for text in [
        rrf(0x47, 4, 0, 2, 4),
        rrf(0x47, 4, 0, 0, 6),
        rrf(0x9A, 4, 0, 5, 2),
    ] {
        let (_, _, step) = exec(&text, |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
    }
    // CEFBR 1,5, CDFBR, CXFBR 4,5: bits 16-23 are ignored.
    let (cpu, _, step) = exec(&[0xB3, 0x94, 0xFF, 0x15], |c, _| {
        short(c, 1, 0);
        c.gpr[5] = 0x0100_0001;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.fp_reg(1), cpu.fpc, cpu.psw.cc),
        (0x4B80_0000 << 32 | RIGHT, SX, 3)
    );
    // An integer below zero: CEFBR and CDFBR of -3.
    let (cpu, _, _) = exec(&rre(0x94, 1, 5), |c, _| {
        short(c, 1, 0);
        c.gpr[5] = 0xFFFF_FFFD;
    });
    assert_eq!(
        (cpu.fp_reg(1), cpu.fpc),
        ((THREE_E | 1 << 31) << 32 | RIGHT, 0)
    );
    let (cpu, _, _) = exec(&rre(0x95, 1, 5), |c, _| c.gpr[5] = 0xFFFF_FFFD);
    assert_eq!((cpu.fp_reg(1), cpu.fpc), (THREE_D | 1 << 63, 0));
    let (cpu, _, _) = exec(&rre(0x96, 4, 5), |c, _| c.gpr[5] = 3);
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), THREE_X);
    let (cpu, _, _) = exec(&rre(0x96, 4, 5), |c, _| c.gpr[5] = 0);
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), (0, 0));
    let (_, _, step) = exec(&rre(0x96, 2, 5), |_, _| ());
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
}

#[test]
fn divide_to_integer() {
    // DIEBR 0,6,4,M4 of 7 and 2: the remainder in R1, the quotient in
    // R3 (bits 16-19), the modifier in bits 20-23.
    let seven = |c: &mut Cpu, _: &MainStorage| {
        short(c, 0, 0x40E0_0000);
        short(c, 4, TWO_E);
        short(c, 6, 0);
    };
    let (cpu, _, step) = exec(&rrf(0x53, 6, 4, 0, 4), seven);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(0), 0xBF80_0000 << 32 | RIGHT);
    assert_eq!(cpu.fp_reg(6), 0x4080_0000 << 32 | RIGHT);
    assert_eq!((cpu.psw.cc, cpu.fpc), (0, 0));
    others_unchanged(&cpu, &[0, 4, 6]);
    let (cpu, _, _) = exec(&rrf(0x53, 6, 5, 0, 4), seven);
    assert_eq!((cpu.fp_reg(0) >> 32, cpu.fp_reg(6) >> 32), (ONE_E, THREE_E));
    let (cpu, _, _) = exec(&rrf(0x53, 6, 0, 0, 4), |c, m| {
        seven(c, m);
        c.fpc = 1;
    });
    assert_eq!((cpu.fp_reg(0) >> 32, cpu.fp_reg(6) >> 32), (ONE_E, THREE_E));
    // DIDBR 9,11,10,M4: a partial quotient, the code 2.
    let (cpu, _, _) = exec(&rrf(0x5B, 11, 4, 9, 10), |c, _| {
        c.set_fp_reg(9, 0x4630_0000_0000_0000); // 2^100
        c.set_fp_reg(10, THREE_D);
    });
    assert_eq!(cpu.psw.cc, 2);
    assert_eq!(cpu.fp_reg(11), 0x4615_5555_5555_5555);
    assert_eq!(cpu.fp_reg(9), 0x42D0_0000_0000_0000);
    // DIEBR by a denormalized number: a quotient of 25 bits that is no
    // integer (23089974.73) is a partial one, toward zero whatever the
    // modifier, and the remainder exact. The oracle has final results
    // there (H91).
    for modifier in [4, 6] {
        let (cpu, _, _) = exec(&rrf(0x53, 6, modifier, 0, 4), |c, _| {
            short(c, 0, 0x8C7A_6442);
            short(c, 4, 0x805A_F7AE);
        });
        assert_eq!(cpu.psw.cc, 2);
        assert_eq!(
            (cpu.fp_reg(0) >> 32, cpu.fp_reg(6) >> 32),
            (0x8042_574C, 0x4BB0_299B)
        );
    }
    // An infinity as the dividend: the default NaN in both, the code
    // 1; with the mask nothing, and the code stays.
    let infinite = |c: &mut Cpu, _: &MainStorage| {
        c.set_fp_reg(9, 0x7FF0_0000_0000_0000);
        c.set_fp_reg(10, THREE_D);
    };
    let (cpu, _, _) = exec(&rrf(0x5B, 11, 4, 9, 10), infinite);
    assert_eq!(
        (cpu.fp_reg(9), cpu.fp_reg(11)),
        (0x7FF8 << 48, 0x7FF8 << 48)
    );
    assert_eq!((cpu.psw.cc, cpu.fpc), (1, SI));
    let (cpu, mem, step) = exec(&rrf(0x5B, 11, 4, 9, 10), |c, m| {
        infinite(c, m);
        c.fpc = IM;
    });
    data(&cpu, &mem, &step, 0x80);
    assert_eq!((cpu.fp_reg(11), old_cc(&mem)), (before(11), 3));
    // A tiny final remainder with the underflow mask: both placed, the
    // code 0 and the interruption.
    let (cpu, mem, step) = exec(&rrf(0x53, 6, 5, 0, 4), |c, _| {
        short(c, 0, 3);
        short(c, 4, 2);
        c.fpc = UM;
    });
    data(&cpu, &mem, &step, 0x10);
    assert_eq!(
        (cpu.fp_reg(0) >> 32, cpu.fp_reg(6) >> 32, old_cc(&mem)),
        (0x5500_0000, ONE_E, 0)
    );
    // The same register twice, or a modifier that is none.
    for text in [
        rrf(0x53, 0, 4, 0, 4),
        rrf(0x53, 6, 4, 4, 4),
        rrf(0x5B, 4, 4, 0, 4),
        rrf(0x53, 6, 2, 0, 4),
        rrf(0x5B, 6, 3, 0, 4),
        rrf(0x5B, 6, 8, 0, 4),
    ] {
        let (cpu, _, step) = exec(&text, seven);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!((cpu.fp_reg(0) >> 32, cpu.fpc), (0x40E0_0000, 0));
    }
}

#[test]
fn the_data_exception_code_and_the_register() {
    // A data exception of another kind has its code in the register's
    // byte too, while the control bit is one: a decimal one, zero.
    let ap = [0xFA, 0x00, 0x30, 0x20, 0x30, 0x21];
    let (cpu, mem, step) = exec(&ap, |c, m| {
        m.write(OPERAND, &[0xFF, 0xFF]).unwrap();
        c.fpc = 0xF8F8_5503;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!((mem.read_u32(144).unwrap(), cpu.fpc), (0, 0xF8F8_0003));
    let (cpu, _, _) = exec(&ap, |c, m| {
        m.write(OPERAND, &[0xFF, 0xFF]).unwrap();
        c.fpc = 0xF8F8_5503;
        c.cr[0] &= !AFP;
    });
    assert_eq!(cpu.fpc, 0xF8F8_5503);
    // Another program interruption leaves the byte.
    let (cpu, _, step) = exec(&rre(0x42, 2, 4), |c, _| c.fpc = 0x0000_5500);
    assert_eq!(
        (step, cpu.fpc),
        (Step::ProgramInterruption(P::Specification), 0x5500)
    );
    // Without the facility the register gets no code.
    let (mut cpu, mem) = machine();
    cpu.facilities.remove(facility(FACILITY));
    mem.write(0x1000, &ap).unwrap();
    mem.write(OPERAND, &[0xFF, 0xFF]).unwrap();
    cpu.fpc = 0x5500;
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(cpu.fpc, 0x5500);
}

#[test]
fn executed_by_execute_and_bound_to_the_facility() {
    // EX 0,X'100'(,3) of ADBR 1,2.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x31, 0x00], |c, m| {
        m.write(0x3100, &rre(0x1A, 1, 2)).unwrap();
        c.set_fp_reg(1, ONE_D);
        c.set_fp_reg(2, TWO_D);
        c.gpr[0] = 0;
    });
    assert_eq!(
        (step, cpu.fp_reg(1), cpu.psw.cc),
        (Step::Executed, THREE_D, 2)
    );
    assert_eq!(cpu.psw.address, 0x1004);
    // The standard facilities have none of the 87; the facility's name
    // brings the registers it requires.
    assert!(!S370_STANDARD_FACILITIES.contains(facility(FACILITY)));
    let installed = facilities(&[FACILITY.into()]).unwrap();
    assert!(installed.set.contains(facility(FACILITY)));
    assert!(installed.set.contains(facility(REGISTERS)));
    let texts: Vec<Vec<u8>> = vec![
        rre(0x8C, 5, 0),
        vec![0xB2, 0x99, 0x00, 0x03],
        vec![0xB2, 0x9C, 0x30, 0x20],
        vec![0xB2, 0x9D, 0x30, 0x20],
        rre(0x84, 5, 0),
        rre(0x02, 1, 2),
        rre(0x04, 1, 2),
        rre(0x09, 1, 2),
        rre(0x0A, 1, 2),
        rre(0x14, 1, 2),
        rre(0x44, 1, 2),
        rre(0x94, 1, 5),
        rrf(0x0E, 1, 0, 3, 2),
        rrf(0x57, 4, 0, 1, 2),
        rrf(0x98, 4, 0, 5, 2),
        rrf(0x53, 6, 4, 0, 4),
        rxe(0x04, 1),
        rxe(0x09, 1),
        rxe(0x10, 1),
        rxe(0x1A, 1),
        rxf(0x0E, 1, 3),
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
    }
}
