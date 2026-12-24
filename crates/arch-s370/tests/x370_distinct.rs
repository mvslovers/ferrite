//! z/Architecture's distinct-operands facility on an S/370: the thirteen
//! instructions of its forms of 32 bits, each as SA22-7832-12 defines
//! it. ARK, SRK, ALRK, SLRK, NRK, ORK and XRK of X'B9' have three
//! registers; AHIK and ALHSIK of X'EC' two registers and an immediate
//! operand of 16 bits; SRAK, SLAK, SRLK and SLLK of X'EB' two registers
//! and a number of positions.
//!
//! What the functions mean is tested in `ferrite_arch::general`; here
//! are the decoding, the order of the operands, the condition codes,
//! the overflow, the number of positions with and without the
//! long-displacement facility, EXECUTE, PER and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "distinct-operands";
const LONG: &str = "long-displacement";

const ARK: u8 = 0xF8;
const SRK: u8 = 0xF9;
const ALRK: u8 = 0xFA;
const SLRK: u8 = 0xFB;
const NRK: u8 = 0xF4;
const ORK: u8 = 0xF6;
const XRK: u8 = 0xF7;
const AHIK: u8 = 0xD8;
const ALHSIK: u8 = 0xDA;
const SRAK: u8 = 0xDC;
const SLAK: u8 = 0xDD;
const SRLK: u8 = 0xDE;
const SLLK: u8 = 0xDF;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with
/// condition code 3 and the facility; a program interruption leads to a
/// disabled wait at X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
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

/// An instruction of X'B9' with three registers (RRF-a): R3 in bits
/// 16-19, R1 and R2 in the fourth byte.
fn rrf(op: u8, r1: u8, r2: u8, r3: u8) -> [u8; 4] {
    [0xB9, op, r3 << 4, r1 << 4 | r2]
}

/// AHIK or ALHSIK (RIE-d): R1, R3, I2.
fn rie(op: u8, r1: u8, r3: u8, i2: u16) -> [u8; 6] {
    [0xEC, r1 << 4 | r3, (i2 >> 8) as u8, i2 as u8, 0x00, op]
}

/// A shift (RSY-a): R1, R3, the base, the displacement's low 12 bits
/// and its high 8.
fn rsy(op: u8, r1: u8, r3: u8, b2: u8, dl: u16, dh: u8) -> [u8; 6] {
    [
        0xEB,
        r1 << 4 | r3,
        b2 << 4 | (dl >> 8) as u8,
        dl as u8,
        dh,
        op,
    ]
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

/// The condition code in the program old PSW.
fn old_cc(mem: &MainStorage) -> u8 {
    (mem.read_u32(40).unwrap() >> 12 & 3) as u8
}

/// R1 = 5 after an instruction with the second operand in register 2
/// and the third in register 3, and the condition code.
fn three(op: u8, second: u32, third: u32) -> (u32, u8) {
    let (cpu, _, step) = exec(&rrf(op, 5, 2, 3), |cpu, _| {
        cpu.gpr[2] = second;
        cpu.gpr[3] = third;
        cpu.gpr[5] = 0xEEEE_EEEE;
    });
    assert_eq!(step, Step::Executed);
    // The operands stay, and the instruction has four bytes.
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (second, third));
    assert_eq!(cpu.psw.address, 0x1004);
    (cpu.gpr[5], cpu.psw.cc)
}

#[test]
fn the_sums_of_three_registers() {
    // ARK: R2 + R3, signed.
    assert_eq!(three(ARK, 0x1234_5678, 0x0000_0008), (0x1234_5680, 2));
    assert_eq!(three(ARK, 0x1234_5678, 0x8000_0008), (0x9234_5680, 1));
    assert_eq!(three(ARK, 0xFFFF_FFFF, 0x0000_0001), (0, 0));
    assert_eq!(three(ARK, 0x7FFF_FFFF, 0x0000_0001), (0x8000_0000, 3));
    assert_eq!(three(ARK, 0x8000_0008, 0x8000_0008), (0x0000_0010, 3));
    // ALRK: R2 + R3, unsigned; the carry is the code's left bit.
    assert_eq!(three(ALRK, 0x1234_5678, 0x8000_0008), (0x9234_5680, 1));
    assert_eq!(three(ALRK, 0, 0), (0, 0));
    assert_eq!(three(ALRK, 0xFFFF_FFFF, 0x0000_0001), (0, 2));
    assert_eq!(three(ALRK, 0x8000_0008, 0xFFFF_FFFF), (0x8000_0007, 3));
    assert_eq!(three(ALRK, 0x7FFF_FFFF, 0x0000_0001), (0x8000_0000, 1));
}

#[test]
fn the_third_operand_is_subtracted_from_the_second() {
    // SRK: R2 - R3, signed.
    assert_eq!(three(SRK, 0x0000_0009, 0x0000_0002), (0x0000_0007, 2));
    assert_eq!(three(SRK, 0x0000_0002, 0x0000_0009), (0xFFFF_FFF9, 1));
    assert_eq!(three(SRK, 0x1234_5678, 0x1234_5678), (0, 0));
    assert_eq!(three(SRK, 0x1234_5678, 0x8000_0008), (0x9234_5670, 3));
    assert_eq!(three(SRK, 0x8000_0000, 0x0000_0001), (0x7FFF_FFFF, 3));
    assert_eq!(three(SRK, 0x0000_0001, 0xFFFF_FFFF), (0x0000_0002, 2));
    // SLRK: R2 - R3, unsigned; a borrow is the code's left bit zero,
    // and condition code 0 cannot be.
    assert_eq!(three(SLRK, 0x0000_0009, 0x0000_0002), (0x0000_0007, 3));
    assert_eq!(three(SLRK, 0x0000_0002, 0x0000_0009), (0xFFFF_FFF9, 1));
    assert_eq!(three(SLRK, 0x1234_5678, 0x1234_5678), (0, 2));
    assert_eq!(three(SLRK, 0, 0), (0, 2));
    assert_eq!(three(SLRK, 0x8000_0008, 0x7FFF_FFFF), (0x0000_0009, 3));
    assert_eq!(three(SLRK, 0x7FFF_FFFF, 0x8000_0008), (0xFFFF_FFF7, 1));
}

#[test]
fn and_or_and_exclusive_or_of_three_registers() {
    assert_eq!(three(NRK, 0x1234_5678, 0x8000_00FF), (0x0000_0078, 1));
    assert_eq!(three(NRK, 0x1234_5678, 0xEDCB_A987), (0, 0));
    assert_eq!(three(ORK, 0x1234_5678, 0x8000_00FF), (0x9234_56FF, 1));
    assert_eq!(three(ORK, 0, 0), (0, 0));
    assert_eq!(three(XRK, 0x1234_5678, 0x8000_00FF), (0x9234_5687, 1));
    assert_eq!(three(XRK, 0x1234_5678, 0x1234_5678), (0, 0));
}

#[test]
fn the_result_may_have_the_register_of_an_operand() {
    let run = |text: [u8; 4]| {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.gpr[1] = 0x0000_0009;
            cpu.gpr[2] = 0x0000_0002;
        });
        assert_eq!(step, Step::Executed);
        (cpu.gpr[1], cpu.gpr[2], cpu.psw.cc)
    };
    // R1 is R2: 9 - 2 in register 1, and register 2 stays.
    assert_eq!(run(rrf(SRK, 1, 1, 2)), (7, 2, 2));
    // R1 is R3: 9 - 2 in register 2.
    assert_eq!(run(rrf(SRK, 2, 1, 2)), (9, 7, 2));
    // The other way round: 2 - 9.
    assert_eq!(run(rrf(SRK, 1, 2, 1)), (0xFFFF_FFF9, 2, 1));
    assert_eq!(run(rrf(SLRK, 2, 2, 1)), (9, 0xFFFF_FFF9, 1));
    // One register for all three.
    assert_eq!(run(rrf(ARK, 1, 1, 1)), (18, 2, 2));
    assert_eq!(run(rrf(SRK, 1, 1, 1)), (0, 2, 0));
    assert_eq!(run(rrf(SLRK, 1, 1, 1)), (0, 2, 2));
    assert_eq!(run(rrf(XRK, 2, 2, 2)), (9, 0, 0));
    assert_eq!(run(rrf(NRK, 2, 1, 1)), (9, 9, 1));
    // The immediate operand and the shifts.
    let (cpu, _, _) = exec(&rie(AHIK, 1, 1, 0xFFFF), |cpu, _| cpu.gpr[1] = 9);
    assert_eq!((cpu.gpr[1], cpu.psw.cc), (8, 2));
    let (cpu, _, _) = exec(&rsy(SLLK, 1, 1, 0, 4, 0), |cpu, _| cpu.gpr[1] = 9);
    assert_eq!((cpu.gpr[1], cpu.psw.cc), (0x90, 3));
}

#[test]
fn bits_that_are_not_assigned_are_ignored() {
    // Bits 20-23 of the format RRF-a.
    let mut text = rrf(ARK, 5, 2, 3);
    text[2] |= 0x0F;
    let (cpu, _, step) = exec(&text, |cpu, _| {
        cpu.gpr[2] = 7;
        cpu.gpr[3] = 8;
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 15, 2));
    // Bits 32-39 of the format RIE-d.
    for op in [AHIK, ALHSIK] {
        let mut text = rie(op, 5, 3, 0x0001);
        text[4] = 0xFF;
        let (cpu, _, step) = exec(&text, |cpu, _| cpu.gpr[3] = 8);
        assert_eq!((step, cpu.gpr[5]), (Step::Executed, 9), "{op:02X}");
    }
}

#[test]
fn the_immediate_operand_of_16_bits_has_its_sign() {
    let run = |op: u8, third: u32, i2: u16| {
        let (cpu, _, step) = exec(&rie(op, 5, 3, i2), |cpu, _| {
            cpu.gpr[3] = third;
            cpu.gpr[5] = 0xEEEE_EEEE;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[3], cpu.psw.address), (third, 0x1006));
        (cpu.gpr[5], cpu.psw.cc)
    };
    // AHIK: R3 + I2, signed.
    assert_eq!(run(AHIK, 0x1234_5678, 0x0001), (0x1234_5679, 2));
    assert_eq!(run(AHIK, 0x1234_5678, 0xFFFF), (0x1234_5677, 2));
    assert_eq!(run(AHIK, 0x0000_0001, 0xFFFF), (0, 0));
    assert_eq!(run(AHIK, 0x0000_0000, 0x8000), (0xFFFF_8000, 1));
    assert_eq!(run(AHIK, 0x7FFF_FFFF, 0x0001), (0x8000_0000, 3));
    assert_eq!(run(AHIK, 0x8000_0000, 0xFFFF), (0x7FFF_FFFF, 3));
    assert_eq!(run(AHIK, 0x7FFF_8000, 0x7FFF), (0x7FFF_FFFF, 2));
    // ALHSIK: R3 + I2, unsigned, I2 with its sign. A positive I2: the
    // carry of the sum.
    assert_eq!(run(ALHSIK, 0x1234_5678, 0x0001), (0x1234_5679, 1));
    assert_eq!(run(ALHSIK, 0, 0), (0, 0));
    assert_eq!(run(ALHSIK, 0xFFFF_FFFF, 0x0001), (0, 2));
    assert_eq!(run(ALHSIK, 0xFFFF_FFFF, 0x7FFF), (0x0000_7FFE, 3));
    // A negative I2: the code of a logical subtraction, never 0.
    assert_eq!(run(ALHSIK, 0x0000_0001, 0xFFFF), (0, 2));
    assert_eq!(run(ALHSIK, 0xFFFF_FFFF, 0xFFFF), (0xFFFF_FFFE, 3));
    assert_eq!(run(ALHSIK, 0x8000_0008, 0x8000), (0x7FFF_8008, 3));
    assert_eq!(run(ALHSIK, 0x0000_0000, 0xFFFF), (0xFFFF_FFFF, 1));
    assert_eq!(run(ALHSIK, 0x0000_7FFF, 0x8000), (0xFFFF_FFFF, 1));
}

/// R1 = 5 after a shift of register 3 by `positions`, and the condition
/// code, which was 3.
fn shifted(op: u8, third: u32, positions: u16) -> (u32, u8) {
    let (cpu, _, step) = exec(&rsy(op, 5, 3, 0, positions, 0), |cpu, _| {
        cpu.gpr[3] = third;
        cpu.gpr[5] = 0xEEEE_EEEE;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[3], cpu.psw.address), (third, 0x1006));
    (cpu.gpr[5], cpu.psw.cc)
}

#[test]
fn the_arithmetic_shifts_keep_the_sign() {
    assert_eq!(shifted(SRAK, 0x1234_5678, 4), (0x0123_4567, 2));
    assert_eq!(shifted(SRAK, 0x8000_0008, 4), (0xF800_0000, 1));
    assert_eq!(shifted(SRAK, 0x0000_0008, 4), (0, 0));
    assert_eq!(shifted(SRAK, 0x8000_0008, 0), (0x8000_0008, 1));
    assert_eq!(shifted(SRAK, 0x8000_0008, 32), (0xFFFF_FFFF, 1));
    assert_eq!(shifted(SRAK, 0x7FFF_FFFF, 63), (0, 0));
    assert_eq!(shifted(SLAK, 0x0000_0001, 4), (0x0000_0010, 2));
    assert_eq!(shifted(SLAK, 0xFFFF_FFFF, 4), (0xFFFF_FFF0, 1));
    assert_eq!(shifted(SLAK, 0, 4), (0, 0));
    // A bit unlike the sign leaves: condition code 3, the sign stays.
    assert_eq!(shifted(SLAK, 0x1234_5678, 4), (0x2345_6780, 3));
    assert_eq!(shifted(SLAK, 0x8000_0008, 4), (0x8000_0080, 3));
    // 31 to 63 positions leave zero or the maximum negative number.
    for n in [31, 32, 33, 62, 63] {
        assert_eq!(shifted(SLAK, 0x1234_5678, n), (0, 3), "{n}");
        assert_eq!(shifted(SLAK, 0xFFFF_FFFF, n), (0x8000_0000, 1), "{n}");
        assert_eq!(shifted(SLAK, 0x8000_0008, n), (0x8000_0000, 3), "{n}");
    }
}

#[test]
fn the_logical_shifts_leave_the_condition_code() {
    assert_eq!(shifted(SRLK, 0x1234_5678, 4), (0x0123_4567, 3));
    assert_eq!(shifted(SRLK, 0x8000_0008, 4), (0x0800_0000, 3));
    assert_eq!(shifted(SRLK, 0xFFFF_FFFF, 31), (1, 3));
    assert_eq!(shifted(SLLK, 0x1234_5678, 4), (0x2345_6780, 3));
    assert_eq!(shifted(SLLK, 0xFFFF_FFFF, 31), (0x8000_0000, 3));
    for op in [SRLK, SLLK] {
        assert_eq!(shifted(op, 0x1234_5678, 0), (0x1234_5678, 3));
        for n in [32, 33, 63] {
            assert_eq!(shifted(op, 0xFFFF_FFFF, n), (0, 3), "{op:02X} {n}");
        }
        // A result of zero with another condition code before.
        let (cpu, _, _) = exec(&rsy(op, 5, 3, 0, 40, 0), |cpu, _| {
            cpu.gpr[3] = 0xFFFF_FFFF;
            cpu.psw.cc = 1;
        });
        assert_eq!((cpu.gpr[5], cpu.psw.cc), (0, 1));
    }
}

#[test]
fn the_number_of_positions_is_six_bits_of_the_second_operand_address() {
    // SLLK 5,3,D2(7) with register 3 = 1: the result tells the number.
    let positions = |b2: u8, base: u32, dl: u16, dh: u8, long: bool| {
        let (cpu, _, step) = exec(&rsy(SLLK, 5, 3, b2, dl, dh), |cpu, _| {
            cpu.gpr[3] = 1;
            cpu.gpr[7] = base;
            if long {
                cpu.facilities.insert(facility(LONG));
            }
        });
        assert_eq!(step, Step::Executed);
        match cpu.gpr[5] {
            0 => None,
            v => Some(v.trailing_zeros()),
        }
    };
    for long in [false, true] {
        assert_eq!(positions(0, 0, 4, 0, long), Some(4));
        // 64 positions are none, 68 are four: the address's other
        // bits are ignored.
        assert_eq!(positions(0, 0, 64, 0, long), Some(0));
        assert_eq!(positions(0, 0, 68, 0, long), Some(4));
        assert_eq!(positions(0, 0, 0xFFF, 0, long), None);
        assert_eq!(positions(0, 0, 0xFDF, 0, long), Some(31));
        // The base register counts, register 0 as a base does not.
        assert_eq!(positions(7, 3, 4, 0, long), Some(7));
        assert_eq!(positions(7, 0xFFFF_FFC2, 3, 0, long), Some(5));
        assert_eq!(positions(7, 0x0000_003F, 2, 0, long), Some(1));
        // The displacement's high part cannot reach the six bits,
        // whether it is part of the displacement or ignored.
        assert_eq!(positions(0, 0, 4, 0x01, long), Some(4));
        assert_eq!(positions(0, 0, 4, 0xFF, long), Some(4));
        assert_eq!(positions(7, 3, 0xFFF, 0xFF, long), Some(2));
    }
    // The base for each of the four.
    for (op, expect) in [
        (SRAK, 0xFF80_0000u32),
        (SLAK, 0x8000_0800),
        (SRLK, 0x0080_0000),
        (SLLK, 0x0000_0800),
    ] {
        let (cpu, _, _) = exec(&rsy(op, 5, 3, 7, 5, 0), |cpu, _| {
            cpu.gpr[3] = 0x8000_0008;
            cpu.gpr[7] = 3;
        });
        assert_eq!(cpu.gpr[5], expect, "{op:02X}");
    }
}

#[test]
fn an_overflow_interrupts_when_its_mask_is_one() {
    let cases: [(Vec<u8>, u32, u32, u32); 5] = [
        (rrf(ARK, 5, 2, 3).to_vec(), 0x7FFF_FFFF, 1, 0x8000_0000),
        (rrf(SRK, 5, 2, 3).to_vec(), 0x8000_0000, 1, 0x7FFF_FFFF),
        (
            rie(AHIK, 5, 2, 0x0001).to_vec(),
            0x7FFF_FFFF,
            0,
            0x8000_0000,
        ),
        (
            rie(AHIK, 5, 2, 0xFFFF).to_vec(),
            0x8000_0000,
            0,
            0x7FFF_FFFF,
        ),
        (
            rsy(SLAK, 5, 2, 0, 4, 0).to_vec(),
            0x1234_5678,
            0,
            0x2345_6780,
        ),
    ];
    for (text, second, third, result) in cases {
        let length = text.len() as u32;
        // Without the mask: condition code 3 and the result.
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.gpr[2] = second;
            cpu.gpr[3] = third;
            cpu.psw.cc = 0;
        });
        assert_eq!(
            (step, cpu.gpr[5], cpu.psw.cc),
            (Step::Executed, result, 3),
            "{text:02X?}"
        );
        // With it the result is in the register all the same, and the
        // old PSW has condition code 3 and the next instruction.
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            cpu.gpr[2] = second;
            cpu.gpr[3] = third;
            cpu.psw.program_mask = 0x8;
            cpu.psw.cc = 0;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::FixedPointOverflow),
            "{text:02X?}"
        );
        assert_eq!((cpu.gpr[5], interruption(&mem)), (result, length << 16 | 8));
        assert_eq!(old_cc(&mem), 3);
        assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
    }
    // The logical ones and the shifts to the right never interrupt.
    let quiet: [Vec<u8>; 6] = [
        rrf(ALRK, 5, 2, 3).to_vec(),
        rrf(SLRK, 5, 3, 2).to_vec(),
        rie(ALHSIK, 5, 2, 0x7FFF).to_vec(),
        rsy(SRAK, 5, 2, 0, 4, 0).to_vec(),
        rsy(SLLK, 5, 2, 0, 4, 0).to_vec(),
        rsy(SRLK, 5, 2, 0, 4, 0).to_vec(),
    ];
    for text in quiet {
        let (_, _, step) = exec(&text, |cpu, _| {
            cpu.gpr[2] = 0xFFFF_FFFF;
            cpu.gpr[3] = 0xFFFF_FFFF;
            cpu.psw.program_mask = 0x8;
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn by_execute() {
    // EX 6,X'800' ORs register 6 into the second byte: another R1 and
    // R3 for AHIK and for a shift; the address after is EXECUTE's.
    let (cpu, _, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rie(AHIK, 0, 0, 0xFFFE)).unwrap();
        cpu.gpr[6] = 0x0000_0053;
        cpu.gpr[3] = 0x0000_0009;
    });
    assert_eq!((step, cpu.gpr[5]), (Step::Executed, 7));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (2, 0x1004));
    let (cpu, _, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(SRLK, 0, 0, 0, 8, 0)).unwrap();
        cpu.gpr[6] = 0x0000_0053;
        cpu.gpr[3] = 0x0000_0900;
    });
    assert_eq!((step, cpu.gpr[5]), (Step::Executed, 9));
    // The second byte of X'B9' is part of the operation code: X'B9F8'
    // with X'01' is ARK made SRK.
    let (cpu, _, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rrf(ARK, 5, 2, 3)).unwrap();
        cpu.gpr[6] = 0x0000_0001;
        cpu.gpr[2] = 9;
        cpu.gpr[3] = 2;
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 7, 2));
    // An exception of the target has EXECUTE's length.
    let (cpu, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(SLAK, 5, 3, 0, 1, 0)).unwrap();
        cpu.gpr[3] = 0x4000_0000;
        cpu.psw.program_mask = 0x8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
    assert_eq!((cpu.gpr[5], interruption(&mem)), (0, 4 << 16 | 8));
}

/// The thirteen, each with R1 = 5, the operands in registers 2 and 3.
fn all() -> Vec<Vec<u8>> {
    let mut texts: Vec<Vec<u8>> = [ARK, SRK, ALRK, SLRK, NRK, ORK, XRK]
        .iter()
        .map(|op| rrf(*op, 5, 2, 3).to_vec())
        .collect();
    for op in [AHIK, ALHSIK] {
        texts.push(rie(op, 5, 3, 0x0001).to_vec());
    }
    for op in [SRAK, SLAK, SRLK, SLLK] {
        texts.push(rsy(op, 5, 3, 0, 1, 0).to_vec());
    }
    texts
}

fn operands(cpu: &mut Cpu) {
    cpu.gpr[2] = 0x0000_0009;
    cpu.gpr[3] = 0x0000_0006;
    cpu.gpr[5] = 5;
}

#[test]
fn what_they_place_in_a_register_is_a_per_event() {
    let per = |text: &[u8], cr9: u32| {
        exec(text, |cpu, _| {
            operands(cpu);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
        })
    };
    for text in all() {
        // The result's register is register 5.
        let (cpu, mem, step) = per(&text, 0x1000_0400);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_ne!(cpu.gpr[5], 5);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{text:02X?}");
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        // Not for the registers of the operands, which stay.
        let (_, _, step) = per(&text, 0x1000_FBFF);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn all_of_them_in_the_problem_state() {
    let texts = all();
    assert_eq!(texts.len(), 13);
    for text in texts {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            operands(cpu);
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_ne!(cpu.gpr[5], 5, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // facilities of the instructions beside these.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                operands(cpu);
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [
                        LONG,
                        "n3-instructions",
                        "extended-immediate",
                        "general-instructions-extension",
                    ] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!((cpu.gpr[5], old_cc(&mem)), (5, 3));
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them_and_the_extension_has_the_facility() {
    // distinct-operands alone, without the long-displacement facility
    // and the facilities of the other instructions of X'B9', X'EB' and
    // X'EC': the thirteen execute.
    for text in all() {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            operands(cpu);
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_ne!(cpu.gpr[5], 5, "{text:02X?}");
    }
    // The instructions beside them stay their facilities': CRJ of
    // X'EC', RLL of X'EB', LRVR of X'B9'.
    for (text, theirs) in [
        (
            vec![0xEC, 0x12, 0x00, 0x04, 0x80, 0x76],
            "general-instructions-extension",
        ),
        (vec![0xEB, 0x12, 0x00, 0x04, 0x00, 0x1D], "n3-instructions"),
        (vec![0xB9, 0x1F, 0x00, 0x14], "n3-instructions"),
    ] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(cpu.not_installed.expect("noted").facility.id, theirs);
    }
    // It requires no other facility (SA22-7832-12, p. 1-9).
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
    // The facility's forms for registers of 64 bits, which Hercules has
    // not in S/370 mode (measured): AGRK, SGRK, ALGRK, SLGRK (X'B9E8'
    // to X'B9EB'), NGRK, OGRK, XGRK (X'B9E4', X'B9E6', X'B9E7'), AGHIK
    // and ALGHSIK (X'ECD9', X'ECDB'); the single shifts of 64 bits
    // (X'EB0A' to X'EB0D'); and the codes between that are not
    // assigned. Not in the catalogue, an operation exception, and
    // nothing for the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0xE4, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xEB, 0xF5, 0xFC, 0xFD] {
        texts.push(rrf(op, 5, 2, 3).to_vec());
    }
    for op in [0xD9, 0xDB] {
        texts.push(rie(op, 5, 3, 0x0001).to_vec());
    }
    for op in [0x0A, 0x0B, 0x0C, 0x0D, 0xDB, 0xE0] {
        texts.push(rsy(op, 5, 3, 0, 1, 0).to_vec());
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            operands(cpu);
            for f in S370_FACILITIES {
                if f.id == "hercules-370-extension" {
                    for member in f.members {
                        cpu.facilities.insert(facility(member));
                    }
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(interruption(&mem), (text.len() as u32) << 16 | 0x0001);
        assert_eq!(cpu.gpr[5], 5);
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
