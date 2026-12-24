//! ESA/390's basic floating-point extensions on an S/370: the twelve
//! additional floating-point registers, 1, 3, 5, 7 and 8 to 15, and the
//! AFP-register-control bit, bit 13 of control register 0, as
//! SA22-7201-08 defines them (pp. 9-2 and 9-3).
//!
//! The facility has no instructions of its own. What an instruction of
//! S/370's floating point, DXR, SQDR or SQER does with an additional
//! register is tested here against what it does with one of S/370's
//! four, which the other tests and the oracle have.

use ferrite_arch_s370::{
    Configuration, Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES,
    S370_STANDARD_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const FACILITY: &str = "basic-floating-point-extensions";

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

/// What register `r` of the sixteen holds before.
fn before(r: usize) -> u64 {
    0x7A00_0000_0000_00A0 | (r as u64) << 48 | r as u64
}

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// facility, DXR and the square root, and with the control bit one; a
/// program interruption leads to a disabled wait at X'2000'. General
/// register 3 has X'3000', for a storage operand; locations 144-147
/// have X'EE'. Register r of the sixteen has [`before`].
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(144, &[0xEE; 4]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in [FACILITY, "hercules-ipm-dxr", "square-root"] {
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

fn rr(op: u8, r1: usize, r2: usize) -> Vec<u8> {
    vec![op, (r1 << 4 | r2) as u8]
}

/// RX with the operand at 0(,3).
fn rx(op: u8, r1: usize) -> Vec<u8> {
    vec![op, (r1 << 4) as u8, 0x30, 0x00]
}

/// DXR, SQDR or SQER (RRE).
fn rre(op: u8, r1: usize, r2: usize) -> Vec<u8> {
    vec![0xB2, op, 0x00, (r1 << 4 | r2) as u8]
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

/// How an instruction of the floating point takes its registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operand {
    /// Short or long: any register.
    One,
    /// Extended: the registers n and n + 2.
    Pair,
}
use Operand::{One, Pair};

/// An instruction with two floating-point registers: its name, its text
/// for R1 and R2, and how each of the two is taken.
type RegisterInstruction = (String, fn(usize, usize) -> Vec<u8>, Operand, Operand);

/// S/370's floating-point instructions with two registers, and DXR,
/// SQDR and SQER beside them.
fn register_instructions() -> Vec<RegisterInstruction> {
    let mut list: Vec<RegisterInstruction> = Vec::new();
    macro_rules! rr {
        ($op:literal, $a:expr, $b:expr) => {
            list.push((format!("{:02X}", $op), |r1, r2| rr($op, r1, r2), $a, $b))
        };
    }
    // LPDR, LNDR, LTDR, LCDR, HDR; LRDR, MXR, MXDR; LDR to SWR.
    rr!(0x20, One, One);
    rr!(0x21, One, One);
    rr!(0x22, One, One);
    rr!(0x23, One, One);
    rr!(0x24, One, One);
    rr!(0x25, One, Pair);
    rr!(0x26, Pair, Pair);
    rr!(0x27, Pair, One);
    rr!(0x28, One, One);
    rr!(0x29, One, One);
    rr!(0x2A, One, One);
    rr!(0x2B, One, One);
    rr!(0x2C, One, One);
    rr!(0x2D, One, One);
    rr!(0x2E, One, One);
    rr!(0x2F, One, One);
    // LPER, LNER, LTER, LCER, HER; LRER, AXR, SXR; LER to SUR.
    rr!(0x30, One, One);
    rr!(0x31, One, One);
    rr!(0x32, One, One);
    rr!(0x33, One, One);
    rr!(0x34, One, One);
    rr!(0x35, One, One);
    rr!(0x36, Pair, Pair);
    rr!(0x37, Pair, Pair);
    rr!(0x38, One, One);
    rr!(0x39, One, One);
    rr!(0x3A, One, One);
    rr!(0x3B, One, One);
    rr!(0x3C, One, One);
    rr!(0x3D, One, One);
    rr!(0x3E, One, One);
    rr!(0x3F, One, One);
    list.push(("DXR".into(), |r1, r2| rre(0x2D, r1, r2), Pair, Pair));
    list.push(("SQDR".into(), |r1, r2| rre(0x44, r1, r2), One, One));
    list.push(("SQER".into(), |r1, r2| rre(0x45, r1, r2), One, One));
    list
}

/// S/370's floating-point instructions with a register and a storage
/// operand: the operation code, how R1 is taken, and whether it stores.
const STORAGE_INSTRUCTIONS: [(u8, Operand, bool); 19] = [
    (0x60, One, true),   // STD
    (0x67, Pair, false), // MXD
    (0x68, One, false),
    (0x69, One, false),
    (0x6A, One, false),
    (0x6B, One, false),
    (0x6C, One, false),
    (0x6D, One, false),
    (0x6E, One, false),
    (0x6F, One, false),
    (0x70, One, true), // STE
    (0x78, One, false),
    (0x79, One, false),
    (0x7A, One, false),
    (0x7B, One, false),
    (0x7C, One, false),
    (0x7D, One, false),
    (0x7E, One, false),
    (0x7F, One, false),
];

/// Operands: two extended numbers each, the high-order and the
/// low-order part.
const NUMBERS: [[u64; 4]; 5] = [
    [
        0x4212_3456_789A_BCDE,
        0x3411_1111_1111_1111,
        0x4133_3333_3333_3333,
        0x3322_2222_2222_2222,
    ],
    [
        0xC1F0_0000_0000_0001,
        0xB300_0000_0000_0007,
        0x4020_0000_0000_0000,
        0x3200_0000_0000_0000,
    ],
    [0, 0, 0x4110_0000_0000_0000, 0],
    [
        0x7FFF_FFFF_FFFF_FFFF,
        0x71FF_FFFF_FFFF_FFFF,
        0x7FFF_FFFF_FFFF_FFFF,
        0x71FF_FFFF_FFFF_FFFF,
    ],
    [
        0x4000_0000_0012_3456,
        0x3200_0000_0000_0000,
        0xC210_0000_0000_0000,
        0xB400_0000_0000_0000,
    ],
];

/// What a run left that the instruction may have changed: how the step
/// ended, the condition code, the interruption, and the registers of
/// the first and of the second operand, each with its pair's other.
type Outcome = (Step, u8, u32, [u64; 4]);

fn outcome(cpu: &Cpu, mem: &MainStorage, step: Step, r1: usize, r2: usize) -> Outcome {
    let code = match step {
        Step::ProgramInterruption(_) => interruption(mem),
        _ => 0,
    };
    let pair = |r: usize| [cpu.fp_reg(r), cpu.fp_reg((r + 2) & 0xF)];
    let ([a, b], [c, d]) = (pair(r1), pair(r2));
    (step, cpu.psw.cc, code, [a, b, c, d])
}

/// Places the numbers `n` as the first and the second operand of an
/// instruction with the registers `r1` and `r2`, each with its pair's
/// other register.
fn place(cpu: &mut Cpu, n: &[u64; 4], r1: usize, r2: usize) {
    place_as(cpu, n, (r1, Pair), (r2, Pair));
}

/// As [`place`], with the other register of a pair only for an operand
/// that is one.
fn place_as(cpu: &mut Cpu, n: &[u64; 4], first: (usize, Operand), second: (usize, Operand)) {
    for ((r, operand), n) in [(second, &n[2..]), (first, &n[..2])] {
        cpu.set_fp_reg(r, n[0]);
        if operand == Pair {
            cpu.set_fp_reg(r + 2, n[1]);
        }
    }
}

#[test]
fn the_sixteen_registers_by_their_numbers() {
    let mut cpu = Cpu::new();
    for r in 0..16 {
        cpu.set_fp_reg(r, before(r));
    }
    for r in 0..16 {
        assert_eq!(cpu.fp_reg(r), before(r), "{r}");
    }
    // S/370's four are where they were; the others follow in the order
    // of their numbers.
    assert_eq!(cpu.fpr, [before(0), before(2), before(4), before(6)]);
    assert_eq!(
        cpu.afp,
        [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15].map(before)
    );
    // One register set changes no other.
    for r in 0..16 {
        let mut cpu = cpu.clone();
        cpu.set_fp_reg(r, 0);
        for other in 0..16 {
            let expected = if other == r { 0 } else { before(other) };
            assert_eq!(cpu.fp_reg(other), expected, "{r} {other}");
        }
    }
}

#[test]
fn every_register_is_loaded_and_stored() {
    const NUMBER: u64 = 0x4312_3456_789A_BCDE;
    for r in 0..16 {
        // LD and STD.
        let (cpu, _, step) = exec(&rx(0x68, r), |_, mem| {
            mem.write(0x3000, &NUMBER.to_be_bytes()).unwrap()
        });
        assert_eq!(step, Step::Executed, "LD {r}");
        for other in 0..16 {
            let expected = if other == r { NUMBER } else { before(other) };
            assert_eq!(cpu.fp_reg(other), expected, "LD {r}: {other}");
        }
        let (_, mem, step) = exec(&rx(0x60, r), |_, _| ());
        assert_eq!(step, Step::Executed, "STD {r}");
        assert_eq!(mem.read_u64(0x3000).unwrap(), before(r), "STD {r}");
        // LE and STE: the left half.
        let (cpu, _, step) = exec(&rx(0x78, r), |_, mem| {
            mem.write(0x3000, &NUMBER.to_be_bytes()).unwrap()
        });
        assert_eq!(step, Step::Executed, "LE {r}");
        let expected = (NUMBER & !0xFFFF_FFFF) | (before(r) & 0xFFFF_FFFF);
        assert_eq!(cpu.fp_reg(r), expected, "LE {r}");
        let (_, mem, step) = exec(&rx(0x70, r), |_, _| ());
        assert_eq!(step, Step::Executed, "STE {r}");
        assert_eq!(
            mem.read_u64(0x3000).unwrap(),
            before(r) & !0xFFFF_FFFF,
            "STE {r}"
        );
    }
}

#[test]
fn every_register_is_loaded_from_every_other() {
    for r1 in 0..16 {
        for r2 in 0..16 {
            let (cpu, _, step) = exec(&rr(0x28, r1, r2), |_, _| ());
            assert_eq!(step, Step::Executed, "LDR {r1},{r2}");
            let (ler, _, step) = exec(&rr(0x38, r1, r2), |_, _| ());
            assert_eq!(step, Step::Executed, "LER {r1},{r2}");
            for other in 0..16 {
                let (long, short) = if other == r1 {
                    (
                        before(r2),
                        (before(r2) & !0xFFFF_FFFF) | (before(r1) & 0xFFFF_FFFF),
                    )
                } else {
                    (before(other), before(other))
                };
                assert_eq!(cpu.fp_reg(other), long, "LDR {r1},{r2}: {other}");
                assert_eq!(ler.fp_reg(other), short, "LER {r1},{r2}: {other}");
            }
        }
    }
}

/// The registers that may be the first of a pair, and the others.
const PAIRS: [usize; 8] = [0, 1, 4, 5, 8, 9, 12, 13];
const NO_PAIRS: [usize; 8] = [2, 3, 6, 7, 10, 11, 14, 15];

#[test]
fn an_instruction_does_with_an_additional_register_what_it_does_with_one_of_s370() {
    // Registers that every operand may have: the first of a pair each,
    // and the two pairs apart.
    const REGISTERS: [(usize, usize); 12] = [
        (1, 5),
        (5, 1),
        (8, 12),
        (12, 8),
        (9, 13),
        (13, 9),
        (0, 8),
        (9, 4),
        (1, 4),
        (0, 5),
        (13, 12),
        (8, 1),
    ];
    for (name, text, _, _) in register_instructions() {
        for n in &NUMBERS {
            let (cpu, mem, step) = exec(&text(0, 4), |cpu, _| place(cpu, n, 0, 4));
            let expected = outcome(&cpu, &mem, step, 0, 4);
            for (r1, r2) in REGISTERS {
                let (cpu, mem, step) = exec(&text(r1, r2), |cpu, _| place(cpu, n, r1, r2));
                assert_eq!(
                    outcome(&cpu, &mem, step, r1, r2),
                    expected,
                    "{name} {r1},{r2} of {n:016X?}"
                );
                // No other register is touched.
                for other in 0..16 {
                    if ![r1, r1 + 2, r2, r2 + 2].contains(&other) {
                        assert_eq!(
                            cpu.fp_reg(other),
                            before(other),
                            "{name} {r1},{r2}: {other}"
                        );
                    }
                }
            }
        }
    }
    for (op, _, stores) in STORAGE_INSTRUCTIONS {
        for n in &NUMBERS {
            let run = |r1: usize| {
                let (cpu, mem, step) = exec(&rx(op, r1), |cpu, mem| {
                    place(cpu, n, r1, r1);
                    mem.write(0x3000, &n[2].to_be_bytes()).unwrap();
                });
                let stored = mem.read_u64(0x3000).unwrap();
                assert_eq!(stored != n[2], stores && n[0] != n[2], "{op:02X} {r1}");
                for other in 0..16 {
                    if ![r1, r1 + 2].contains(&other) {
                        assert_eq!(cpu.fp_reg(other), before(other), "{op:02X} {r1}: {other}");
                    }
                }
                (outcome(&cpu, &mem, step, r1, r1), stored)
            };
            let expected = run(0);
            for r1 in [1, 5, 8, 9, 12, 13, 4] {
                assert_eq!(run(r1), expected, "{op:02X} {r1} of {n:016X?}");
            }
        }
    }
}

#[test]
fn a_short_or_long_operand_takes_any_register() {
    // Also the second of a pair. The operands do not overlap.
    for (name, text, first, second) in register_instructions() {
        let n = &NUMBERS[0];
        let (cpu, mem, step) = exec(&text(0, 4), |cpu, _| place(cpu, n, 0, 4));
        let expected = outcome(&cpu, &mem, step, 0, 4);
        let firsts: &[usize] = if first == One { &[3, 7, 10, 15] } else { &[13] };
        let seconds: &[usize] = if second == One {
            &[2, 6, 11, 14]
        } else {
            &[12]
        };
        for &r1 in firsts {
            for &r2 in seconds {
                let (cpu, mem, step) = exec(&text(r1, r2), |cpu, _| {
                    place_as(cpu, n, (r1, first), (r2, second))
                });
                let got = outcome(&cpu, &mem, step, r1, r2);
                assert_eq!(
                    (&got.0, got.1, got.2),
                    (&expected.0, expected.1, expected.2),
                    "{name} {r1},{r2}"
                );
                // What a pair's other register has is no part of a
                // short or long operand.
                assert_eq!(got.3[0], expected.3[0], "{name} {r1},{r2}");
                assert_eq!(got.3[2], expected.3[2], "{name} {r1},{r2}");
                if first == Pair {
                    assert_eq!(got.3[1], expected.3[1], "{name} {r1},{r2}");
                }
                if second == Pair {
                    assert_eq!(got.3[3], expected.3[3], "{name} {r1},{r2}");
                }
                // No other register is touched.
                let mut used = vec![r1, r2];
                if first == Pair {
                    used.push(r1 + 2);
                }
                if second == Pair {
                    used.push(r2 + 2);
                }
                for other in 0..16 {
                    if !used.contains(&other) {
                        assert_eq!(
                            cpu.fp_reg(other),
                            before(other),
                            "{name} {r1},{r2}: {other}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn an_extended_operand_is_in_the_registers_n_and_n_plus_2() {
    // AXR of 1 and 2 in every pair: 3, with a low-order part whose
    // characteristic is 14 less, in the first operand's registers.
    for r1 in PAIRS {
        for r2 in PAIRS {
            if r1 == r2 {
                continue;
            }
            let (cpu, _, step) = exec(&rr(0x36, r1, r2), |cpu, _| {
                cpu.set_fp_reg(r1, 0x4110_0000_0000_0000);
                cpu.set_fp_reg(r1 + 2, 0);
                cpu.set_fp_reg(r2, 0x4120_0000_0000_0000);
                cpu.set_fp_reg(r2 + 2, 0x3300_0000_0000_0005);
            });
            assert_eq!(step, Step::Executed, "AXR {r1},{r2}");
            assert_eq!(cpu.fp_reg(r1), 0x4130_0000_0000_0000, "AXR {r1},{r2}");
            assert_eq!(cpu.fp_reg(r1 + 2), 0x3300_0000_0000_0005, "AXR {r1},{r2}");
            assert_eq!(cpu.psw.cc, 2);
        }
    }
}

#[test]
fn an_extended_operand_in_no_pair_is_a_specification_exception() {
    for (name, text, first, second) in register_instructions() {
        for bad in NO_PAIRS {
            for good in [0, 1, 12] {
                for (r1, r2, is_pair) in [(bad, good, first == Pair), (good, bad, second == Pair)] {
                    let (cpu, mem, step) = exec(&text(r1, r2), |_, _| ());
                    if !is_pair {
                        assert_ne!(
                            step,
                            Step::ProgramInterruption(P::Specification),
                            "{name} {r1},{r2}"
                        );
                        continue;
                    }
                    assert_eq!(
                        step,
                        Step::ProgramInterruption(P::Specification),
                        "{name} {r1},{r2}"
                    );
                    assert_eq!(interruption(&mem) & 0xFFFF, 0x0006);
                    for r in 0..16 {
                        assert_eq!(cpu.fp_reg(r), before(r), "{name} {r1},{r2}: {r}");
                    }
                    // Nothing at 144-147: no data exception.
                    assert_eq!(dxc(&mem), 0xEEEE_EEEE);
                }
            }
        }
    }
    // MXD is the one with a storage operand and a pair.
    for bad in NO_PAIRS {
        let (_, mem, step) = exec(&rx(0x67, bad), |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "MXD {bad}"
        );
        assert_eq!(interruption(&mem), 0x0004_0006);
    }
}

#[test]
fn without_the_control_bit_an_additional_register_is_a_data_exception_with_the_code_1() {
    for (name, text, first, second) in register_instructions() {
        // S/370's four need no bit.
        let (_, _, step) = exec(&text(0, 4), |cpu, _| {
            cpu.cr[0] &= !AFP;
            place(cpu, &NUMBERS[0], 0, 4);
        });
        assert_eq!(step, Step::Executed, "{name}");
        // One additional register is enough, as either operand; the
        // other register of a pair counts with its first.
        for (r1, r2) in [(1, 4), (0, 5), (8, 12), (13, 9), (0, 9), (12, 4)] {
            let (cpu, mem, step) = exec(&text(r1, r2), |cpu, _| cpu.cr[0] &= !AFP);
            assert_eq!(step, Step::ProgramInterruption(P::Data), "{name} {r1},{r2}");
            let length = text(r1, r2).len() as u32;
            assert_eq!(
                interruption(&mem),
                length << 16 | 0x0007,
                "{name} {r1},{r2}"
            );
            assert_eq!(dxc(&mem), 0x0000_0001, "{name} {r1},{r2}");
            assert_eq!(cpu.psw.address, 0x2000);
            for r in 0..16 {
                assert_eq!(cpu.fp_reg(r), before(r), "{name} {r1},{r2}: {r}");
            }
        }
        // A short or long operand in an additional register that is the
        // second of a pair.
        if first == One {
            let (_, mem, step) = exec(&text(3, 4), |cpu, _| cpu.cr[0] &= !AFP);
            assert_eq!(step, Step::ProgramInterruption(P::Data), "{name} 3,4");
            assert_eq!(dxc(&mem), 1);
        }
        if second == One {
            let (_, mem, step) = exec(&text(0, 15), |cpu, _| cpu.cr[0] &= !AFP);
            assert_eq!(step, Step::ProgramInterruption(P::Data), "{name} 0,15");
            assert_eq!(dxc(&mem), 1);
        }
    }
    for (op, _, _) in STORAGE_INSTRUCTIONS {
        for r1 in [1, 5, 8, 9, 12, 13] {
            let (cpu, mem, step) = exec(&rx(op, r1), |cpu, _| cpu.cr[0] &= !AFP);
            assert_eq!(step, Step::ProgramInterruption(P::Data), "{op:02X} {r1}");
            assert_eq!(interruption(&mem), 0x0004_0007, "{op:02X} {r1}");
            assert_eq!(dxc(&mem), 1, "{op:02X} {r1}");
            assert_eq!(mem.read_u64(0x3000).unwrap(), 0, "{op:02X} {r1}");
            for r in 0..16 {
                assert_eq!(cpu.fp_reg(r), before(r), "{op:02X} {r1}: {r}");
            }
        }
    }
}

#[test]
fn the_data_exception_comes_before_the_storage_operand_is_reached() {
    // As on the oracle: an operand beyond storage, or protected, is not
    // looked at.
    for (op, _, _) in STORAGE_INSTRUCTIONS {
        let (_, mem, step) = exec(&rx(op, 1), |cpu, _| {
            cpu.cr[0] &= !AFP;
            cpu.gpr[3] = 0x00FF_F000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{op:02X}");
        assert_eq!(dxc(&mem), 1);
        // With the bit the operand is reached.
        let (_, _, step) = exec(&rx(op, 1), |cpu, _| cpu.gpr[3] = 0x00FF_F000);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
    }
}

#[test]
fn the_specification_exception_comes_before_the_data_exception() {
    // "If the conditions for both a data exception and a specification
    // exception exist, it is unpredictable which exception is
    // reported" (SA22-7201-08, p. 9-3). Model choice: the specification
    // exception, whichever operand has it.
    let clear = |cpu: &mut Cpu, _: &MainStorage| cpu.cr[0] &= !AFP;
    for text in [
        rr(0x25, 3, 2),    // LRDR: R1 additional, R2 no pair
        rr(0x25, 1, 6),    // LRDR
        rr(0x36, 3, 0),    // AXR: R1 additional and no pair
        rr(0x36, 1, 2),    // AXR: R1 additional, R2 no pair
        rr(0x36, 2, 1),    // AXR: R1 no pair, R2 additional
        rr(0x26, 8, 10),   // MXR: R2 additional and no pair
        rr(0x27, 2, 9),    // MXDR: R1 no pair, R2 additional
        rr(0x27, 15, 0),   // MXDR
        rre(0x2D, 14, 13), // DXR
        rre(0x2D, 5, 6),   // DXR
        rx(0x67, 7),       // MXD
        rx(0x67, 10),      // MXD
    ] {
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE, "{text:02X?}");
        for r in 0..16 {
            assert_eq!(cpu.fp_reg(r), before(r));
        }
    }
}

#[test]
fn the_code_is_stored_in_the_ec_mode_only() {
    // The BC mode has nothing at 144-147 (as on the oracle).
    let (cpu, mem, step) = exec(&rr(0x28, 1, 0), |cpu, mem| {
        cpu.cr[0] &= !AFP;
        cpu.psw = Psw::from_bytes([0x00, 0x00, 0x00, 0, 0, 0, 0x10, 0x00]);
        mem.write(104, &[0x00, 0x02, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    // The old PSW has the code and the length.
    assert_eq!(mem.read_u32(40).unwrap() & 0xFFFF, 0x0007);
    let mut ilc = [0u8];
    mem.read(44, &mut ilc).unwrap();
    assert_eq!(ilc[0] >> 6, 1);
    assert_eq!(cpu.psw.address, 0x2000);
}

#[test]
fn every_data_exception_has_its_code_stored() {
    // A decimal operand that is no number: the code zero (SA22-7201-08,
    // p. 6-21), stored with the facility and not without.
    let ap = [0xFA, 0x00, 0x30, 0x00, 0x30, 0x01];
    let (_, mem, step) = exec(&ap, |_, mem| mem.write(0x3000, &[0xFF, 0xFF]).unwrap());
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 0);
    let (_, mem, step) = exec(&ap, |cpu, mem| {
        cpu.facilities.remove(facility(FACILITY));
        mem.write(0x3000, &[0xFF, 0xFF]).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    // After a code of 1 the next data exception has its own.
    let (mut cpu, mem, step) = exec(&rr(0x28, 1, 0), |cpu, mem| {
        cpu.cr[0] &= !AFP;
        mem.write(0x2000, &ap).unwrap();
        mem.write(0x3000, &[0xFF, 0xFF]).unwrap();
        // The program new PSW leads to the decimal instruction.
        mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 1);
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 0);
}

#[test]
fn without_the_facility_an_additional_register_is_a_specification_exception() {
    // S/370's rule, whatever bit 13 of control register 0 is.
    for bit in [0, AFP] {
        let setup = |cpu: &mut Cpu, _: &MainStorage| {
            cpu.facilities.remove(facility(FACILITY));
            cpu.cr[0] = (cpu.cr[0] & !AFP) | bit;
        };
        for (name, text, _, _) in register_instructions() {
            for (r1, r2) in [
                (1, 4),
                (0, 5),
                (8, 12),
                (13, 9),
                (0, 9),
                (12, 4),
                (3, 0),
                (0, 15),
            ] {
                let (cpu, mem, step) = exec(&text(r1, r2), setup);
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Specification),
                    "{name} {r1},{r2}"
                );
                assert_eq!(dxc(&mem), 0xEEEE_EEEE);
                for r in 0..16 {
                    assert_eq!(cpu.fp_reg(r), before(r));
                }
            }
            // An extended operand is in 0 or 4 only.
            let (_, _, step) = exec(&text(2, 6), setup);
            let pair = name == "25" || name == "26" || name == "27" || name == "36";
            let pair = pair || name == "37" || name == "DXR";
            assert_eq!(
                step == Step::ProgramInterruption(P::Specification),
                pair,
                "{name} 2,6"
            );
        }
        for (op, _, _) in STORAGE_INSTRUCTIONS {
            for r1 in [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
                let (_, mem, step) = exec(&rx(op, r1), setup);
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Specification),
                    "{op:02X} {r1}"
                );
                assert_eq!(interruption(&mem), 0x0004_0006);
            }
        }
    }
}

#[test]
fn by_execute_and_in_the_problem_state() {
    // EX 0,0(,3) of LDR 1,0: the data exception has EXECUTE's length.
    let ex = [0x44, 0x00, 0x30, 0x00];
    let (_, mem, step) = exec(&ex, |cpu, mem| {
        cpu.cr[0] &= !AFP;
        mem.write(0x3000, &rr(0x28, 1, 0)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(interruption(&mem), 0x0004_0007);
    assert_eq!(dxc(&mem), 1);
    let (cpu, _, step) = exec(&ex, |_, mem| mem.write(0x3000, &rr(0x28, 1, 0)).unwrap());
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(1), before(0));
    // The stores by EXECUTE: STD 9,8(,3) and STE 13,8(,3).
    for (op, r, stored) in [
        (0x60, 9usize, before(9)),
        (0x70, 13, before(13) & !0xFFFF_FFFF),
    ] {
        let target = [op, (r << 4) as u8, 0x30, 0x08];
        let (_, mem, step) = exec(&ex, |_, mem| mem.write(0x3000, &target).unwrap());
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(mem.read_u64(0x3008).unwrap(), stored, "{op:02X}");
        let (_, mem, step) = exec(&ex, |cpu, mem| {
            cpu.cr[0] &= !AFP;
            mem.write(0x3000, &target).unwrap();
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{op:02X}");
        assert_eq!(dxc(&mem), 1, "{op:02X}");
        assert_eq!(mem.read_u64(0x3008).unwrap(), 0, "{op:02X}");
    }
    // The registers are no privilege: the problem state has them with
    // the bit, and the data exception without.
    let problem = |cpu: &mut Cpu| cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0]);
    let (cpu, _, step) = exec(&rr(0x28, 9, 15), |cpu, _| problem(cpu));
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(9), before(15));
    let (_, mem, step) = exec(&rr(0x28, 9, 15), |cpu, _| {
        problem(cpu);
        cpu.cr[0] &= !AFP;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 1);
}

#[test]
fn the_control_bit_is_a_bit_of_control_register_0_like_another() {
    // LCTL 0,0,0(3) sets it, STCTL 0,0,8(3) shows it; the instruction
    // after uses a register it allows.
    let (mut cpu, mem) = machine();
    cpu.cr[0] &= !AFP;
    let before_cr0 = cpu.cr[0];
    mem.write(0x3000, &(before_cr0 | AFP).to_be_bytes())
        .unwrap();
    let text = [
        0xB7, 0x00, 0x30, 0x00, // LCTL 0,0,0(3)
        0xB6, 0x00, 0x30, 0x08, // STCTL 0,0,8(3)
        0x28, 0x90, // LDR 9,0
    ];
    mem.write(0x1000, &text).unwrap();
    for _ in 0..3 {
        assert_eq!(cpu.step(&mem), Step::Executed);
    }
    assert_eq!(mem.read_u32(0x3008).unwrap(), before_cr0 | AFP);
    assert_eq!(cpu.fp_reg(9), before(0));
}

#[test]
fn the_resets() {
    // "The initial value of the AFP-register-control bit is zero"
    // (SA22-7201-08, p. 9-3): the initial CPU reset sets control
    // register 0 to its initial value. The CPU reset leaves the control
    // registers. Neither changes a floating-point register (Figure 4-8,
    // pp. 4-38 and 4-39); the clear reset is the operator's (`reset
    // clear`), which sets them to zero.
    let (mut cpu, _) = machine();
    cpu.reset(Reset::Cpu);
    assert_ne!(cpu.cr[0] & AFP, 0);
    for r in 0..16 {
        assert_eq!(cpu.fp_reg(r), before(r));
    }
    cpu.reset(Reset::InitialCpu);
    assert_eq!(cpu.cr[0] & AFP, 0);
    for r in 0..16 {
        assert_eq!(cpu.fp_reg(r), before(r));
    }
}

#[test]
fn store_status_has_s370s_four_registers() {
    // Locations 352-383 have registers 0, 2, 4 and 6, and no other is
    // stored: with bit 2 of control register 14 one and an address at
    // 212-215 too, the bit being S/370's I/O-extended-logout control
    // (N20), which MVS sets.
    for cr14_bit2 in [false, true] {
        let (mut cpu, mem) = machine();
        if cr14_bit2 {
            cpu.cr[14] |= 0x2000_0000;
            mem.write(212, &0x0000_5000u32.to_be_bytes()).unwrap();
        }
        cpu.state = RunState::Stopped;
        cpu.store_status(&mem).unwrap();
        for (i, r) in [0, 2, 4, 6].into_iter().enumerate() {
            assert_eq!(mem.read_u64(352 + 8 * i as u64).unwrap(), before(r));
        }
        let mut low = vec![0u8; 0x6000];
        mem.read(0, &mut low).unwrap();
        for r in [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
            let bytes = before(r).to_be_bytes();
            assert!(!low.windows(8).any(|w| w == bytes), "{r}");
        }
    }
}

/// Two CPUs with the facility (and the binary floating point's
/// register), CPU 0 operating at X'1000' in the EC mode, CPU 1 stopped
/// with the sixteen registers of [`before`] and the floating-point-
/// control register X'00080002'; storage at X'3000' to X'3FFF' and
/// X'5000' to X'5FFF' is X'EE'. CPU 0's program is `text`, R4 its
/// status, R5 its parameter (X'3000'), R6 the CPU address 1.
fn two_cpus(text: &[u8], installed: bool) -> (Cpu, Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    let mut facilities = S370_STANDARD_FACILITIES;
    if installed {
        for id in [FACILITY, "binary-floating-point"] {
            facilities.insert(facility(id));
        }
    }
    let config = Configuration::with_facilities(2, facilities);
    let (mut cpu0, mut cpu1) = (config.cpu(0), config.cpu(1));
    for cpu in [&mut cpu0, &mut cpu1] {
        cpu.reset(Reset::InitialCpu);
        cpu.cr[0] |= AFP;
    }
    cpu1.prefix = 0x8000;
    for r in 0..16 {
        cpu1.set_fp_reg(r, before(r));
    }
    cpu1.fpc = 0x0008_0002;
    cpu1.gpr[9] = 0x0909_0909;
    cpu1.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x77, 0x00]);
    cpu1.state = RunState::Operating;
    cpu0.state = RunState::Operating;
    cpu0.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
    cpu0.gpr[5] = 0x3000;
    cpu0.gpr[6] = 1;
    mem.write(0x3000, &[0xEE; 0x1000]).unwrap();
    mem.write(0x5000, &[0xEE; 0x1000]).unwrap();
    mem.write(0x1000, text).unwrap();
    // CPU 1 is stopped by SIGP: so the configuration knows it.
    mem.write(0x0F00, &[0xAE, 0x46, 0x00, 0x05]).unwrap();
    let pc = cpu0.psw;
    cpu0.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x0F, 0x00]);
    assert_eq!(cpu0.step(&mem), Step::Executed);
    assert_eq!(cpu0.psw.cc, 0);
    assert_eq!(cpu1.step(&mem), Step::Stopped);
    cpu0.psw = pc;
    (cpu0, cpu1, mem)
}

/// SIGP 4,6,X'11'.
const STORE_EXTENDED: [u8; 4] = [0xAE, 0x46, 0x00, 0x11];

#[test]
fn store_extended_status_at_address() {
    // The extended save area at X'5000', named at the save area's
    // 212-215, with bits that are ignored.
    let (mut cpu0, mut cpu1, mem) = two_cpus(&STORE_EXTENDED, true);
    mem.write(0x3000 + 212, &0x8000_5ABCu32.to_be_bytes())
        .unwrap();
    for at in [0x3000, 0x5000] {
        mem.set_key(at, StorageKey::from_byte(0)).unwrap();
    }
    assert_eq!(cpu0.step(&mem), Step::Executed);
    assert_eq!(cpu0.psw.cc, 0);
    // CPU 1 stores at its next interruption point; until then it is
    // busy, and SENSE gets cc 2 (SA22-7201-08, p. 4-50).
    mem.write(cpu0.psw.address as u64, &[0xAE, 0x46, 0x00, 0x01])
        .unwrap();
    assert_eq!(cpu0.step(&mem), Step::Executed);
    assert_eq!(cpu0.psw.cc, 2);
    assert_eq!(cpu1.step(&mem), Step::Stopped);
    assert_eq!(cpu1.state, RunState::Stopped);
    // The extended save area: registers 0-15, the FPC, twelve zeros.
    for r in 0..16 {
        assert_eq!(
            mem.read_u64(0x5000 + 8 * r as u64).unwrap(),
            before(r),
            "{r}"
        );
    }
    assert_eq!(mem.read_u32(0x5080).unwrap(), 0x0008_0002);
    let mut rest = [0u8; 16];
    mem.read(0x5084, &mut rest).unwrap();
    assert_eq!(
        rest,
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xEE, 0xEE, 0xEE, 0xEE]
    );
    // The save area: store status's fields, at its offsets.
    assert_eq!(mem.read_u32(0x3000 + 264).unwrap(), 0x8000);
    assert_eq!(mem.read_u64(0x3000 + 256).unwrap(), 0x0008_0000_0000_7700);
    for (i, r) in [0, 2, 4, 6].into_iter().enumerate() {
        assert_eq!(
            mem.read_u64(0x3000 + 352 + 8 * i as u64).unwrap(),
            before(r)
        );
    }
    assert_eq!(mem.read_u32(0x3000 + 384 + 4 * 9).unwrap(), 0x0909_0909);
    assert_eq!(mem.read_u32(0x3000 + 448).unwrap(), cpu1.cr[0]);
    // What stays: 0-211 but the word at 212, 232-255, 268-287, and
    // 288-351 too (no access registers on an S/370, N20).
    let mut area = vec![0u8; 512];
    mem.read(0x3000, &mut area).unwrap();
    for (from, to) in [(0, 212), (232, 256), (268, 352)] {
        assert!(area[from..to].iter().all(|&b| b == 0xEE), "{from}");
    }
    assert_eq!(&area[212..216], &[0x80, 0x00, 0x5A, 0xBC]);
    // Both were stored into, as a store status is (no protection).
    for at in [0x3000, 0x5000] {
        assert!(mem.key(at).unwrap().changed(), "{at:X}");
    }
    // Nothing of CPU 1 went to absolute 0-511 or to its prefix area.
    for base in [0u64, 0x8000] {
        assert_eq!(mem.read_u64(base + 352).unwrap(), 0, "{base:X}");
    }
}

#[test]
fn store_extended_status_at_address_is_refused() {
    // Each case: the parameter, the word at the save area's 212-215,
    // the status (cc 1).
    let cases: [(u32, u32, u32); 7] = [
        // The save area beyond storage (64K), its extended save area at
        // zero, beyond storage, and in its last 4K.
        (0x0001_0000, 0x0000_5000, 0x100),
        (0x0000_3000, 0x0000_0000, 0x100),
        (0x0000_3000, 0x0001_0000, 0x100),
        (0x0000_3000, 0x0000_0FFF, 0x100),
        (0x0000_3000, 0x0001_F000, 0x100),
        // Bits 0 and 23-31 of the parameter are ignored, and the save
        // area is valid: accepted. The last 512 bytes of storage and its
        // last 4K are available.
        (0x8000_31FF, 0x0000_5000, 0),
        (0x0000_FE00, 0x0000_F000, 0),
    ];
    for (parameter, word, status) in cases {
        let (mut cpu0, _, mem) = two_cpus(&STORE_EXTENDED, true);
        cpu0.gpr[5] = parameter;
        cpu0.gpr[4] = 0xEEEE_EEEE;
        let save = u64::from(parameter & 0x7FFF_FE00);
        if save < 0x1_0000 {
            mem.write(save + 212, &word.to_be_bytes()).unwrap();
        }
        assert_eq!(cpu0.step(&mem), Step::Executed);
        let expected = if status == 0 {
            (0, 0xEEEE_EEEE)
        } else {
            (1, status)
        };
        assert_eq!(
            (cpu0.psw.cc, cpu0.gpr[4]),
            expected,
            "{parameter:08X} {word:08X}"
        );
    }
    // A CPU that is operating, and the CPU itself: incorrect state.
    let (mut cpu0, mut cpu1, mem) = two_cpus(&STORE_EXTENDED, true);
    mem.write(0x3000 + 212, &0x0000_5000u32.to_be_bytes())
        .unwrap();
    cpu1.state = RunState::Operating;
    mem.write(0x0F00, &[0xAE, 0x46, 0x00, 0x04]).unwrap(); // SIGP start
    let pc = cpu0.psw;
    cpu0.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x0F, 0x00]);
    assert_eq!(cpu0.step(&mem), Step::Executed);
    cpu0.psw = pc;
    let _ = cpu1.step(&mem);
    for target in [1, 0] {
        cpu0.psw = pc;
        cpu0.gpr[6] = target;
        assert_eq!(cpu0.step(&mem), Step::Executed);
        assert_eq!((cpu0.psw.cc, cpu0.gpr[4]), (1, 0x200), "{target}");
    }
    // A CPU busy with an order (a restart not yet taken): X'11' gets
    // cc 2 like the other orders of its kind, a reset does not (p. 4-50);
    // without the facility X'11' is not assigned, busy or not.
    for (installed, order, cc, status) in [
        (true, 0x11, 2, 0xEEEE_EEEE),
        (true, 0x0C, 0, 0xEEEE_EEEE),
        (false, 0x11, 1, 0x02),
    ] {
        let restart_then = [0xAE, 0x46, 0x00, 0x06, 0xAE, 0x46, 0x00, order];
        let (mut cpu0, _, mem) = two_cpus(&restart_then, installed);
        mem.write(0x3000 + 212, &0x0000_5000u32.to_be_bytes())
            .unwrap();
        cpu0.gpr[4] = 0xEEEE_EEEE;
        assert_eq!(cpu0.step(&mem), Step::Executed);
        assert_eq!(cpu0.psw.cc, 0);
        assert_eq!(cpu0.step(&mem), Step::Executed);
        assert_eq!(
            (cpu0.psw.cc, cpu0.gpr[4]),
            (cc, status),
            "{installed} {order:02X}"
        );
    }
    // An odd R1 has the parameter: SIGP 5,6,X'11'.
    let (mut cpu0, _, mem) = two_cpus(&[0xAE, 0x56, 0x00, 0x11], true);
    mem.write(0x3000 + 212, &0x0000_5000u32.to_be_bytes())
        .unwrap();
    assert_eq!(cpu0.step(&mem), Step::Executed);
    assert_eq!(cpu0.psw.cc, 0);
    // Without the facility the order is not assigned: invalid order.
    let (mut cpu0, _, mem) = two_cpus(&STORE_EXTENDED, false);
    mem.write(0x3000 + 212, &0x0000_5000u32.to_be_bytes())
        .unwrap();
    assert_eq!(cpu0.step(&mem), Step::Executed);
    assert_eq!((cpu0.psw.cc, cpu0.gpr[4]), (1, 0x02));
    assert_eq!(mem.read_u32(0x5080).unwrap(), 0xEEEE_EEEE);
}

#[test]
fn the_snapshot_has_the_additional_registers_with_the_facility() {
    let (mut cpu, _) = machine();
    let s = cpu.snapshot();
    assert_eq!(s.fpr, [0, 2, 4, 6].map(before));
    assert_eq!(
        s.afp,
        Some([1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15].map(before))
    );
    cpu.facilities.remove(facility(FACILITY));
    assert_eq!(cpu.snapshot().afp, None);
}

#[test]
fn the_facility_is_optional_and_a_member_of_hercules_extension() {
    let f = S370_FACILITIES.iter().find(|f| f.id == FACILITY).unwrap();
    assert!(!Cpu::new().facilities.contains(f.index));
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
    // What it does not do is said.
    assert!(f.limits.contains("the extended status saves all sixteen"));
}
