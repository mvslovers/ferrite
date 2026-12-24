//! z/Architecture's extended-immediate facility on an S/370: the
//! seventeen instructions of its forms of 32 bits that Hercules has in
//! S/370 mode, each as SA22-7832-12 defines it. AFI, ALFI, SLFI, CFI
//! and CLFI of X'C2' and IILF, NILF, OILF, XILF and LLILF of X'C0' have
//! an immediate operand of 32 bits; LBR, LHR, LLCR and LLHR load a byte
//! or a halfword of a register; LT, LLC and LLH load from storage.
//!
//! What the functions mean is tested in `ferrite_arch::general`; here
//! are the decoding, the operands, the condition codes, the exceptions,
//! the displacement with and without the long-displacement facility,
//! EXECUTE, PER and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "extended-immediate";

/// The first byte of an operation code of the RIL format and its last
/// four bits.
type Op = (u8, u8);

/// An instruction with an immediate operand, R1 before, I2, R1 after and
/// the condition code.
type Case = (Op, u32, u32, u32, u8);
const LONG: &str = "long-displacement";

const AFI: Op = (0xC2, 0x9);
const ALFI: Op = (0xC2, 0xB);
const SLFI: Op = (0xC2, 0x5);
const CFI: Op = (0xC2, 0xD);
const CLFI: Op = (0xC2, 0xF);
const IILF: Op = (0xC0, 0x9);
const NILF: Op = (0xC0, 0xB);
const OILF: Op = (0xC0, 0xD);
const XILF: Op = (0xC0, 0x7);
const LLILF: Op = (0xC0, 0xF);
const LBR: u8 = 0x26;
const LHR: u8 = 0x27;
const LLCR: u8 = 0x94;
const LLHR: u8 = 0x95;
const LT: u8 = 0x12;
const LLC: u8 = 0x94;
const LLH: u8 = 0x95;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with
/// condition code 3, the facility and the long-displacement facility; a
/// program interruption leads to a disabled wait at X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.facilities.insert(facility(LONG));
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

/// An instruction of X'C2' or X'C0': R1, the operation code's last four
/// bits, I2 of 32 bits.
fn ril(op: Op, r1: u8, i2: u32) -> [u8; 6] {
    let i = i2.to_be_bytes();
    [op.0, r1 << 4 | op.1, i[0], i[1], i[2], i[3]]
}

/// An instruction of X'B9': R1 and R2 in the fourth byte.
fn rre(op: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB9, op, 0x00, r1 << 4 | r2]
}

/// An instruction of X'E3': R1, X2, B2, the displacement's low 12 bits
/// and its high 8, the operation code's second byte.
fn rxy(op: u8, r1: u8, x2: u8, b2: u8, dl: u16, dh: u8) -> [u8; 6] {
    [
        0xE3,
        r1 << 4 | x2,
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

#[test]
fn the_immediate_operands_of_32_bits() {
    // The instruction, R1 before, I2, R1 after and the condition code;
    // the machine begins with condition code 3. The first of each as
    // measured on Hercules with its option, all as the manual defines
    // them.
    let cases: [Case; 34] = [
        // AFI: a signed sum; zero, less than zero, greater than zero.
        (AFI, 0x1234_5678, 0x8000_0001, 0x9234_5679, 1),
        (AFI, 0x1234_5678, 0x1234_5678, 0x2468_ACF0, 2),
        (AFI, 0x1234_5678, 0xEDCB_A988, 0x0000_0000, 0),
        (AFI, 0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFE, 1),
        (AFI, 0x1234_5678, 0x0000_0000, 0x1234_5678, 2),
        // AFI overflows: the sum without the carry out of the sign, and
        // condition code 3 (the mask is zero).
        (AFI, 0x1234_5678, 0x7FFF_FFFF, 0x9234_5677, 3),
        (AFI, 0x8000_0000, 0x8000_0000, 0x0000_0000, 3),
        // ALFI: an unsigned sum; the four condition codes.
        (ALFI, 0x1234_5678, 0x8000_0001, 0x9234_5679, 1),
        (ALFI, 0x0000_0000, 0x0000_0000, 0x0000_0000, 0),
        (ALFI, 0x8000_0000, 0x8000_0000, 0x0000_0000, 2),
        (ALFI, 0xFFFF_FFFF, 0x0000_0002, 0x0000_0001, 3),
        (ALFI, 0x1234_5678, 0x7FFF_FFFF, 0x9234_5677, 1),
        // SLFI: an unsigned difference; a borrow, zero, no borrow.
        (SLFI, 0x1234_5678, 0x8000_0001, 0x9234_5677, 1),
        (SLFI, 0x1234_5678, 0x1234_5678, 0x0000_0000, 2),
        (SLFI, 0x1234_5678, 0x0000_0000, 0x1234_5678, 3),
        (SLFI, 0x1234_5678, 0x7FFF_FFFF, 0x9234_5679, 1),
        (SLFI, 0x0000_0000, 0x0000_0000, 0x0000_0000, 2),
        // CFI: signed, and the register stays.
        (CFI, 0x1234_5678, 0x8000_0001, 0x1234_5678, 2),
        (CFI, 0x1234_5678, 0x1234_5678, 0x1234_5678, 0),
        (CFI, 0x1234_5678, 0x7FFF_FFFF, 0x1234_5678, 1),
        (CFI, 0x8000_0000, 0x0000_0001, 0x8000_0000, 1),
        // CLFI: unsigned, and the register stays.
        (CLFI, 0x1234_5678, 0x8000_0001, 0x1234_5678, 1),
        (CLFI, 0x1234_5678, 0x1234_5678, 0x1234_5678, 0),
        (CLFI, 0x1234_5678, 0x0000_0000, 0x1234_5678, 2),
        (CLFI, 0x8000_0000, 0x0000_0001, 0x8000_0000, 2),
        // IILF and LLILF: the operand, and the condition code stays.
        (IILF, 0x1234_5678, 0xFF00_FF0F, 0xFF00_FF0F, 3),
        (LLILF, 0x1234_5678, 0xFF00_FF0F, 0xFF00_FF0F, 3),
        // NILF, OILF, XILF: zero or not zero.
        (NILF, 0x1234_5678, 0xFF00_FF0F, 0x1200_5608, 1),
        (NILF, 0x1234_5678, 0xEDCB_A987, 0x0000_0000, 0),
        (OILF, 0x1234_5678, 0xFF00_FF0F, 0xFF34_FF7F, 1),
        (OILF, 0x0000_0000, 0x0000_0000, 0x0000_0000, 0),
        (XILF, 0x1234_5678, 0xFF00_FF0F, 0xED34_A977, 1),
        (XILF, 0x1234_5678, 0x1234_5678, 0x0000_0000, 0),
        (XILF, 0x1234_5678, 0xEDCB_A987, 0xFFFF_FFFF, 1),
    ];
    for (op, before, i2, after, cc) in cases {
        // In register 7, and in register 0, which is a register like
        // any other here; the registers beside it stay.
        for r1 in [7usize, 0] {
            let (cpu, _, step) = exec(&ril(op, r1 as u8, i2), |cpu, _| {
                for n in 0..16 {
                    cpu.gpr[n] = 0x5A5A_5A5A;
                }
                cpu.gpr[r1] = before;
            });
            let what = format!("{:02X}x{:X} {before:08X},{i2:08X}", op.0, op.1);
            assert_eq!(step, Step::Executed, "{what}");
            assert_eq!((cpu.gpr[r1], cpu.psw.cc), (after, cc), "{what}");
            assert_eq!(cpu.psw.address, 0x1006, "{what}");
            for n in 0..16 {
                assert!(n == r1 || cpu.gpr[n] == 0x5A5A_5A5A, "{what} R{n}");
            }
        }
    }
}

#[test]
fn an_overflow_of_afi_interrupts_when_its_mask_is_one() {
    for (before, i2, after) in [
        (0x1234_5678u32, 0x7FFF_FFFFu32, 0x9234_5677u32),
        (0x8000_0000, 0xFFFF_FFFF, 0x7FFF_FFFF),
    ] {
        let (cpu, mem, step) = exec(&ril(AFI, 1, i2), |cpu, _| {
            cpu.gpr[1] = before;
            cpu.psw.program_mask = 0x8;
            cpu.psw.cc = 0;
        });
        assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
        // The sum is in the register, the old PSW has condition code 3
        // and the next instruction's address.
        assert_eq!((cpu.gpr[1], interruption(&mem)), (after, 6 << 16 | 8));
        assert_eq!(mem.read_u32(40).unwrap() & 0x0000_3000, 0x0000_3000);
        assert_eq!(mem.read_u32(44).unwrap(), 0x1006);
    }
    // The logical sum and difference never interrupt.
    for op in [ALFI, SLFI] {
        let (_, _, step) = exec(&ril(op, 1, 0x7FFF_FFFF), |cpu, _| {
            cpu.gpr[1] = 0x7FFF_FFFF;
            cpu.psw.program_mask = 0x8;
        });
        assert_eq!(step, Step::Executed);
    }
}

#[test]
fn the_loads_of_a_register() {
    // R2's rightmost byte or halfword, with its sign or with zeros; the
    // condition code stays at 3.
    let cases = [
        (LBR, 0xFFFF_80F1u32, 0xFFFF_FFF1u32),
        (LBR, 0xFFFF_FF71, 0x0000_0071),
        (LHR, 0xFFFF_80F1, 0xFFFF_80F1),
        (LHR, 0x1234_7FF1, 0x0000_7FF1),
        (LHR, 0x0000_8000, 0xFFFF_8000),
        (LLCR, 0xFFFF_80F1, 0x0000_00F1),
        (LLHR, 0xFFFF_80F1, 0x0000_80F1),
    ];
    for (op, second, result) in cases {
        let (cpu, _, step) = exec(&rre(op, 1, 4), |cpu, _| {
            cpu.gpr[1] = 0x1234_5678;
            cpu.gpr[4] = second;
        });
        assert_eq!(step, Step::Executed, "B9{op:02X}");
        assert_eq!(
            (cpu.gpr[1], cpu.gpr[4], cpu.psw.cc),
            (result, second, 3),
            "B9{op:02X}"
        );
        assert_eq!(cpu.psw.address, 0x1004);
        // The same register for both.
        let (cpu, _, step) = exec(&rre(op, 4, 4), |cpu, _| cpu.gpr[4] = second);
        assert_eq!((step, cpu.gpr[4]), (Step::Executed, result), "B9{op:02X}");
    }
    // Bits 16-23 of the instruction are not looked at.
    let (cpu, _, step) = exec(&[0xB9, LLCR, 0xFF, 0x14], |cpu, _| cpu.gpr[4] = 0xFFFF_80F1);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0000_00F1));
}

#[test]
fn the_loads_from_storage() {
    // LT places the word unchanged and tests it as a signed number.
    for (word, cc) in [
        (0x9191_9191u32, 1),
        (0x0000_0000, 0),
        (0x1111_1111, 2),
        (0x8000_0000, 1),
        (0x7FFF_FFFF, 2),
    ] {
        let (cpu, _, step) = exec(&rxy(LT, 1, 2, 3, 0x123, 0), |cpu, mem| {
            mem.write(0x3123, &word.to_be_bytes()).unwrap();
            cpu.gpr[1] = 0x1234_5678;
            cpu.gpr[2] = 0x1000;
            cpu.gpr[3] = 0x2000;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (word, cc), "{word:08X}");
        assert_eq!(cpu.psw.address, 0x1006);
    }
    // LLC and LLH: a byte and a halfword with zeros on the left, and the
    // condition code stays at 3. The operand is on no boundary.
    for (op, result) in [(LLC, 0x0000_0091u32), (LLH, 0x0000_91A2)] {
        let (cpu, _, step) = exec(&rxy(op, 1, 2, 3, 0x123, 0), |cpu, mem| {
            mem.write(0x3123, &[0x91, 0xA2, 0xB3, 0xC4]).unwrap();
            cpu.gpr[1] = 0x1234_5678;
            cpu.gpr[2] = 0x1000;
            cpu.gpr[3] = 0x2000;
        });
        assert_eq!(step, Step::Executed, "E3{op:02X}");
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (result, 3), "E3{op:02X}");
    }
    // Without a base and without an index what register 0 holds does
    // not count.
    let (cpu, _, step) = exec(&rxy(LLH, 1, 0, 0, 0x123, 0x03), |cpu, mem| {
        mem.write(0x3123, &[0x91, 0xA2]).unwrap();
        cpu.gpr[0] = 0x0000_4000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0000_91A2));
    // An operand that is not there: an addressing exception, and the
    // register and the condition code stay. LLH's second byte too.
    for (op, base) in [(LT, 0xFFFDu32), (LLC, 0x1_0000), (LLH, 0xFFFF)] {
        let (cpu, mem, step) = exec(&rxy(op, 1, 0, 3, 0, 0), |cpu, _| {
            cpu.gpr[1] = 0x1234_5678;
            cpu.gpr[3] = base;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "E3{op:02X}");
        assert_eq!(interruption(&mem), 6 << 16 | 5);
        assert_eq!((cpu.gpr[1], old_cc(&mem)), (0x1234_5678, 3), "E3{op:02X}");
    }
}

#[test]
fn the_displacement_goes_by_the_long_displacement_facility() {
    // Bits 32-39 hold X'FF'. With the long-displacement facility the
    // displacement is -16; without it the bits are ignored, and it is
    // X'FF0' (SA22-7832-12, p. 5-11): the three name the
    // extended-immediate facility alone.
    for (op, there, far) in [
        (LT, 0x1122_3344u32, 0x5566_7788u32),
        (LLC, 0x0000_0011, 0x0000_0055),
        (LLH, 0x0000_1122, 0x0000_5566),
    ] {
        for (long, result) in [(true, there), (false, far)] {
            let (cpu, _, step) = exec(&rxy(op, 1, 0, 3, 0xFF0, 0xFF), |cpu, mem| {
                mem.write(0x2FF0, &[0x11, 0x22, 0x33, 0x44]).unwrap();
                mem.write(0x3FF0, &[0x55, 0x66, 0x77, 0x88]).unwrap();
                cpu.gpr[3] = 0x3000;
                if !long {
                    cpu.facilities.remove(facility(LONG));
                }
            });
            assert_eq!(step, Step::Executed, "E3{op:02X} {long}");
            assert_eq!(cpu.gpr[1], result, "E3{op:02X} {long}");
        }
    }
}

#[test]
fn by_execute() {
    // EX 5,X'800' ORs register 5 into the second byte: another R1 for
    // AFI and for LT; the address after is EXECUTE's.
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ril(AFI, 0, 0x0000_0010)).unwrap();
        cpu.gpr[5] = 0x0000_0060;
        cpu.gpr[6] = 0x0000_0001;
    });
    assert_eq!((step, cpu.gpr[6]), (Step::Executed, 0x0000_0011));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (2, 0x1004));
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rxy(LT, 0, 0, 3, 0x123, 0)).unwrap();
        mem.write(0x3123, &[0x80, 0, 0, 1]).unwrap();
        cpu.gpr[5] = 0x0000_0040;
        cpu.gpr[3] = 0x3000;
    });
    assert_eq!((step, cpu.gpr[4]), (Step::Executed, 0x8000_0001));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (1, 0x1004));
    // LLHR, which has nothing in its second byte for EXECUTE to change.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rre(LLHR, 1, 4)).unwrap();
        cpu.gpr[4] = 0xFFFF_80F1;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0000_80F1));
    // An exception of the target has EXECUTE's length.
    let (cpu, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ril(AFI, 1, 0x7FFF_FFFF)).unwrap();
        cpu.gpr[1] = 0x7FFF_FFFF;
        cpu.psw.program_mask = 0x8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
    assert_eq!((cpu.gpr[1], interruption(&mem)), (0xFFFF_FFFE, 4 << 16 | 8));
}

/// The seventeen, each with R1 = 1; the storage operands at X'3123'.
fn all() -> Vec<Vec<u8>> {
    let mut texts: Vec<Vec<u8>> = [AFI, ALFI, SLFI, CFI, CLFI, IILF, NILF, OILF, XILF, LLILF]
        .iter()
        .map(|op| ril(*op, 1, 0x0000_00FF).to_vec())
        .collect();
    for op in [LBR, LHR, LLCR, LLHR] {
        texts.push(rre(op, 1, 4).to_vec());
    }
    for op in [LT, LLC, LLH] {
        texts.push(rxy(op, 1, 2, 3, 0x123, 0).to_vec());
    }
    texts
}

fn operands(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x3123, &[0x00, 0x00, 0x00, 0x07]).unwrap();
    cpu.gpr[1] = 5;
    cpu.gpr[2] = 0x0000_1000;
    cpu.gpr[3] = 0x0000_2000;
    cpu.gpr[4] = 0x0000_0009;
}

#[test]
fn what_they_place_in_a_register_is_a_per_event() {
    let per = |text: &[u8], cr9: u32| {
        exec(text, |cpu, mem| {
            operands(cpu, mem);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
        })
    };
    for text in all() {
        // CFI and CLFI place nothing; the others R1, register 1.
        let compares = text[0] == 0xC2 && matches!(text[1] & 0xF, 0xD | 0xF);
        let (_, mem, step) = per(&text, 0x1000_4000);
        if compares {
            assert_eq!(step, Step::Executed, "{text:02X?}");
            continue;
        }
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{text:02X?}");
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        // Not for another register.
        let (_, _, step) = per(&text, 0x1000_BFFF);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn all_of_them_in_the_problem_state() {
    let texts = all();
    assert_eq!(texts.len(), 17);
    for text in texts {
        let (_, _, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem);
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // facilities of the instructions beside these.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                operands(cpu, mem);
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [LONG, "n3-instructions", "hercules-halfword-immediates"] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!((cpu.gpr[1], old_cc(&mem)), (5, 3));
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them_and_the_relative_ones_stay_n3s() {
    // extended-immediate alone: the seventeen execute.
    for text in all() {
        let (_, _, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem);
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // LARL of X'C0' and LRVR of X'B9' are N3's, not this facility's.
    for text in [vec![0xC0, 0x10, 0, 0, 0, 4], vec![0xB9, 0x1F, 0x00, 0x14]] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            cpu.not_installed.expect("noted").facility.id,
            "n3-instructions"
        );
    }
    // With N3 beside it LARL is LARL: X'C0x0' is not an immediate.
    let (cpu, _, step) = exec(&[0xC0, 0x10, 0, 0, 0, 4], |cpu, _| {
        cpu.facilities.insert(facility("n3-instructions"));
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0000_1008));
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // The forms of 64 bits and FIND LEFTMOST ONE, which Hercules has
    // not in S/370 mode (measured): of X'C2' AGFI, ALGFI, SLGFI, CGFI,
    // CLGFI and the codes that are not assigned; of X'C0' XIHF, IIHF,
    // NIHF, OIHF, LLIHF; of X'B9' LTGR, LGBR, LGHR, LTGFR, FLOGR, LLGCR,
    // LLGHR; of X'E3' LTG, LTGF, LLGC, LLGH. Not in the catalogue, an
    // operation exception, and nothing for the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for ext in [0x0, 0x2, 0x3, 0x4, 0x6, 0x7, 0x8, 0xA, 0xC, 0xE] {
        texts.push(ril((0xC2, ext), 1, 0x0000_00FF).to_vec());
    }
    for ext in [0x6, 0x8, 0xA, 0xC, 0xE] {
        texts.push(ril((0xC0, ext), 1, 0x0000_00FF).to_vec());
    }
    for op in [0x02, 0x06, 0x07, 0x12, 0x83, 0x84, 0x85] {
        texts.push(rre(op, 1, 4).to_vec());
    }
    for op in [0x02, 0x32, 0x90, 0x91] {
        texts.push(rxy(op, 1, 2, 3, 0x123, 0).to_vec());
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem);
            cpu.facilities.insert(facility("n3-instructions"));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            interruption(&mem),
            (text.len() as u32) << 16 | 0x0001,
            "{text:02X?}"
        );
        assert_eq!((cpu.gpr[1], old_cc(&mem)), (5, 3), "{text:02X?}");
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
