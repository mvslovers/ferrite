//! Extended-translation facility 2 of ESA/390, as ESA/390 defines it
//! (SA22-7201-08), on an S/370's registers of 32 bits and addresses of
//! 24: TROO, TROT, TRTO and TRTT, with z/Architecture's ETF2-enhancement
//! facility (SA22-7832-12, pp. 7-418 to 7-422), MVCLU and CLCLU, PKA,
//! PKU, UNPKA and UNPKU, and TP.
//!
//! What each instruction means is tested in `ferrite_arch::strings` and
//! `ferrite_arch::decimal`; here are the decoding, the registers, how
//! much one execution processes, the exceptions, EXECUTE, PER and the
//! facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const ETF2: &str = "extended-translation-2";
const ENHANCEMENT: &str = "etf2-enhancement";
const LONG: &str = "long-displacement";

const TRTT: u8 = 0x90;
const TRTO: u8 = 0x91;
const TROT: u8 = 0x92;
const TROO: u8 = 0x93;
const MVCLU: u8 = 0x8E;
const CLCLU: u8 = 0x8F;
const PKU: u8 = 0xE1;
const UNPKU: u8 = 0xE2;
const PKA: u8 = 0xE9;
const UNPKA: u8 = 0xEA;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with
/// extended-translation facility 2 alone; a program interruption leads
/// to a disabled wait at X'2000'. Main storage has 64K bytes.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(ETF2));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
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

/// One of the four translates: the operation code's second byte, bits
/// 16-19 (z/Architecture's M3), R1 and R2.
fn tr(op: u8, m3: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB9, op, m3 << 4, r1 << 4 | r2]
}

/// MVCLU or CLCLU: R1, R3, B2, the displacement's low 12 bits and its
/// high 8.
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

/// PKA, PKU, UNPKA or UNPKU: the length field, B1, D1, B2, D2.
fn ss(op: u8, l: u8, b1: u8, d1: u16, b2: u8, d2: u16) -> [u8; 6] {
    [
        op,
        l,
        b1 << 4 | (d1 >> 8) as u8,
        d1 as u8,
        b2 << 4 | (d2 >> 8) as u8,
        d2 as u8,
    ]
}

/// TP: L1, B1, D1.
fn tp(l1: u8, b1: u8, d1: u16) -> [u8; 6] {
    [0xEB, l1 << 4, b1 << 4 | (d1 >> 8) as u8, d1 as u8, 0, 0xC0]
}

fn bytes(mem: &MainStorage, address: u64, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    mem.read(address, &mut b).unwrap();
    b
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

/// The condition code of the program old PSW, an EC-mode PSW.
fn old_cc(mem: &MainStorage) -> u8 {
    mem.read_u8(42).unwrap() >> 4 & 3
}

/// A table of 256 bytes at X'4000' whose function character of an
/// argument is the argument plus X'40', the second operand 1 to 8 at
/// X'3000', and the registers of `TROO 2,4`: the first operand at
/// X'5000', eight bytes long.
fn one_to_one(cpu: &mut Cpu, mem: &MainStorage, test: u8) {
    let table: Vec<u8> = (0..=255u8).map(|b| b.wrapping_add(0x40)).collect();
    mem.write(0x4000, &table).unwrap();
    mem.write(0x3000, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    cpu.gpr[0] = 0xFFFF_FF00 | u32::from(test);
    cpu.gpr[1] = 0x4000;
    cpu.gpr[2] = 0xFF00_5000;
    cpu.gpr[3] = 8;
    cpu.gpr[4] = 0xAA00_3000;
}

#[test]
fn translate_one_to_one() {
    // To the end of the second operand: condition code 0, the registers
    // after the operands with zeros in bits 0-7, the length zero.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5008, 0, 0x3008, 0)
    );
    assert_eq!(
        bytes(&mem, 0x5000, 9),
        [0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0]
    );
    // General registers 0 and 1 remain, and the second operand.
    assert_eq!((cpu.gpr[0], cpu.gpr[1]), (0xFFFF_FF99, 0x4000));
    assert_eq!(bytes(&mem, 0x3000, 8), [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1004, 2));

    // The test character, bits 24-31 of general register 0: condition
    // code 1, the registers at the argument that selected it, which is
    // not stored.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| one_to_one(cpu, mem, 0x45));
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5004, 4, 0x3004, 1)
    );
    assert_eq!(bytes(&mem, 0x5000, 5), [0x41, 0x42, 0x43, 0x44, 0]);

    // The first argument selects it: nothing is stored, and the
    // registers stay as they were, bits 0-7 too.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| one_to_one(cpu, mem, 0x41));
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0xFF00_5000, 8, 0xAA00_3000, 1)
    );
    assert_eq!(bytes(&mem, 0x5000, 2), [0, 0]);

    // The table is on a doubleword boundary: bits 29-31 of general
    // register 1 are ignored, and its bits 0-7.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        cpu.gpr[1] = 0xEE00_4007;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(bytes(&mem, 0x5000, 2), [0x41, 0x42]);
    assert_eq!(cpu.gpr[1], 0xEE00_4007);
}

#[test]
fn a_translate_ends_an_execution_at_a_multiple_of_4k() {
    // The first operand's address comes to X'6000' after three
    // characters: condition code 3, and the registers for the next
    // execution.
    let (mut cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        cpu.gpr[2] = 0x5FFD;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x6000, 5, 0x3003, 3)
    );
    assert_eq!(bytes(&mem, 0x5FFD, 4), [0x41, 0x42, 0x43, 0]);
    // Again: the rest.
    cpu.psw.address = 0x1000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x6005, 0, 0x3008, 0)
    );
    assert_eq!(bytes(&mem, 0x6000, 5), [0x44, 0x45, 0x46, 0x47, 0x48]);

    // The second operand's address comes to X'4000' after two.
    let (cpu, _, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        mem.write(0x3FFE, &[1, 2]).unwrap();
        mem.write(0x4000, &[0x40, 0x41, 0x42]).unwrap();
        cpu.gpr[4] = 0x3FFE;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5002, 6, 0x4000, 3)
    );

    // An operand that ends there has ended: condition code 0.
    let (cpu, _, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        cpu.gpr[2] = 0x5FFD;
        cpu.gpr[3] = 3;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x6000, 0, 0));

    // Characters of two bytes at an odd address never come to a
    // multiple of 4K: TRTT goes on past X'6000', and stops there from
    // an even address.
    for (first, cc, left) in [(0x5FFD, 0, 0), (0x5FFC, 3, 4)] {
        let (cpu, _, step) = exec(&tr(TRTT, 0, 2, 4), |cpu, mem| {
            mem.write(0x3000, &[0, 1, 0, 2, 0, 3, 0, 4]).unwrap();
            cpu.gpr[0] = 0xFFFF;
            cpu.gpr[1] = 0x4000;
            cpu.gpr[2] = first;
            cpu.gpr[3] = 8;
            cpu.gpr[4] = 0x3000;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.gpr[3]), (cc, left), "{first:X}");
    }
}

#[test]
fn a_second_operand_of_length_zero_accesses_nothing() {
    // The table and both operands beyond main storage: condition code
    // 0, and the registers stay.
    for op in [TROO, TROT, TRTO, TRTT] {
        let (cpu, _, step) = exec(&tr(op, 0, 2, 4), |cpu, _| {
            cpu.gpr[1] = 0x00F0_0000;
            cpu.gpr[2] = 0xFFF1_0000;
            cpu.gpr[3] = 0;
            cpu.gpr[4] = 0xFFF2_0000;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
            (0xFFF1_0000, 0, 0xFFF2_0000, 0)
        );
    }
}

#[test]
fn translate_with_characters_of_two_bytes() {
    // TROT: an argument of one byte selects a function character of two
    // at the table's address plus twice the argument. The function
    // character of b is (b, not b).
    let one_to_two = |cpu: &mut Cpu, mem: &MainStorage, gr0: u32| {
        let table: Vec<u8> = (0..=255u8).flat_map(|b| [b, !b]).collect();
        mem.write(0x4000, &table).unwrap();
        mem.write(0x3000, &[1, 2, 3]).unwrap();
        cpu.gpr[0] = gr0;
        cpu.gpr[1] = 0x4000;
        cpu.gpr[2] = 0x5000;
        cpu.gpr[3] = 3;
        cpu.gpr[4] = 0x3000;
    };
    let (cpu, mem, step) = exec(&tr(TROT, 0, 2, 4), |cpu, mem| {
        one_to_two(cpu, mem, 0xFFFF_0000)
    });
    assert_eq!(step, Step::Executed);
    // The first operand's register goes on by twice the bytes.
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5006, 0, 0x3003, 0)
    );
    assert_eq!(bytes(&mem, 0x5000, 7), [1, 0xFE, 2, 0xFD, 3, 0xFC, 0]);
    // The test character is bits 16-31 of general register 0.
    let (cpu, _, _) = exec(&tr(TROT, 0, 2, 4), |cpu, mem| {
        one_to_two(cpu, mem, 0xFFFF_02FD)
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5002, 2, 0x3001, 1)
    );
    let (cpu, _, _) = exec(&tr(TROT, 0, 2, 4), |cpu, mem| {
        one_to_two(cpu, mem, 0x0000_00FD)
    });
    assert_eq!(cpu.psw.cc, 0);

    // TRTO: an argument of two bytes selects a function character of
    // one at the table's address plus the argument; the length counts
    // the second operand's bytes, and the first operand's register goes
    // on by half of them.
    let two_to_one = |cpu: &mut Cpu, mem: &MainStorage, test: u8| {
        mem.write(0x4001, &[0xA1, 0xA2]).unwrap();
        mem.write(0x4101, &[0xB1]).unwrap();
        mem.write(0x3000, &[0x00, 0x01, 0x01, 0x01, 0x00, 0x02])
            .unwrap();
        cpu.gpr[0] = 0xFFFF_FF00 | u32::from(test);
        cpu.gpr[1] = 0x4000;
        cpu.gpr[2] = 0x5000;
        cpu.gpr[3] = 6;
        cpu.gpr[4] = 0x3000;
    };
    let (cpu, mem, step) = exec(&tr(TRTO, 0, 2, 4), |cpu, mem| two_to_one(cpu, mem, 0x99));
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5003, 0, 0x3006, 0)
    );
    assert_eq!(bytes(&mem, 0x5000, 4), [0xA1, 0xB1, 0xA2, 0]);
    let (cpu, _, _) = exec(&tr(TRTO, 0, 2, 4), |cpu, mem| two_to_one(cpu, mem, 0xB1));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5001, 4, 0x3002, 1)
    );

    // TRTT: two bytes to two, at the table's address plus twice the
    // argument.
    let two_to_two = |cpu: &mut Cpu, mem: &MainStorage, test: u16| {
        mem.write(0x4002, &[0xA1, 0xA2]).unwrap();
        mem.write(0x4204, &[0xB1, 0xB2]).unwrap();
        mem.write(0x3000, &[0x00, 0x01, 0x01, 0x02]).unwrap();
        cpu.gpr[0] = 0xFFFF_0000 | u32::from(test);
        cpu.gpr[1] = 0x4000;
        cpu.gpr[2] = 0x5000;
        cpu.gpr[3] = 4;
        cpu.gpr[4] = 0x3000;
    };
    let (cpu, mem, step) = exec(&tr(TRTT, 0, 2, 4), |cpu, mem| two_to_two(cpu, mem, 0x9999));
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5004, 0, 0x3004, 0)
    );
    assert_eq!(bytes(&mem, 0x5000, 5), [0xA1, 0xA2, 0xB1, 0xB2, 0]);
    let (cpu, _, _) = exec(&tr(TRTT, 0, 2, 4), |cpu, mem| two_to_two(cpu, mem, 0xB1B2));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5002, 2, 0x3002, 1)
    );
    // A test character that equals one byte of the function character
    // is not found.
    let (cpu, _, _) = exec(&tr(TRTT, 0, 2, 4), |cpu, mem| two_to_two(cpu, mem, 0x00B2));
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn what_a_translate_specifies() {
    // R1 must be even, and a length in characters of two bytes an even
    // number of bytes: a specification exception, and nothing is
    // accessed.
    let beyond = |cpu: &mut Cpu, length: u32| {
        cpu.gpr[1] = 0x00F0_0000;
        for r in [2, 3, 4, 5] {
            cpu.gpr[r] = 0x00F1_0000;
        }
        cpu.gpr[3] = length;
    };
    for op in [TROO, TROT, TRTO, TRTT] {
        let (cpu, mem, step) = exec(&tr(op, 0, 3, 5), |cpu, _| beyond(cpu, 4));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X}"
        );
        assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
        assert_eq!(cpu.gpr[3], 4);
    }
    for op in [TRTO, TRTT] {
        let (_, _, step) = exec(&tr(op, 0, 2, 4), |cpu, _| beyond(cpu, 5));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X}"
        );
    }
    // An odd length of one-byte arguments is a length.
    for op in [TROO, TROT] {
        let (_, _, step) = exec(&tr(op, 0, 2, 4), |cpu, _| beyond(cpu, 5));
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
    }
}

#[test]
fn the_etf2_enhancement_facility_decides_the_test_and_the_boundary() {
    let enhanced = |cpu: &mut Cpu| cpu.facilities.insert(facility(ENHANCEMENT));
    // The C bit, bit 19 of the instruction: with the facility no
    // comparison with the test character is made, and general register 0
    // is ignored.
    let (cpu, mem, step) = exec(&tr(TROO, 0x1, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x45);
        enhanced(cpu);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x5008, 0, 0));
    assert_eq!(bytes(&mem, 0x5004, 2), [0x45, 0x46]);
    // The other bits of the field do nothing.
    let (cpu, _, _) = exec(&tr(TROO, 0xE, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x45);
        enhanced(cpu);
    });
    assert_eq!((cpu.gpr[3], cpu.psw.cc), (4, 1));
    // Without the facility the field is ignored.
    let (cpu, _, _) = exec(&tr(TROO, 0xF, 2, 4), |cpu, mem| one_to_one(cpu, mem, 0x45));
    assert_eq!((cpu.gpr[3], cpu.psw.cc), (4, 1));

    // The table of TRTO and TRTT: on a boundary of 4K bytes without the
    // facility (bits 20-31 of general register 1 are ignored), on a
    // doubleword boundary with it (bits 29-31).
    for (with, expect) in [(false, [0xA1, 0xA2]), (true, [0xC1, 0xC2])] {
        let (cpu, mem, step) = exec(&tr(TRTO, 0, 2, 4), |cpu, mem| {
            mem.write(0x4001, &[0xA1, 0xA2]).unwrap();
            mem.write(0x4FF9, &[0xC1, 0xC2]).unwrap();
            mem.write(0x3000, &[0x00, 0x01, 0x00, 0x02]).unwrap();
            cpu.gpr[0] = 0x99;
            cpu.gpr[1] = 0x4FFF;
            cpu.gpr[2] = 0x5000;
            cpu.gpr[3] = 4;
            cpu.gpr[4] = 0x3000;
            if with {
                enhanced(cpu);
            }
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
        assert_eq!(bytes(&mem, 0x5000, 2), expect, "enhanced {with}");
    }
    for (with, expect) in [(false, [0xA1, 0xA2]), (true, [0xC1, 0xC2])] {
        let (_, mem, _) = exec(&tr(TRTT, 0, 2, 4), |cpu, mem| {
            mem.write(0x4002, &[0xA1, 0xA2]).unwrap();
            mem.write(0x4FFA, &[0xC1, 0xC2]).unwrap();
            mem.write(0x3000, &[0x00, 0x01]).unwrap();
            cpu.gpr[0] = 0x9999;
            cpu.gpr[1] = 0x4FFF;
            cpu.gpr[2] = 0x5000;
            cpu.gpr[3] = 2;
            cpu.gpr[4] = 0x3000;
            if with {
                enhanced(cpu);
            }
        });
        assert_eq!(bytes(&mem, 0x5000, 2), expect, "enhanced {with}");
    }
}

/// The registers of `MVCLU 2,4,...` or `CLCLU 2,4,...`: the first
/// operand at X'5000' and the third at X'3000', with their lengths.
fn pairs(cpu: &mut Cpu, first: u32, third: u32) {
    cpu.gpr[2] = 0xFF00_5000;
    cpu.gpr[3] = first;
    cpu.gpr[4] = 0xAA00_3000;
    cpu.gpr[5] = third;
}

#[test]
fn move_long_unicode() {
    // The third operand, then the padding character, which is bits
    // 16-31 of the second-operand address: condition code 2 for a first
    // operand that is longer.
    let (cpu, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"ABCDEF").unwrap();
        pairs(cpu, 8, 4);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5008, 0, 0x3004, 0, 2)
    );
    assert_eq!(bytes(&mem, 0x5000, 9), b"ABCD\0A\0A\0");
    assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1006, 3));
    // Equal lengths: 0. A first operand that is shorter: 1, and the
    // rest of the third stays.
    let (cpu, _, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| pairs(cpu, 4, 4));
    assert_eq!((cpu.gpr[3], cpu.gpr[5], cpu.psw.cc), (0, 0, 0));
    let (cpu, mem, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"ABCDEF").unwrap();
        pairs(cpu, 2, 6);
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5002, 0, 0x3002, 4, 1)
    );
    assert_eq!(bytes(&mem, 0x5000, 3), b"AB\0");
    // The padding character from a base register and the displacement:
    // the rightmost 16 bits of the sum.
    let (_, mem, _) = exec(&rsy(MVCLU, 2, 4, 6, 0x123, 0), |cpu, _| {
        pairs(cpu, 2, 0);
        cpu.gpr[6] = 0xFFFF_4000;
    });
    assert_eq!(bytes(&mem, 0x5000, 2), [0x41, 0x23]);
    // Nothing to store: the lengths are compared, and the registers
    // stay as they were.
    for (third, cc) in [(0, 0), (6, 1)] {
        let (cpu, _, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
            pairs(cpu, 0, third);
            cpu.gpr[2] = 0xFFF1_0000;
            cpu.gpr[4] = 0xAAF2_0000;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
            (0xFFF1_0000, 0xAAF2_0000, third, cc)
        );
    }
    // A third operand of length zero is not accessed.
    let (cpu, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
        pairs(cpu, 4, 0);
        cpu.gpr[4] = 0x00F2_0000;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 2));
    assert_eq!(bytes(&mem, 0x5000, 4), b"\0A\0A");
}

#[test]
fn move_long_unicode_ends_an_execution_at_a_multiple_of_4k() {
    // The first operand's address comes to X'6000' after three
    // characters: condition code 3.
    let (mut cpu, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"ABCDEFGHIJ").unwrap();
        pairs(cpu, 10, 10);
        cpu.gpr[2] = 0x5FFA;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x6000, 4, 0x3006, 4, 3)
    );
    cpu.psw.address = 0x1000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x6004, 0, 0));
    assert_eq!(bytes(&mem, 0x5FFA, 10), b"ABCDEFGHIJ");
    // A character that the multiple divides is moved whole.
    let (cpu, _, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
        pairs(cpu, 10, 10);
        cpu.gpr[2] = 0x5FFB;
    });
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x6001, 4, 3));
    // The third operand's address: X'4000' after two characters. It
    // counts also when the third operand has ended.
    let (cpu, _, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
        pairs(cpu, 10, 10);
        cpu.gpr[4] = 0x3FFC;
    });
    assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.psw.cc), (0x5004, 0x4000, 3));
    let (cpu, _, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
        pairs(cpu, 10, 2);
        cpu.gpr[4] = 0x3FFC;
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5004, 6, 0x3FFE, 0, 3)
    );
    // A first operand that ends there has ended.
    let (cpu, _, _) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, _| {
        pairs(cpu, 6, 6);
        cpu.gpr[2] = 0x5FFA;
    });
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x6000, 0, 0));
}

#[test]
fn compare_logical_long_unicode() {
    let operands = |mem: &MainStorage| {
        mem.write(0x5000, b"ABCDEF").unwrap();
        mem.write(0x3000, b"ABCDEX").unwrap();
    };
    // Equal: condition code 0, the lengths zero.
    let (cpu, _, step) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        operands(mem);
        pairs(cpu, 4, 4);
        cpu.psw.cc = 3;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5004, 0, 0x3004, 0, 0)
    );
    // Unequal in a character's second byte: the registers at that
    // character, 1 for a first operand that is low.
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        operands(mem);
        pairs(cpu, 6, 6);
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5004, 2, 0x3004, 2, 1)
    );
    let (cpu, _, _) = exec(&rsy(CLCLU, 4, 2, 0, 0, 0), |cpu, mem| {
        operands(mem);
        pairs(cpu, 6, 6);
    });
    assert_eq!(cpu.psw.cc, 2);
    // The shorter operand is extended with the padding character:
    // equal to X'4344', low against X'4345'; then the shorter one's
    // length is zero and its address at its end.
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 4, 0, 0x344, 0x04), |cpu, mem| {
        operands(mem);
        pairs(cpu, 2, 4);
        cpu.facilities.insert(facility(LONG));
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5002, 0, 0x3004, 0, 0)
    );
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 4, 0, 0x345, 0x04), |cpu, mem| {
        operands(mem);
        pairs(cpu, 2, 4);
        cpu.facilities.insert(facility(LONG));
    });
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5002, 0, 0x3002, 2, 2)
    );
    // Both of length zero: equal, and nothing is accessed; the address
    // registers get zeros in bits 0-7.
    let (cpu, _, step) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, _| {
        pairs(cpu, 0, 0);
        cpu.gpr[2] = 0xFFF1_0000;
        cpu.gpr[4] = 0xAAF2_0000;
        cpu.psw.cc = 3;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.psw.cc),
        (0x00F1_0000, 0x00F2_0000, 0)
    );
    // An operand of length zero is not accessed.
    let (cpu, _, step) = exec(&rsy(CLCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"\0A\0B").unwrap();
        pairs(cpu, 0, 4);
        cpu.gpr[2] = 0x00F1_0000;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[4], cpu.gpr[5], cpu.psw.cc), (0x3002, 2, 1));
}

#[test]
fn compare_logical_long_unicode_ends_an_execution_at_a_multiple_of_4k() {
    // Equal storage at both operands.
    let equal = |mem: &MainStorage| {
        for a in [0x2FF0u64, 0x4FF0, 0x5FF0] {
            mem.write(a, &[0x55; 0x30]).unwrap();
        }
    };
    // The first operand's address comes to X'6000' after two
    // characters: condition code 3; then the rest.
    let (mut cpu, mem, step) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        equal(mem);
        pairs(cpu, 8, 8);
        cpu.gpr[2] = 0x5FFC;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x6000, 4, 0x3004, 4, 3)
    );
    cpu.psw.address = 0x1000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[3], cpu.gpr[5], cpu.psw.cc), (0, 0, 0));
    // The third operand's, and a character that the multiple divides.
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        equal(mem);
        pairs(cpu, 8, 8);
        cpu.gpr[4] = 0x2FFD;
    });
    assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.psw.cc), (0x5004, 0x3001, 3));
    // Operands that end there have ended.
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        equal(mem);
        pairs(cpu, 4, 4);
        cpu.gpr[2] = 0x5FFC;
    });
    assert_eq!((cpu.gpr[3], cpu.psw.cc), (0, 0));
    // One pair of registers for both operands: the characters compared
    // are counted once.
    let (cpu, _, _) = exec(&rsy(CLCLU, 2, 2, 0, 0, 0), |cpu, mem| {
        equal(mem);
        pairs(cpu, 8, 0);
        cpu.gpr[2] = 0x5FFC;
    });
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x6000, 4, 3));
}

#[test]
fn what_the_long_unicode_instructions_specify() {
    // The registers must be even, and the lengths even numbers of
    // bytes: a specification exception, and nothing is accessed.
    for op in [MVCLU, CLCLU] {
        for (r1, r3, l1, l3) in [(3, 4, 4, 4), (2, 5, 4, 4), (2, 4, 3, 4), (2, 4, 4, 1)] {
            let (cpu, mem, step) = exec(&rsy(op, r1, r3, 0, 0, 0), |cpu, _| {
                for r in 2..6 {
                    cpu.gpr[r] = 0x00F1_0000;
                }
                cpu.gpr[usize::from(r1 | 1)] = l1;
                cpu.gpr[usize::from(r3 | 1)] = l3;
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{op:02X} {r1} {r3} {l1} {l3}"
            );
            assert_eq!(interruption(&mem), 6 << 16 | 0x0006);
            assert_eq!(cpu.gpr[2], 0x00F1_0000);
        }
    }
}

#[test]
fn the_padding_character_with_the_long_displacement_facility() {
    // Bits 32-39 of the instruction are the displacement's high part
    // with the facility, and ignored without it.
    for (with, pad) in [(false, [0x02, 0x34]), (true, [0x12, 0x34])] {
        let (_, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x234, 0x01), |cpu, _| {
            pairs(cpu, 2, 0);
            if with {
                cpu.facilities.insert(facility(LONG));
            }
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(bytes(&mem, 0x5000, 2), pad, "long displacement {with}");
    }
}

#[test]
fn pack_ascii_and_pack_unicode() {
    // PKA: the digits of five bytes and a plus sign, in 16 bytes; the
    // condition code stays.
    let (cpu, mem, step) = exec(&ss(PKA, 4, 9, 0x100, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, b"12345").unwrap();
        mem.write(0x3100, &[0xFF; 17]).unwrap();
        cpu.gpr[9] = 0x3000;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::Executed);
    let mut expect = vec![0u8; 13];
    expect.extend([0x12, 0x34, 0x5C, 0xFF]);
    assert_eq!(bytes(&mem, 0x3100, 17), expect);
    assert_eq!((cpu.psw.cc, cpu.psw.address, cpu.psw.ilc), (2, 0x1006, 3));
    // PKU: three characters of two bytes.
    let (_, mem, step) = exec(&ss(PKU, 5, 9, 0x100, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, &[0x00, 0x37, 0x00, 0x38, 0xFF, 0xF9])
            .unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(bytes(&mem, 0x310E, 2), [0x78, 0x9C]);
    // The longest second operands: 32 bytes and 32 characters.
    for (op, l) in [(PKA, 31), (PKU, 63)] {
        let (_, mem, step) = exec(&ss(op, l, 9, 0x100, 9, 0x200), |cpu, mem| {
            mem.write(0x3200, &[0x31; 64]).unwrap();
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(
            bytes(&mem, 0x3100, 16),
            [[0x11; 15].as_slice(), &[0x1C]].concat()
        );
    }
    // Longer ones, and for PKU an odd number of bytes: a specification
    // exception, and nothing is stored.
    for (op, l) in [
        (PKA, 32),
        (PKA, 255),
        (PKU, 64),
        (PKU, 65),
        (PKU, 255),
        (PKU, 4),
        (PKU, 0),
    ] {
        let (_, mem, step) = exec(&ss(op, l, 9, 0x100, 9, 0x200), |cpu, _| {
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X} {l}"
        );
        assert_eq!(interruption(&mem), 6 << 16 | 0x0006);
        assert_eq!(bytes(&mem, 0x310F, 1), [0]);
    }
}

/// The packed number 0000000000000000000000000012345 with a sign.
fn packed(sign: u8) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[13..].copy_from_slice(&[0x12, 0x34, 0x50 | sign]);
    p
}

#[test]
fn unpack_ascii_and_unpack_unicode() {
    // UNPKA: the rightmost digits, each with X'3' on its left; the sign
    // gives the condition code.
    for (sign, cc) in [(0xC, 0), (0xF, 0), (0xD, 1), (0xB, 1), (0x3, 3)] {
        let (cpu, mem, step) = exec(&ss(UNPKA, 5, 9, 0x100, 9, 0x200), |cpu, mem| {
            mem.write(0x3200, &packed(sign)).unwrap();
            mem.write(0x3100, &[0xFF; 7]).unwrap();
            cpu.gpr[9] = 0x3000;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(bytes(&mem, 0x3100, 7), b"012345\xFF");
        assert_eq!(cpu.psw.cc, cc, "sign {sign:X}");
    }
    // UNPKU: characters of two bytes.
    let (cpu, mem, step) = exec(&ss(UNPKU, 5, 9, 0x100, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, &packed(0xD)).unwrap();
        mem.write(0x3100, &[0xFF; 7]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(bytes(&mem, 0x3100, 7), b"\x003\x004\x005\xFF");
    assert_eq!(cpu.psw.cc, 1);
    // The longest first operands begin with a zero digit.
    let (_, mem, _) = exec(&ss(UNPKA, 31, 9, 0x100, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, &[0x99; 16]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(bytes(&mem, 0x3100, 3), b"099");
    assert_eq!(bytes(&mem, 0x311E, 3), b"99\0");
    let (_, mem, _) = exec(&ss(UNPKU, 63, 9, 0x100, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, &[0x99; 16]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(bytes(&mem, 0x3100, 4), b"\x000\x009");
    assert_eq!(bytes(&mem, 0x313E, 3), b"\x009\0");
    // Longer ones, and for UNPKU an odd number of bytes: a
    // specification exception, and the condition code stays.
    for (op, l) in [
        (UNPKA, 32),
        (UNPKA, 255),
        (UNPKU, 64),
        (UNPKU, 65),
        (UNPKU, 255),
        (UNPKU, 4),
        (UNPKU, 0),
    ] {
        let (cpu, mem, step) = exec(&ss(op, l, 9, 0x100, 9, 0x200), |cpu, mem| {
            mem.write(0x3200, &packed(0xD)).unwrap();
            cpu.gpr[9] = 0x3000;
            cpu.psw.cc = 2;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X} {l}"
        );
        assert_eq!(bytes(&mem, 0x3100, 1), [0]);
        assert_eq!(old_cc(&mem), 2);
        assert_eq!(cpu.psw.address, 0x2000);
    }
}

#[test]
fn test_decimal() {
    // The condition code for the digits and the sign of a packed
    // operand, whose length is in bits 8-11; bits 12-15 and 32-39 of
    // the instruction are ignored.
    for (operand, cc) in [
        ([0x12, 0x34, 0x5C], 0),
        ([0x12, 0x34, 0x59], 1),
        ([0x1A, 0x34, 0x5C], 2),
        ([0x12, 0x3F, 0x50], 3),
    ] {
        for fill in [0x00, 0xFF] {
            let mut text = tp(2, 9, 0x100);
            text[1] |= fill & 0x0F;
            text[4] = fill;
            let (cpu, _, step) = exec(&text, |cpu, mem| {
                mem.write(0x3100, &operand).unwrap();
                mem.write(0x3103, &[0xFF]).unwrap();
                cpu.gpr[9] = 0x3000;
            });
            assert_eq!(step, Step::Executed);
            assert_eq!(cpu.psw.cc, cc, "{operand:02X?}");
            assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1006, 3));
        }
    }
    // One byte, and sixteen.
    let (cpu, _, _) = exec(&tp(0, 9, 0x100), |cpu, mem| {
        mem.write(0x3100, &[0x1C, 0xFF]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(cpu.psw.cc, 0);
    let (cpu, _, _) = exec(&tp(15, 9, 0x100), |cpu, mem| {
        mem.write(0x3100, &[0x11; 15]).unwrap();
        mem.write(0x310F, &[0x1A]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(cpu.psw.cc, 0);
    let (cpu, _, _) = exec(&tp(15, 9, 0x100), |cpu, mem| {
        mem.write(0x3100, &[0x11; 15]).unwrap();
        mem.write(0x310F, &[0xA1]).unwrap();
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(cpu.psw.cc, 3);
    // An operand that cannot be fetched: an access exception, and the
    // condition code stays.
    let (cpu, mem, step) = exec(&tp(2, 9, 0xFFE), |cpu, _| {
        cpu.gpr[9] = 0xF000;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
    assert_eq!(old_cc(&mem), 2);
    assert_eq!(cpu.psw.address, 0x2000);
}

#[test]
fn an_operand_that_cannot_be_accessed_stores_nothing() {
    // The second operand beyond main storage, then the first.
    for op in [PKA, PKU, UNPKA, UNPKU] {
        for (b1, b2) in [(9, 8), (8, 9)] {
            let (cpu, mem, step) = exec(&ss(op, 3, b1, 0x100, b2, 0x200), |cpu, mem| {
                mem.write(0x3200, &packed(0xC)).unwrap();
                cpu.gpr[9] = 0x3000;
                cpu.gpr[8] = 0x00F0_0000;
                cpu.psw.cc = 2;
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Addressing),
                "{op:02X} {b1}"
            );
            assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
            assert_eq!(bytes(&mem, 0x3100, 16), [0; 16]);
            assert_eq!(old_cc(&mem), 2);
            assert_eq!(cpu.psw.address, 0x2000);
        }
    }
    // A result that ends beyond main storage is not stored in part.
    let (_, mem, step) = exec(&ss(PKA, 3, 9, 0xFF8, 9, 0x200), |cpu, mem| {
        mem.write(0x3200, b"1234").unwrap();
        cpu.gpr[9] = 0xF000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(bytes(&mem, 0xFFF8, 8), [0; 8]);
}

#[test]
fn by_execute_the_length_is_the_registers() {
    // EX 5,X'800' of PKA with a length field of zero: the length is
    // bits 24-31 of register 5.
    let (cpu, mem, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ss(PKA, 0, 9, 0x100, 9, 0x200)).unwrap();
        mem.write(0x3200, b"12345").unwrap();
        cpu.gpr[5] = 4;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(bytes(&mem, 0x310D, 3), [0x12, 0x34, 0x5C]);
    assert_eq!(cpu.psw.address, 0x1004);
    // A length that the instruction does not allow: the specification
    // exception has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ss(PKA, 0, 9, 0x100, 9, 0x200)).unwrap();
        cpu.gpr[5] = 32;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
    // TROO by EXECUTE with R1 zero, and MVCLU with its registers from
    // EXECUTE's.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &tr(TROO, 0, 2, 4)).unwrap();
        one_to_one(cpu, mem, 0x99);
    });
    assert_eq!((step, cpu.gpr[2], cpu.psw.cc), (Step::Executed, 0x5008, 0));
    let (cpu, mem, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(MVCLU, 0, 0, 0, 0x041, 0)).unwrap();
        mem.write(0x3000, b"ABCD").unwrap();
        pairs(cpu, 4, 4);
        cpu.gpr[5] = 0x24;
    });
    assert_eq!(step, Step::Executed);
    // Register 5 is the third operand's length too: of 0x24 bytes four
    // are moved.
    assert_eq!((cpu.gpr[3], cpu.gpr[5], cpu.psw.cc), (0, 0x20, 1));
    assert_eq!(bytes(&mem, 0x5000, 4), b"ABCD");
}

#[test]
fn what_they_store_and_place_are_per_events() {
    let per = |text: Vec<u8>, cr9: u32, area: (u32, u32)| {
        exec(&text, |cpu, mem| {
            one_to_one(cpu, mem, 0x99);
            mem.write(0x3200, &packed(0xC)).unwrap();
            cpu.gpr[5] = 4;
            cpu.gpr[9] = 0x3000;
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    // Storage alteration (CR9 bit 2) for what the translates, MVCLU and
    // the conversions store in the storage area; the instruction is
    // completed.
    for (text, area) in [
        (tr(TROO, 0, 2, 4).to_vec(), (0x5007, 0x5007)),
        (rsy(MVCLU, 2, 4, 0, 0x041, 0).to_vec(), (0x5007, 0x5007)),
        (ss(PKA, 3, 9, 0x100, 9, 0x200).to_vec(), (0x310F, 0x310F)),
        (ss(PKU, 3, 9, 0x100, 9, 0x200).to_vec(), (0x3100, 0x3100)),
        (ss(UNPKA, 3, 9, 0x100, 9, 0x200).to_vec(), (0x3103, 0x3103)),
        (ss(UNPKU, 3, 9, 0x100, 9, 0x200).to_vec(), (0x3100, 0x3100)),
    ] {
        let (cpu, mem, step) = per(text.clone(), 0x2000_0000, area);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2, "{text:02X?}");
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        if text[0] == 0xB9 {
            assert_eq!(cpu.gpr[3], 0);
        }
        // Not beside the area.
        let (_, _, step) = per(text.clone(), 0x2000_0000, (area.0 + 0x20, area.1 + 0x20));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // CLCLU and TP store nothing.
    for text in [rsy(CLCLU, 2, 4, 0, 0, 0).to_vec(), tp(2, 9, 0x200).to_vec()] {
        let (_, _, step) = per(text.clone(), 0x2000_0000, (0, 0x00FF_FFFF));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // General-register alteration (CR9 bit 3) for each register that a
    // translate, MVCLU or CLCLU places a value in, by the general rule
    // of GA22-7000-10, p. 4-20.
    for text in [
        tr(TROO, 0, 2, 4).to_vec(),
        tr(TRTT, 0, 2, 4).to_vec(),
        rsy(MVCLU, 2, 4, 0, 0x041, 0).to_vec(),
        rsy(CLCLU, 2, 4, 0, 0x041, 0).to_vec(),
    ] {
        for register in [2, 3, 4] {
            let (_, mem, step) = per(text.clone(), 0x1000_0000 | 0x8000 >> register, (0, 0));
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Per),
                "{text:02X?} {register}"
            );
            assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
        }
        // Not for general registers 0 and 1, which remain.
        let (_, _, step) = per(text.clone(), 0x1000_C000, (0, 0));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

/// Dynamic address translation with pages of 2K bytes in one segment
/// of 64K bytes, each page at its own address, but page 11 (X'5800')
/// as `page_11` has it; the CPU in the EC mode with DAT on.
fn translation(cpu: &mut Cpu, mem: &MainStorage, page_11: u16) {
    let mut segments = Vec::new();
    segments.extend((0xF000_0000u32 | 0xE100).to_be_bytes());
    for _ in 1..16 {
        segments.extend(1u32.to_be_bytes());
    }
    mem.write(0xE000, &segments).unwrap();
    let mut pages = Vec::new();
    for page in 0..32u16 {
        let entry = if page == 11 { page_11 } else { page << 3 };
        pages.extend(entry.to_be_bytes());
    }
    mem.write(0xE100, &pages).unwrap();
    cpu.cr[0] = 0x0040_0000;
    cpu.cr[1] = 0xE000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
}

/// A page-table entry that is invalid, and one of a frame beyond main
/// storage.
const INVALID: u16 = 0x0004;
const NO_FRAME: u16 = 0x40 << 3;

#[test]
fn an_exception_that_nullifies_ends_the_execution_before_its_character() {
    // The first operand of TROO runs from X'57FE' into a page that is
    // invalid. No translate is interruptible, and a page-translation
    // exception nullifies: the execution ends before the third
    // character with condition code 3 (SA22-7201-08, pp. 5-17, 5-19).
    let (mut cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        translation(cpu, mem, INVALID);
        cpu.gpr[2] = 0x57FE;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.psw.cc),
        (0x5800, 6, 0x3002, 3)
    );
    assert_eq!(bytes(&mem, 0x57FE, 3), [0x41, 0x42, 0]);
    // The next execution has the exception at its first character:
    // nothing has changed, and the old PSW designates the instruction.
    cpu.psw.address = 0x1000;
    cpu.psw.cc = 2;
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(P::PageTranslation)
    );
    assert_eq!(interruption(&mem), 4 << 16 | 0x0011);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
    assert_eq!(mem.read_u32(144).unwrap() & 0x00FF_FFFF, 0x5800);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]), (0x5800, 6, 0x3002));
    assert_eq!(old_cc(&mem), 2);

    // The same for the second operand and for the table's entry of a
    // later character, and with characters of two bytes.
    for (op, first, second, table) in [
        (TROO, 0x5000, 0x57FE, 0x4000),
        (TROO, 0x5000, 0x3000, 0x57F8),
        (TRTT, 0x57FC, 0x3000, 0x4000),
        (TRTO, 0x57FE, 0x3000, 0x4000),
        (TROT, 0x57FC, 0x3000, 0x4000),
    ] {
        let (cpu, _, step) = exec(&tr(op, 0, 2, 4), |cpu, mem| {
            one_to_one(cpu, mem, 0x99);
            // The fourth argument of one byte selects the entry at
            // X'5801' of a table at X'57F8'.
            mem.write(0x3000, &[0, 1, 0, 9, 0, 3, 0, 4]).unwrap();
            mem.write(0x57F8, &[0, 1, 0, 2, 0, 3, 0, 1, 2]).unwrap();
            translation(cpu, mem, INVALID);
            cpu.gpr[0] = 0x9999;
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[1]) = (first, second, table);
            cpu.facilities.insert(facility(ENHANCEMENT));
        });
        assert_eq!(step, Step::Executed, "{op:02X} {first:X} {second:X}");
        assert_eq!(cpu.psw.cc, 3);
        assert!(cpu.gpr[3] < 8 && cpu.gpr[3] != 0);
    }

    // MVCLU: two characters to the page's end, then condition code 3.
    let (mut cpu, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"ABCDEFGH").unwrap();
        pairs(cpu, 8, 8);
        translation(cpu, mem, INVALID);
        cpu.gpr[2] = 0x57FC;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5800, 4, 0x3004, 4, 3)
    );
    assert_eq!(bytes(&mem, 0x57FC, 5), b"ABCD\0");
    cpu.psw.address = 0x1000;
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(P::PageTranslation)
    );
    assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x5800, 4));

    // CLCLU stores nothing: its exception is taken where it occurs, and
    // the registers stay.
    let (cpu, mem, step) = exec(&rsy(CLCLU, 2, 4, 0, 0, 0), |cpu, mem| {
        mem.write(0x57FC, &[0; 4]).unwrap();
        pairs(cpu, 8, 8);
        translation(cpu, mem, INVALID);
        cpu.gpr[2] = 0x57FC;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[5]), (0x57FC, 8, 8));
}

#[test]
fn an_addressing_exception_with_dat_on_is_not_taken_for_a_termination() {
    // A page whose frame is beyond main storage: the addressing
    // exception of the operand's location terminates, that of a table's
    // entry suppresses, and the two are not told apart: condition code
    // 3 before the character, then the exception at the first.
    let (mut cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        translation(cpu, mem, NO_FRAME);
        cpu.gpr[2] = 0x57FE;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.psw.cc), (0x5800, 6, 3));
    cpu.psw.address = 0x1000;
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x5800, 6));
}

#[test]
fn an_exception_that_terminates_is_taken_at_its_character() {
    // A protection exception terminates the operation, and what the
    // instruction was due to change is unpredictable (GA22-7000-10,
    // pp. 5-9 and 6-23). As on Hercules: the interruption at the
    // character, with the old PSW at the next instruction, the
    // characters before it stored, and for a translate the registers
    // after them and condition code 3.
    let keys = |cpu: &mut Cpu, mem: &MainStorage| {
        // The PSW key 1, and that key for the first operand's first
        // block; its second block at X'5800' keeps the key 0.
        for block in [0x1000u64, 0x3000, 0x4000, 0x5000] {
            mem.set_key(block, ferrite_mem::StorageKey::from_byte(0x10))
                .unwrap();
        }
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    };
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        keys(cpu, mem);
        cpu.gpr[2] = 0x57FE;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0004);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]), (0x5800, 6, 0x3002));
    assert_eq!(bytes(&mem, 0x57FE, 3), [0x41, 0x42, 0]);
    assert_eq!(old_cc(&mem), 3);
    // At the first character: the registers and the condition code
    // stay as they were.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        keys(cpu, mem);
        cpu.gpr[2] = 0xFF00_5800;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]),
        (0xFF00_5800, 8, 0xAA00_3000)
    );
    assert_eq!(old_cc(&mem), 2);

    // What a terminated instruction has stored and placed in registers
    // are PER events with its exception (GA22-7000-10, p. 4-21, rule 4,
    // and the figure on p. 4-22).
    for (cr9, code) in [
        (0x2000_0000u32, 0x2),
        (0x1000_2000, 0x1),
        (0x1000_1000, 0x1),
    ] {
        let (_, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
            one_to_one(cpu, mem, 0x99);
            keys(cpu, mem);
            cpu.gpr[2] = 0x57FE;
            cpu.psw = Psw::from_bytes([0x40, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = (0x57FF, 0x57FF);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{cr9:X}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0084);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, code, "{cr9:X}");
    }

    // An entry of the table beyond main storage, without DAT: the
    // addressing exception terminates too.
    let (cpu, mem, step) = exec(&tr(TROO, 0, 2, 4), |cpu, mem| {
        one_to_one(cpu, mem, 0x99);
        mem.write(0x3000, &[0x10, 0xF0]).unwrap();
        cpu.gpr[1] = 0xFF80;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]), (0x5001, 7, 0x3001));

    // MVCLU: the characters before it stored, the registers after
    // them, and the condition code as it was.
    let (cpu, mem, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        mem.write(0x3000, b"ABCDEFGH").unwrap();
        pairs(cpu, 8, 8);
        keys(cpu, mem);
        cpu.gpr[2] = 0xFF00_57FC;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(mem.read_u32(44).unwrap(), 0x1006);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0x5800, 4, 0x3004, 4)
    );
    assert_eq!(bytes(&mem, 0x57FC, 5), b"ABCD\0");
    assert_eq!(old_cc(&mem), 2);
    // At the first character: the registers stay as they were.
    let (cpu, _, step) = exec(&rsy(MVCLU, 2, 4, 0, 0x041, 0), |cpu, mem| {
        pairs(cpu, 8, 8);
        keys(cpu, mem);
        cpu.gpr[2] = 0xFF00_5800;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0xFF00_5800, 8, 0xAA00_3000, 8)
    );
}

/// One of each of the eleven.
fn all() -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = [TRTT, TRTO, TROT, TROO]
        .iter()
        .map(|&op| tr(op, 0, 2, 4).to_vec())
        .collect();
    all.push(rsy(MVCLU, 2, 4, 0, 0x041, 0).to_vec());
    all.push(rsy(CLCLU, 2, 4, 0, 0x041, 0).to_vec());
    for op in [PKU, UNPKU, PKA, UNPKA] {
        all.push(ss(op, 3, 9, 0x100, 9, 0x200).to_vec());
    }
    all.push(tp(2, 9, 0x200).to_vec());
    assert_eq!(all.len(), 11);
    all
}

#[test]
fn all_of_them_in_the_problem_state() {
    // None is privileged.
    for text in all() {
        let (_, _, step) = exec(&text, |cpu, mem| {
            one_to_one(cpu, mem, 0x99);
            mem.write(0x3200, &packed(0xC)).unwrap();
            cpu.gpr[5] = 4;
            cpu.gpr[9] = 0x3000;
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // long-displacement facility alone.
        for long in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if long {
                    cpu.facilities.insert(facility(LONG));
                }
                one_to_one(cpu, mem, 0x99);
                cpu.gpr[9] = 0x3000;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0xFF00_5000, 8));
            assert_eq!(bytes(&mem, 0x5000, 1), [0]);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (ETF2, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // What X'B9', X'EB' and the first bytes X'E0' to X'EF' have besides
    // is not in the catalogue: an operation exception, and nothing for
    // the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0x8F, 0x9B, 0x9F] {
        texts.push(tr(op, 0, 2, 4).to_vec());
    }
    for op in [0x8D, 0x90, 0xC1, 0xBF] {
        texts.push(rsy(op, 2, 4, 0, 0, 0).to_vec());
    }
    for op in [0xE0, 0xE3, 0xE4, 0xE7, 0xEC, 0xED, 0xEE, 0xEF] {
        texts.push(ss(op, 3, 9, 0x100, 9, 0x200).to_vec());
    }
    // TP's operation code is its first and its sixth byte, not its
    // second.
    texts.push(vec![0xEB, 0xC0, 0x90, 0x00, 0x00, 0x00]);
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, _| cpu.gpr[9] = 0x3000);
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            interruption(&mem),
            (text.len() as u32) << 16 | 0x0001,
            "{text:02X?}"
        );
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
