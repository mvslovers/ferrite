//! z/Architecture's general-instructions-extension facility on an
//! S/370: the thirty-nine instructions that Hercules has in S/370 mode,
//! each as SA22-7832-12 defines it. Compare and branch, compare and
//! trap, storage operands at an address relative to the instruction,
//! PFD and PFDRL, MFY, MHY and MSFI, and immediate operands moved to,
//! compared with and added to storage.
//!
//! What the functions mean is tested in `ferrite_arch::general`; here
//! are the decoding, the operands, the condition codes, the exceptions,
//! the space of a relative operand, the displacement with and without
//! the long-displacement facility, EXECUTE, PER and the facility; and
//! the data-exception code, which a data exception has stored when the
//! facility is installed.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "general-instructions-extension";
const LONG: &str = "long-displacement";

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

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

/// The condition code in the program old PSW.
fn old_cc(mem: &MainStorage) -> u8 {
    (mem.read_u32(40).unwrap() >> 12 & 3) as u8
}

/// CRB, CLRB (RRS): R1, R2, the branch address D4(B4), the mask.
fn rrs(op: u8, r1: u8, r2: u8, m3: u8, b4: u8, d4: u16) -> [u8; 6] {
    [
        0xEC,
        r1 << 4 | r2,
        b4 << 4 | (d4 >> 8) as u8,
        d4 as u8,
        m3 << 4,
        op,
    ]
}

/// CRJ, CLRJ (RIE-b): R1, R2, the relative address I4, the mask.
fn rie_b(op: u8, r1: u8, r2: u8, m3: u8, i4: i16) -> [u8; 6] {
    let i = i4.to_be_bytes();
    [0xEC, r1 << 4 | r2, i[0], i[1], m3 << 4, op]
}

/// CIB, CLIB (RIS): R1, the mask, the branch address D4(B4), I2.
fn ris(op: u8, r1: u8, i2: u8, m3: u8, b4: u8, d4: u16) -> [u8; 6] {
    [
        0xEC,
        r1 << 4 | m3,
        b4 << 4 | (d4 >> 8) as u8,
        d4 as u8,
        i2,
        op,
    ]
}

/// CIJ, CLIJ (RIE-c): R1, the mask, the relative address I4, I2.
fn rie_c(op: u8, r1: u8, i2: u8, m3: u8, i4: i16) -> [u8; 6] {
    let i = i4.to_be_bytes();
    [0xEC, r1 << 4 | m3, i[0], i[1], i2, op]
}

/// CIT, CLFIT (RIE-a): R1, I2 of 16 bits, the mask.
fn rie_a(op: u8, r1: u8, i2: u16, m3: u8) -> [u8; 6] {
    [0xEC, r1 << 4, (i2 >> 8) as u8, i2 as u8, m3 << 4, op]
}

/// CRT, CLRT (RRF): the mask, R1, R2.
fn rrf(op: u8, r1: u8, r2: u8, m3: u8) -> [u8; 4] {
    [0xB9, op, m3 << 4, r1 << 4 | r2]
}

/// An instruction of X'C4', X'C6' or X'C2': R1, the operation code's
/// last four bits, I2 of 32 bits.
fn ril(first: u8, ext: u8, r1: u8, i2: i32) -> [u8; 6] {
    let i = i2.to_be_bytes();
    [first, r1 << 4 | ext, i[0], i[1], i[2], i[3]]
}

/// An instruction of X'E5' (SIL): D1(B1), I2 of 16 bits.
fn sil(op: u8, b1: u8, d1: u16, i2: u16) -> [u8; 6] {
    [
        0xE5,
        op,
        b1 << 4 | (d1 >> 8) as u8,
        d1 as u8,
        (i2 >> 8) as u8,
        i2 as u8,
    ]
}

/// An instruction of X'EB' (SIY): I2, B1, the displacement's low 12
/// bits and its high 8.
fn siy(op: u8, i2: u8, b1: u8, dl: u16, dh: u8) -> [u8; 6] {
    [0xEB, i2, b1 << 4 | (dl >> 8) as u8, dl as u8, dh, op]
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

/// Whether the mask selects the result of a comparison: 0 equal (bit 0),
/// 1 low (bit 1), 2 high (bit 2). Bit 3 selects nothing.
fn selected(m3: u8, result: u8) -> bool {
    m3 & (8 >> result) & 0xE != 0
}

/// First operands, second operands, and the results of the signed and
/// of the logical comparison.
const PAIRS: [(u32, u32, u8, u8); 5] = [
    (0x1234_5678, 0x1234_5678, 0, 0),
    (0x8000_0000, 0x1234_5678, 1, 2),
    (0x1234_5678, 0x8000_0000, 2, 1),
    (0x0000_0005, 0x0000_0007, 1, 1),
    (0xFFFF_FFFF, 0xFFFF_FFFE, 2, 2),
];

#[test]
fn compare_and_branch_with_two_registers() {
    // CRB and CRJ compare signed numbers, CLRB and CLRJ unsigned ones;
    // every mask. The branch goes to X'80'(15) = X'3080' or to the
    // instruction and X'40' halfwords = X'1080'; the condition code
    // stays at 3.
    for (op, logical, relative) in [
        (0xF6, false, false),
        (0xF7, true, false),
        (0x76, false, true),
        (0x77, true, true),
    ] {
        for (first, second, signed, unsigned) in PAIRS {
            for m3 in 0..16u8 {
                let text = if relative {
                    rie_b(op, 1, 2, m3, 0x40)
                } else {
                    rrs(op, 1, 2, m3, 15, 0x080)
                };
                let (cpu, _, step) = exec(&text, |cpu, _| {
                    cpu.gpr[1] = first;
                    cpu.gpr[2] = second;
                    cpu.gpr[15] = 0x3000;
                });
                let result = if logical { unsigned } else { signed };
                let target = if relative { 0x1080 } else { 0x3080 };
                let next = if selected(m3, result) { target } else { 0x1006 };
                let what = format!("EC{op:02X} {first:08X} {second:08X} M3 {m3:X}");
                assert_eq!(step, Step::Executed, "{what}");
                assert_eq!((cpu.psw.address, cpu.psw.cc), (next, 3), "{what}");
                assert_eq!((cpu.gpr[1], cpu.gpr[2]), (first, second), "{what}");
            }
        }
    }
}

#[test]
fn compare_and_branch_with_an_immediate_byte() {
    // CIB and CIJ: the byte is a signed number; CLIB and CLIJ: an
    // unsigned one. R1, I2, and the two results.
    let cases: [(u32, u8, u8, u8); 6] = [
        (0x0000_0078, 0x78, 0, 0),
        (0x1234_5678, 0x78, 2, 2),
        (0xFFFF_FFFF, 0xFF, 0, 2),
        (0x0000_00FF, 0xFF, 2, 0),
        (0x8000_0000, 0xFF, 1, 2),
        (0x0000_0005, 0x80, 2, 1),
    ];
    for (op, logical, relative) in [
        (0xFE, false, false),
        (0xFF, true, false),
        (0x7E, false, true),
        (0x7F, true, true),
    ] {
        for (first, i2, signed, unsigned) in cases {
            for m3 in 0..16u8 {
                let text = if relative {
                    rie_c(op, 1, i2, m3, 0x40)
                } else {
                    ris(op, 1, i2, m3, 15, 0x080)
                };
                let (cpu, _, step) = exec(&text, |cpu, _| {
                    cpu.gpr[1] = first;
                    cpu.gpr[15] = 0x3000;
                });
                let result = if logical { unsigned } else { signed };
                let target = if relative { 0x1080 } else { 0x3080 };
                let next = if selected(m3, result) { target } else { 0x1006 };
                let what = format!("EC{op:02X} {first:08X} {i2:02X} M3 {m3:X}");
                assert_eq!(step, Step::Executed, "{what}");
                assert_eq!((cpu.psw.address, cpu.psw.cc), (next, 3), "{what}");
                assert_eq!(cpu.gpr[1], first, "{what}");
            }
        }
    }
}

#[test]
fn where_a_compare_and_branch_goes() {
    // A relative address counts halfwords from the instruction, back
    // too, and wraps in 24 bits.
    for (i4, target) in [
        (-0x80i16, 0x0F00u32),
        (0, 0x1000),
        (-0x800, 0x0000),
        (-0x801, 0xFF_FFFE),
    ] {
        let (cpu, _, step) = exec(&rie_b(0x76, 1, 1, 8, i4), |_, _| {});
        assert_eq!((step, cpu.psw.address), (Step::Executed, target), "{i4}");
    }
    // D4(B4): without a base the displacement alone, whatever register 0
    // holds; the address has 24 bits.
    let (cpu, _, step) = exec(&rrs(0xF6, 1, 1, 8, 0, 0x080), |cpu, _| cpu.gpr[0] = 0x4000);
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x0080));
    let (cpu, _, step) = exec(&ris(0xFE, 1, 0, 8, 15, 0xFFE), |cpu, _| {
        cpu.gpr[15] = 0xFF00_3000;
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x3FFE));
    // An odd address is a specification exception of the instruction
    // fetched there, as after any branch.
    let (mut cpu, mem, step) = exec(&rrs(0xF7, 1, 1, 8, 15, 0x081), |cpu, _| {
        cpu.gpr[15] = 0x3000;
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x3081));
    assert_eq!(cpu.step(&mem), Step::FetchException(P::Specification));
}

#[test]
fn compare_and_trap() {
    // CRT and CLRT with two registers; every mask. A trap is a data
    // exception that completes: the old PSW has the next instruction's
    // address and the condition code as it was.
    for (op, logical) in [(0x72, false), (0x73, true)] {
        for (first, second, signed, unsigned) in PAIRS {
            for m3 in 0..16u8 {
                let (cpu, mem, step) = exec(&rrf(op, 1, 2, m3), |cpu, _| {
                    cpu.gpr[1] = first;
                    cpu.gpr[2] = second;
                });
                let result = if logical { unsigned } else { signed };
                let what = format!("B9{op:02X} {first:08X} {second:08X} M3 {m3:X}");
                if selected(m3, result) {
                    assert_eq!(step, Step::ProgramInterruption(P::Data), "{what}");
                    assert_eq!(interruption(&mem), 4 << 16 | 7, "{what}");
                    assert_eq!(mem.read_u32(44).unwrap(), 0x1004, "{what}");
                    assert_eq!(old_cc(&mem), 3, "{what}");
                } else {
                    assert_eq!(step, Step::Executed, "{what}");
                    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1004, 3), "{what}");
                }
                assert_eq!((cpu.gpr[1], cpu.gpr[2]), (first, second), "{what}");
            }
        }
    }
    // CIT: an immediate operand of 16 bits with its sign; CLFIT: with
    // zeros on its left. R1, I2, and the two results.
    let cases: [(u32, u16, u8, u8); 5] = [
        (0x0000_5678, 0x5678, 0, 0),
        (0xFFFF_FFFF, 0xFFFF, 0, 2),
        (0x0000_FFFF, 0xFFFF, 2, 0),
        (0x8000_0000, 0xFFFF, 1, 2),
        (0x0000_0005, 0x8000, 2, 1),
    ];
    for (op, logical) in [(0x72, false), (0x73, true)] {
        for (first, i2, signed, unsigned) in cases {
            for m3 in 0..16u8 {
                let (cpu, mem, step) = exec(&rie_a(op, 1, i2, m3), |cpu, _| cpu.gpr[1] = first);
                let result = if logical { unsigned } else { signed };
                let what = format!("EC{op:02X} {first:08X} {i2:04X} M3 {m3:X}");
                if selected(m3, result) {
                    assert_eq!(step, Step::ProgramInterruption(P::Data), "{what}");
                    assert_eq!(interruption(&mem), 6 << 16 | 7, "{what}");
                    assert_eq!(mem.read_u32(44).unwrap(), 0x1006, "{what}");
                } else {
                    assert_eq!(step, Step::Executed, "{what}");
                    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 3), "{what}");
                }
                assert_eq!(cpu.gpr[1], first, "{what}");
            }
        }
    }
}

#[test]
fn loads_and_stores_relative_to_the_instruction() {
    // The operand is at X'1000' and I2 halfwords: X'3000' here.
    let data = [0x91, 0xA2, 0xB3, 0xC4];
    for (ext, result) in [
        (0xD, 0x91A2_B3C4u32),
        (0x5, 0xFFFF_91A2),
        (0x2, 0x0000_91A2),
    ] {
        let (cpu, _, step) = exec(&ril(0xC4, ext, 1, 0x1000), |cpu, mem| {
            mem.write(0x3000, &data).unwrap();
            cpu.gpr[1] = 0x1234_5678;
        });
        assert_eq!(step, Step::Executed, "C4x{ext:X}");
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (result, 3), "C4x{ext:X}");
        assert_eq!(cpu.psw.address, 0x1006);
    }
    // STRL stores the register, STHRL its right half.
    for (ext, stored) in [
        (0xF, [0x12, 0x34, 0x56, 0x78]),
        (0x7, [0x56, 0x78, 0xEE, 0xEE]),
    ] {
        let (cpu, mem, step) = exec(&ril(0xC4, ext, 1, 0x1000), |cpu, mem| {
            mem.write(0x3000, &[0xEE; 4]).unwrap();
            cpu.gpr[1] = 0x1234_5678;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 3), "C4x{ext:X}");
        let mut b = [0u8; 4];
        mem.read(0x3000, &mut b).unwrap();
        assert_eq!(b, stored, "C4x{ext:X}");
    }
    // Back from the instruction, and around the end of storage's
    // addresses: X'1000' - 2 * X'800' is location 0, one halfword more
    // is X'FFFFFE', which is not there.
    let (cpu, _, step) = exec(&ril(0xC4, 0x5, 1, -0x800), |_, mem| {
        mem.write(0, &[0x7F, 0x01]).unwrap();
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0000_7F01));
    let (cpu, mem, step) = exec(&ril(0xC4, 0x5, 1, -0x801), |cpu, _| cpu.gpr[1] = 5);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((interruption(&mem), cpu.gpr[1]), (6 << 16 | 5, 5));
}

#[test]
fn comparisons_relative_to_the_instruction() {
    // CRL and CHRL compare signed numbers, CLRL and CLHRL unsigned ones,
    // the halfword with zeros on its left. R1, the storage, the result.
    let cases: [(u8, u32, [u8; 4], u8); 12] = [
        (0xD, 0x1234_5678, [0x12, 0x34, 0x56, 0x78], 0),
        (0xD, 0x8000_0000, [0x00, 0x00, 0x00, 0x01], 1),
        (0xD, 0x0000_0001, [0xFF, 0xFF, 0xFF, 0xFF], 2),
        (0xF, 0x1234_5678, [0x12, 0x34, 0x56, 0x78], 0),
        (0xF, 0x8000_0000, [0x00, 0x00, 0x00, 0x01], 2),
        (0xF, 0x0000_0001, [0xFF, 0xFF, 0xFF, 0xFF], 1),
        (0x5, 0xFFFF_8000, [0x80, 0x00, 0xEE, 0xEE], 0),
        (0x5, 0x0000_0001, [0xFF, 0xFF, 0xEE, 0xEE], 2),
        (0x5, 0x8000_0000, [0x00, 0x01, 0xEE, 0xEE], 1),
        (0x7, 0x0000_8000, [0x80, 0x00, 0xEE, 0xEE], 0),
        (0x7, 0x0000_0001, [0xFF, 0xFF, 0xEE, 0xEE], 1),
        (0x7, 0x8000_0000, [0x00, 0x01, 0xEE, 0xEE], 2),
    ];
    for (ext, first, storage, cc) in cases {
        let (cpu, _, step) = exec(&ril(0xC6, ext, 1, 0x1000), |cpu, mem| {
            mem.write(0x3000, &storage).unwrap();
            cpu.gpr[1] = first;
        });
        let what = format!("C6x{ext:X} {first:08X} {storage:02X?}");
        assert_eq!(step, Step::Executed, "{what}");
        assert_eq!((cpu.psw.cc, cpu.gpr[1]), (cc, first), "{what}");
    }
}

#[test]
fn a_fullword_relative_to_the_instruction_is_on_a_word_boundary() {
    // An odd number of halfwords from X'1000' is no word boundary: a
    // specification exception for LRL, STRL, CRL and CLRL, before the
    // operand is looked at; the halfword instructions have none.
    for (first, ext) in [(0xC4, 0xD), (0xC4, 0xF), (0xC6, 0xD), (0xC6, 0xF)] {
        for i2 in [0x1001, -0x7FFF] {
            let (cpu, mem, step) = exec(&ril(first, ext, 1, i2), |cpu, mem| {
                mem.write(0x3000, &[0xEE; 8]).unwrap();
                cpu.gpr[1] = 5;
            });
            let what = format!("{first:02X}x{ext:X} {i2}");
            assert_eq!(step, Step::ProgramInterruption(P::Specification), "{what}");
            assert_eq!(interruption(&mem), 6 << 16 | 6, "{what}");
            assert_eq!((cpu.gpr[1], old_cc(&mem)), (5, 3), "{what}");
            assert_eq!(mem.read_u32(0x3000).unwrap(), 0xEEEE_EEEE, "{what}");
        }
    }
    for (first, ext) in [
        (0xC4, 0x5),
        (0xC4, 0x2),
        (0xC4, 0x7),
        (0xC6, 0x5),
        (0xC6, 0x7),
    ] {
        let (_, _, step) = exec(&ril(first, ext, 1, 0x1001), |_, _| {});
        assert_eq!(step, Step::Executed, "{first:02X}x{ext:X}");
    }
}

#[test]
fn prefetch_data_does_nothing() {
    // PFD and PFDRL with every code, also of storage that is not there
    // and at an address that is no word boundary: no exception, no
    // change.
    for m1 in 0..16u8 {
        for text in [
            rxy(0x36, m1, 2, 3, 0x123, 0),
            rxy(0x36, m1, 15, 15, 0xFFF, 0x7F),
            ril(0xC6, 0x2, m1, 0x1001),
            ril(0xC6, 0x2, m1, 0x0040_0000),
        ] {
            let (cpu, _, step) = exec(&text, |cpu, _| {
                cpu.gpr[2] = 0x1000;
                cpu.gpr[3] = 0x2000;
                cpu.gpr[15] = 0x00FF_F000;
            });
            assert_eq!(step, Step::Executed, "{text:02X?}");
            assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 3), "{text:02X?}");
        }
    }
}

#[test]
fn the_multiplications() {
    // MSFI: the rightmost 32 bits of the product; the condition code
    // stays, and there is no overflow.
    for (first, i2, product) in [
        (0x1234_5678u32, 0x0001_0001i32, 0x68AC_5678u32),
        (7, -3, 0xFFFF_FFEB),
        (0x8000_0000, 2, 0),
        (0xFFFF_FFFF, -1, 1),
    ] {
        let (cpu, _, step) = exec(&ril(0xC2, 0x1, 6, i2), |cpu, _| {
            cpu.gpr[6] = first;
            cpu.psw.program_mask = 0x8;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[6], cpu.psw.cc), (product, 3), "{first:08X} {i2}");
    }
    // MFY is M: the product of 64 bits of R1+1 and the word in the pair.
    let (cpu, _, step) = exec(&rxy(0x5C, 4, 2, 3, 0x123, 0), |cpu, mem| {
        mem.write(0x3123, &0x9191_9191u32.to_be_bytes()).unwrap();
        cpu.gpr[2] = 0x1000;
        cpu.gpr[3] = 0x2000;
        cpu.gpr[4] = 0x1234_5678;
        cpu.gpr[5] = 0x0000_0010;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0xFFFF_FFF9, 0x1919_1910));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (3, 0x1006));
    // An odd R1 is a specification exception, before the operand.
    let (cpu, mem, step) = exec(&rxy(0x5C, 5, 0, 0, 0xFFC, 0xFF), |cpu, _| cpu.gpr[5] = 9);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!((interruption(&mem), cpu.gpr[5]), (6 << 16 | 6, 9));
    // MHY is MH: the halfword with its sign, the rightmost 32 bits.
    let (cpu, _, step) = exec(&rxy(0x7C, 1, 2, 3, 0x123, 0), |cpu, mem| {
        mem.write(0x3123, &[0xFF, 0xFE]).unwrap();
        cpu.gpr[1] = 0x0001_0003;
        cpu.gpr[2] = 0x1000;
        cpu.gpr[3] = 0x2000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xFFFD_FFFA));
    assert_eq!(cpu.psw.cc, 3);
}

#[test]
fn an_immediate_halfword_moved_to_storage() {
    // MVHHI, MVHI, MVGHI: two, four and eight bytes at X'123'(3), which
    // is on no boundary, the operand extended with its sign.
    for (op, i2, stored) in [
        (0x44, 0x8001u16, vec![0x80, 0x01]),
        (0x4C, 0x8001, vec![0xFF, 0xFF, 0x80, 0x01]),
        (0x4C, 0x7FFE, vec![0x00, 0x00, 0x7F, 0xFE]),
        (
            0x48,
            0x8001,
            vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x80, 0x01],
        ),
        (0x48, 0x0002, vec![0, 0, 0, 0, 0, 0, 0x00, 0x02]),
    ] {
        let (cpu, mem, step) = exec(&sil(op, 3, 0x123, i2), |cpu, mem| {
            mem.write(0x3120, &[0xEE; 16]).unwrap();
            cpu.gpr[3] = 0x3000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 3), "E5{op:02X}");
        let mut b = [0u8; 16];
        mem.read(0x3120, &mut b).unwrap();
        let mut expected = [0xEEu8; 16];
        expected[3..3 + stored.len()].copy_from_slice(&stored);
        assert_eq!(b, expected, "E5{op:02X} {i2:04X}");
    }
    // Without a base the displacement alone; storage that is protected
    // is not changed.
    let (_, mem, step) = exec(&sil(0x4C, 0, 0x800, 0x0102), |cpu, _| cpu.gpr[0] = 0x4000);
    assert_eq!(
        (step, mem.read_u32(0x800).unwrap()),
        (Step::Executed, 0x0000_0102)
    );
    let (_, mem, step) = exec(&sil(0x48, 3, 0xFFC, 0x0102), |cpu, _| cpu.gpr[3] = 0xF000);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(mem.read_u32(0xFFFC).unwrap(), 0);
}

#[test]
fn an_immediate_halfword_compared_with_storage() {
    // The operation code, the storage at X'123'(3), I2, the result.
    // CHHSI, CHSI, CGHSI: signed; CLHHSI, CLFHSI, CLGHSI: unsigned, the
    // operand with zeros on its left.
    let neg = [0xFFu8; 8];
    let one = [0, 0, 0, 0, 0, 0, 0, 1];
    let cases: [(u8, [u8; 8], u16, u8); 18] = [
        (
            0x54,
            [0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0x8000,
            0,
        ),
        (
            0x54,
            [0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0x0001,
            1,
        ),
        (
            0x54,
            [0x00, 0x01, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0xFFFF,
            2,
        ),
        (
            0x55,
            [0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0x8000,
            0,
        ),
        (
            0x55,
            [0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0x0001,
            2,
        ),
        (
            0x55,
            [0x00, 0x01, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
            0xFFFF,
            1,
        ),
        (
            0x5C,
            [0xFF, 0xFF, 0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE],
            0x8000,
            0,
        ),
        (
            0x5C,
            [0xFF, 0xFF, 0xFF, 0xFF, 0xEE, 0xEE, 0xEE, 0xEE],
            0x0001,
            1,
        ),
        (
            0x5C,
            [0x00, 0x00, 0x00, 0x01, 0xEE, 0xEE, 0xEE, 0xEE],
            0xFFFF,
            2,
        ),
        (
            0x5D,
            [0x00, 0x00, 0x80, 0x00, 0xEE, 0xEE, 0xEE, 0xEE],
            0x8000,
            0,
        ),
        (
            0x5D,
            [0xFF, 0xFF, 0xFF, 0xFF, 0xEE, 0xEE, 0xEE, 0xEE],
            0x0001,
            2,
        ),
        (
            0x5D,
            [0x00, 0x00, 0x00, 0x01, 0xEE, 0xEE, 0xEE, 0xEE],
            0xFFFF,
            1,
        ),
        (0x58, neg, 0xFFFF, 0),
        (0x58, neg, 0x0001, 1),
        (0x58, one, 0xFFFF, 2),
        (0x59, [0, 0, 0, 0, 0, 0, 0xFF, 0xFF], 0xFFFF, 0),
        (0x59, neg, 0x0001, 2),
        (0x59, one, 0xFFFF, 1),
    ];
    for (op, storage, i2, cc) in cases {
        let (cpu, mem, step) = exec(&sil(op, 3, 0x123, i2), |cpu, mem| {
            mem.write(0x3123, &storage).unwrap();
            cpu.gpr[3] = 0x3000;
        });
        let what = format!("E5{op:02X} {storage:02X?} {i2:04X}");
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc), "{what}");
        let mut b = [0u8; 8];
        mem.read(0x3123, &mut b).unwrap();
        assert_eq!(b, storage, "{what}");
    }
    // The first eight bytes of CGHSI count, to the left end.
    let (cpu, _, step) = exec(&sil(0x58, 3, 0x123, 0x0001), |cpu, mem| {
        mem.write(0x3123, &[0x80, 0, 0, 0, 0, 0, 0, 0x02]).unwrap();
        cpu.gpr[3] = 0x3000;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
}

#[test]
fn an_immediate_byte_added_to_storage() {
    // The operation code, the storage at X'123'(3) before, I2, the
    // storage after, the condition code. ASI and AGSI: signed sums;
    // ALSI and ALGSI: unsigned ones, with the carry.
    let cases: [(u8, u64, u8, u64, u8); 18] = [
        (0x6A, 0x9191_9191, 0x05, 0x9191_9196, 1),
        (0x6A, 0x0000_0001, 0xFF, 0x0000_0000, 0),
        (0x6A, 0x0000_0001, 0x7F, 0x0000_0080, 2),
        (0x6A, 0x7FFF_FFFF, 0x01, 0x8000_0000, 3),
        (0x6A, 0x8000_0000, 0xFF, 0x7FFF_FFFF, 3),
        (0x6E, 0x9191_9191, 0x05, 0x9191_9196, 1),
        (0x6E, 0x9191_9191, 0xFF, 0x9191_9190, 3),
        (0x6E, 0x0000_0001, 0xFF, 0x0000_0000, 2),
        (0x6E, 0x0000_0000, 0xFF, 0xFFFF_FFFF, 1),
        (0x6E, 0x0000_0000, 0x00, 0x0000_0000, 0),
        (0x6E, 0x7FFF_FFFF, 0x01, 0x8000_0000, 1),
        (0x7A, 0x9191_9191_9191_9191, 0x05, 0x9191_9191_9191_9196, 1),
        (0x7A, 0x7FFF_FFFF_FFFF_FFFF, 0x01, 0x8000_0000_0000_0000, 3),
        (0x7A, 0x0000_0000_FFFF_FFFF, 0x01, 0x0000_0001_0000_0000, 2),
        (0x7A, 0x0000_0001_0000_0000, 0xFF, 0x0000_0000_FFFF_FFFF, 2),
        (0x7A, 0x8000_0000_0000_0000, 0x80, 0x7FFF_FFFF_FFFF_FF80, 3),
        (0x7E, 0x9191_9191_9191_9191, 0xFF, 0x9191_9191_9191_9190, 3),
        (0x7E, 0xFFFF_FFFF_FFFF_FFFF, 0x01, 0x0000_0000_0000_0000, 2),
    ];
    for (op, before, i2, after, cc) in cases {
        let long = op & 0x10 != 0;
        let (cpu, mem, step) = exec(&siy(op, i2, 3, 0x123, 0), |cpu, mem| {
            mem.write(0x3120, &[0xEE; 16]).unwrap();
            if long {
                mem.write(0x3123, &before.to_be_bytes()).unwrap();
            } else {
                mem.write(0x3123, &(before as u32).to_be_bytes()).unwrap();
            }
            cpu.gpr[3] = 0x3000;
        });
        let what = format!("EB{op:02X} {before:X} {i2:02X}");
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc), "{what}");
        let mut b = [0u8; 16];
        mem.read(0x3120, &mut b).unwrap();
        let mut expected = [0xEEu8; 16];
        if long {
            expected[3..11].copy_from_slice(&after.to_be_bytes());
        } else {
            expected[3..7].copy_from_slice(&(after as u32).to_be_bytes());
        }
        assert_eq!(b, expected, "{what}");
    }
    // With the fixed-point-overflow mask an overflow of ASI and of AGSI
    // interrupts, after the sum is stored; the old PSW has condition
    // code 3. The logical sums never interrupt.
    for (op, width) in [(0x6A, 4usize), (0x7A, 8)] {
        let (_, mem, step) = exec(&siy(op, 0x01, 3, 0x123, 0), |cpu, mem| {
            mem.write(0x3123, &[0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
                .unwrap();
            cpu.gpr[3] = 0x3000;
            cpu.psw.program_mask = 0x8;
            cpu.psw.cc = 0;
        });
        assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
        assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 8, 3));
        let mut b = [0u8; 8];
        mem.read(0x3123, &mut b).unwrap();
        let mut expected = [0xFFu8; 8];
        expected[0] = 0x7F;
        expected[..width].fill(0);
        expected[0] = 0x80;
        assert_eq!(b, expected, "EB{op:02X}");
    }
    for op in [0x6E, 0x7E] {
        let (_, _, step) = exec(&siy(op, 0x01, 3, 0x123, 0), |cpu, mem| {
            mem.write(0x3123, &[0xFF; 8]).unwrap();
            cpu.gpr[3] = 0x3000;
            cpu.psw.program_mask = 0x8;
        });
        assert_eq!(step, Step::Executed, "EB{op:02X}");
    }
    // Storage that is not there: nothing is changed.
    let (cpu, mem, step) = exec(&siy(0x7A, 0x01, 3, 0xFFC, 0), |cpu, _| cpu.gpr[3] = 0xF000);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((mem.read_u32(0xFFFC).unwrap(), old_cc(&mem)), (0, 3));
    assert_eq!(cpu.gpr[3], 0xF000);
}

#[test]
fn an_operand_that_is_updated_is_checked_for_the_store_first() {
    // 4K pages in segments of 64K, DAT on. Page X'3000' has a frame
    // beyond the storage, or is invalid; with its segment protected as
    // well, the exception is the one that a store has first: the
    // protection before the addressing exception for the frame, and
    // the page-translation exception before the protection (model
    // choices under GA22-7000-10, "Priority of Access Exceptions",
    // p. 6-34). The operand of ASI, ALSI, AGSI and ALGSI is one that
    // is updated, and the fetch does not come first with its own
    // exception (SA22-7832-12, Figure 6-9: "a store-type or
    // update-type reference").
    let dat = |protected: bool, entry: u16| {
        move |cpu: &mut Cpu, mem: &MainStorage| {
            let ste = 0xF000_8100u32 | if protected { 0x4 } else { 0 };
            mem.write(0x8000, &ste.to_be_bytes()).unwrap();
            let pt: Vec<u8> = (0..16u16)
                .flat_map(|p| (p << 4 | if p == 3 { entry } else { 0 }).to_be_bytes())
                .collect();
            mem.write(0x8100, &pt).unwrap();
            cpu.cr[0] = 0x0080_0000;
            cpu.cr[1] = 0x0000_8000;
            cpu.psw = Psw::from_bytes([0x04, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[3] = 0x3000;
        }
    };
    for op in [0x6A, 0x6E, 0x7A, 0x7E] {
        let text = siy(op, 0x01, 3, 0x123, 0);
        let (_, mem, step) = exec(&text, dat(true, 0x0002));
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(interruption(&mem), 6 << 16 | 4, "{op:02X}");
        let (_, _, step) = exec(&text, dat(false, 0x0002));
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
        for protected in [true, false] {
            let (_, _, step) = exec(&text, dat(protected, 0x0008));
            assert_eq!(
                step,
                Step::ProgramInterruption(P::PageTranslation),
                "{op:02X}"
            );
        }
    }
    // What a number orders in the figure is the manual's: a segment
    // that is invalid is a segment-translation exception, protected or
    // not (B.4 before B.6.A), for a store, for an update of one byte
    // and for these. The operand is in segment 1.
    let st = [0x50, 0x10, 0x31, 0x23, 0, 0];
    let ni = [0x94, 0xFF, 0x31, 0x23, 0, 0];
    let sums = [siy(0x6A, 0x01, 3, 0x123, 0), siy(0x7E, 0x01, 3, 0x123, 0)];
    for text in [st, ni, sums[0], sums[1]] {
        for protected in [0x4, 0x0] {
            let (_, mem, step) = exec(&text, |cpu, mem| {
                dat(false, 0)(cpu, mem);
                let ste = 0xF000_8101u32 | protected;
                mem.write(0x8004, &ste.to_be_bytes()).unwrap();
                cpu.gpr[3] = 0x0001_3000;
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::SegmentTranslation),
                "{text:02X?}"
            );
            assert_eq!(mem.read_u32(144).unwrap() & 0x00FF_F000, 0x0001_3000);
        }
    }
    // An operand over two segments: the whole of it is checked for
    // the store before any of it is fetched. The second segment is
    // protected, and its first page has a frame beyond the storage.
    for op in [0x6A, 0x7A] {
        let (_, mem, step) = exec(&siy(op, 0x01, 3, 0xFFE, 0), |cpu, mem| {
            dat(false, 0)(cpu, mem);
            mem.write(0x8004, &0xF000_8204u32.to_be_bytes()).unwrap();
            mem.write(0x8200, &[0x00, 0x02]).unwrap();
            cpu.gpr[3] = 0xF000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(mem.read_u16(0xFFFE).unwrap(), 0, "{op:02X}");
    }
    // An operand over two pages, the second protected against the
    // store by its key: nothing of the first is stored.
    for (op, length) in [(0x6A, 4), (0x7A, 8)] {
        let (_, mem, step) = exec(&siy(op, 0x01, 3, 0xFFE, 0), |cpu, mem| {
            cpu.gpr[3] = 0x3000;
            cpu.psw.key = 2;
            mem.set_key(0x4000, ferrite_mem::StorageKey::from_byte(0x10))
                .unwrap();
            mem.write(0x3FFE, &[0xFF; 8]).unwrap();
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        let mut bytes = [0u8; 8];
        mem.read(0x3FFE, &mut bytes).unwrap();
        assert_eq!(bytes, [0xFF; 8], "{op:02X} of {length} bytes");
    }
}

#[test]
fn the_displacement_goes_by_the_long_displacement_facility() {
    // Bits 32-39 hold X'FF'. With the long-displacement facility the
    // displacement is -16; without it the bits are ignored, and it is
    // X'FF0' (SA22-7832-12, p. 5-11). MFY, MHY and ASI.
    for long in [true, false] {
        let at: u64 = if long { 0x2FF0 } else { 0x3FF0 };
        let other: u64 = if long { 0x3FF0 } else { 0x2FF0 };
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            mem.write(at, &[0x00, 0x03, 0x00, 0x00]).unwrap();
            mem.write(other, &[0x00, 0x05, 0x00, 0x00]).unwrap();
            cpu.gpr[3] = 0x3000;
            cpu.gpr[5] = 2;
            if !long {
                cpu.facilities.remove(facility(LONG));
            }
        };
        let (cpu, _, step) = exec(&rxy(0x5C, 4, 0, 3, 0xFF0, 0xFF), setup);
        assert_eq!((step, cpu.gpr[5]), (Step::Executed, 0x0006_0000), "{long}");
        let (cpu, _, step) = exec(&rxy(0x7C, 5, 0, 3, 0xFF0, 0xFF), setup);
        assert_eq!((step, cpu.gpr[5]), (Step::Executed, 6), "{long}");
        let (_, mem, step) = exec(&siy(0x6A, 0x01, 3, 0xFF0, 0xFF), setup);
        assert_eq!(step, Step::Executed, "{long}");
        assert_eq!(mem.read_u32(at).unwrap(), 0x0003_0001, "{long}");
        assert_eq!(mem.read_u32(other).unwrap(), 0x0005_0000, "{long}");
    }
}

/// Translation tables for two spaces, pages of 4K bytes and segments of
/// AP X'300'(1),X'308'(1) on bytes of zeros: no sign, a data exception.
const AP_WITHOUT_A_SIGN: [u8; 6] = [0xFA, 0x00, 0x03, 0x00, 0x03, 0x08];

/// A PSW of the BC mode at X'1000' with condition code 3.
const BC_MODE: [u8; 8] = [0x00, 0x00, 0x00, 0x00, 0x30, 0x00, 0x10, 0x00];

#[test]
fn a_trap_stores_its_data_exception_code() {
    // "A data-exception code (DXC) is stored at location 147, and zeros
    // are stored at locations 144-146" (SA22-7832-12, p. 6-17); the
    // code of a compare-and-trap instruction is X'FF' (Figure 6-2).
    let marked = |_: &mut Cpu, mem: &MainStorage| mem.write(144, &[0xAA; 4]).unwrap();
    for text in [rrf(0x72, 1, 1, 8).to_vec(), rie_a(0x73, 1, 0, 8).to_vec()] {
        let (_, mem, step) = exec(&text, marked);
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(mem.read_u32(144).unwrap(), 0x0000_00FF, "{text:02X?}");
        // No trap: nothing is stored.
        let mut none = text.clone();
        if none[0] == 0xB9 {
            none[2] = 0x60;
        } else {
            none[4] = 0x60;
        }
        let (_, mem, step) = exec(&none, marked);
        assert_eq!(step, Step::Executed, "{none:02X?}");
        assert_eq!(mem.read_u32(144).unwrap(), 0xAAAA_AAAA, "{none:02X?}");
        // In the BC mode nothing is stored at locations 144-147
        // (GA22-7000-10, p. 3-43); the code 0007 is in the old PSW.
        let (_, mem, step) = exec(&text, |cpu, mem| {
            marked(cpu, mem);
            cpu.psw = Psw::from_bytes(BC_MODE);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(mem.read_u32(144).unwrap(), 0xAAAA_AAAA, "{text:02X?}");
        assert_eq!(mem.read_u32(40).unwrap() & 0xFFFF, 0x0007, "{text:02X?}");
    }
}

#[test]
fn with_the_facility_every_data_exception_stores_a_code() {
    let marked = |_: &mut Cpu, mem: &MainStorage| mem.write(144, &[0xAA; 4]).unwrap();
    // A decimal operand without a sign: the code is zero.
    let (_, mem, step) = exec(&AP_WITHOUT_A_SIGN, marked);
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), 0);
    // Not in the BC mode.
    let (_, mem, step) = exec(&AP_WITHOUT_A_SIGN, |cpu, mem| {
        marked(cpu, mem);
        cpu.psw = Psw::from_bytes(BC_MODE);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), 0xAAAA_AAAA);
    // Without the facility S/370 stores nothing for a data exception
    // (GA22-7000-10, pp. 3-43 and 6-18).
    let (_, mem, step) = exec(&AP_WITHOUT_A_SIGN, |cpu, mem| {
        marked(cpu, mem);
        cpu.facilities = S370_STANDARD_FACILITIES;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), 0xAAAA_AAAA);
    // Another program interruption stores no code: LRL off its word
    // boundary, a specification exception.
    let (_, mem, step) = exec(&ril(0xC4, 0xD, 1, 0x1001), marked);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(mem.read_u32(144).unwrap(), 0xAAAA_AAAA);
}

#[test]
fn a_trap_s_code_does_not_stay_for_the_next_data_exception() {
    let (mut cpu, mem, step) = exec(&rrf(0x72, 1, 1, 8), |_, mem| {
        mem.write(0x1004, &AP_WITHOUT_A_SIGN).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(mem.read_u32(144).unwrap(), 0x0000_00FF);
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x04]);
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(interruption(&mem), 6 << 16 | 7);
    assert_eq!(mem.read_u32(144).unwrap(), 0);
}

/// 64K: page X'2000' is real X'6000' in the primary space and real
/// X'7000' in the secondary space; the other pages of segment 0 are the
/// same in both.
fn two_spaces(cpu: &mut Cpu, mem: &MainStorage) {
    let pt = |second: u16| -> Vec<u8> {
        (0..16u16)
            .flat_map(|p| (if p == 2 { second } else { p << 4 }).to_be_bytes())
            .collect()
    };
    mem.write(0x8000, &0xF000_8100u32.to_be_bytes()).unwrap();
    mem.write(0x8040, &0xF000_8140u32.to_be_bytes()).unwrap();
    mem.write(0x8100, &pt(0x0060)).unwrap();
    mem.write(0x8140, &pt(0x0070)).unwrap();
    mem.write(0x6000, &[0xAA, 0xA1, 0xA2, 0xA3]).unwrap();
    mem.write(0x7000, &[0xBB, 0xB1, 0xB2, 0xB3]).unwrap();
    cpu.cr[0] = 0x0480_0000;
    cpu.cr[1] = 0x0000_8000;
    cpu.cr[7] = 0x0000_8040;
    // DAT on, the secondary-space mode.
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0xB0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[2] = 0x2000;
}

#[test]
fn a_relative_operand_is_in_the_space_of_the_instruction() {
    // In the secondary-space mode an operand with a base is in the
    // secondary space; one that the instruction addresses relative to
    // itself is where the instruction is fetched from, the primary
    // space here (SA22-7832-12, p. 5-12; measured on Hercules).
    let (cpu, _, step) = exec(&[0x58, 0x10, 0x20, 0x00], two_spaces);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xBBB1_B2B3));
    let (cpu, _, step) = exec(&ril(0xC4, 0xD, 1, 0x800), two_spaces);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xAAA1_A2A3));
    let (cpu, _, step) = exec(&ril(0xC4, 0x5, 1, 0x800), two_spaces);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xFFFF_AAA1));
    let (cpu, _, step) = exec(&ril(0xC6, 0xF, 1, 0x800), |cpu, mem| {
        two_spaces(cpu, mem);
        cpu.gpr[1] = 0xAAA1_A2A3;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    // The stores: STRL to the primary page, ST to the secondary one.
    let (_, mem, step) = exec(&ril(0xC4, 0xF, 1, 0x800), |cpu, mem| {
        two_spaces(cpu, mem);
        cpu.gpr[1] = 0x1234_5678;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(mem.read_u32(0x6000).unwrap(), 0x1234_5678);
    assert_eq!(mem.read_u32(0x7000).unwrap(), 0xBBB1_B2B3);
    let (_, mem, step) = exec(&ril(0xC4, 0x7, 1, 0x800), |cpu, mem| {
        two_spaces(cpu, mem);
        cpu.gpr[1] = 0x1234_5678;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(mem.read_u32(0x6000).unwrap(), 0x5678_A2A3);
    // A page that is invalid in the primary space alone.
    let (_, mem, step) = exec(&ril(0xC4, 0xD, 1, 0x800), |cpu, mem| {
        two_spaces(cpu, mem);
        mem.write(0x8104, &[0x00, 0x68]).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(mem.read_u32(144).unwrap() & 0x00FF_FFFF, 0x2000);
}

#[test]
fn by_execute() {
    // EX 5,X'800' ORs register 5 into the second byte. A relative
    // address counts from the target, not from EXECUTE: CRJ at X'800'
    // with X'40' halfwords goes to X'880'.
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rie_b(0x76, 0, 0, 8, 0x40)).unwrap();
        cpu.gpr[5] = 0x0000_0012;
        cpu.gpr[1] = 7;
        cpu.gpr[2] = 7;
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x0880));
    // Not taken: the instruction after EXECUTE.
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rie_b(0x76, 0, 0, 8, 0x40)).unwrap();
        cpu.gpr[5] = 0x0000_0012;
        cpu.gpr[1] = 7;
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1004));
    // LRL at X'800': the operand is X'800' and X'1000' halfwords.
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ril(0xC4, 0xD, 0, 0x1000)).unwrap();
        mem.write(0x2800, &[1, 2, 3, 4]).unwrap();
        mem.write(0x3000, &[9, 9, 9, 9]).unwrap();
        cpu.gpr[5] = 0x0000_0060;
    });
    assert_eq!((step, cpu.gpr[6]), (Step::Executed, 0x0102_0304));
    assert_eq!(cpu.psw.address, 0x1004);
    // ASI: the byte of register 5 is ORed into I2.
    let (_, mem, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &siy(0x6A, 0x01, 3, 0x123, 0)).unwrap();
        cpu.gpr[3] = 0x3000;
        cpu.gpr[5] = 0x0000_0006;
    });
    assert_eq!((step, mem.read_u32(0x3123).unwrap()), (Step::Executed, 7));
    // A trap of the target has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |_, mem| {
        mem.write(0x800, &rie_a(0x72, 1, 0, 8)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(interruption(&mem), 4 << 16 | 7);
    assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
}

/// The thirty-nine: storage operands at X'3123' or, relative to the
/// instruction, at X'3000'; no branch and no trap is taken.
fn all() -> Vec<Vec<u8>> {
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0xF6, 0xF7] {
        texts.push(rrs(op, 1, 4, 0, 3, 0x123).to_vec());
    }
    for op in [0x76, 0x77] {
        texts.push(rie_b(op, 1, 4, 0, 0x40).to_vec());
    }
    for op in [0xFE, 0xFF] {
        texts.push(ris(op, 1, 5, 0, 3, 0x123).to_vec());
    }
    for op in [0x7E, 0x7F] {
        texts.push(rie_c(op, 1, 5, 0, 0x40).to_vec());
    }
    for op in [0x72, 0x73] {
        texts.push(rrf(op, 1, 4, 0).to_vec());
        texts.push(rie_a(op, 1, 5, 0).to_vec());
    }
    for ext in [0xD, 0x5, 0x2, 0xF, 0x7] {
        texts.push(ril(0xC4, ext, 1, 0x1000).to_vec());
    }
    for ext in [0xD, 0x5, 0xF, 0x7, 0x2] {
        texts.push(ril(0xC6, ext, 1, 0x1000).to_vec());
    }
    texts.push(rxy(0x36, 1, 2, 3, 0x123, 0).to_vec());
    texts.push(rxy(0x5C, 6, 2, 3, 0x123, 0).to_vec());
    texts.push(rxy(0x7C, 1, 2, 3, 0x123, 0).to_vec());
    texts.push(ril(0xC2, 0x1, 1, 3).to_vec());
    for op in [0x44, 0x4C, 0x48, 0x54, 0x5C, 0x58, 0x55, 0x5D, 0x59] {
        texts.push(sil(op, 3, 0x123, 0x0001).to_vec());
    }
    for op in [0x6A, 0x7A, 0x6E, 0x7E] {
        texts.push(siy(op, 0x01, 3, 0x123, 0).to_vec());
    }
    texts
}

fn operands(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x3123, &[0, 0, 0, 7, 0, 0, 0, 9]).unwrap();
    mem.write(0x3000, &[0, 0, 0, 3]).unwrap();
    cpu.gpr[1] = 5;
    cpu.gpr[2] = 0x0000_0000;
    cpu.gpr[3] = 0x0000_3000;
    cpu.gpr[4] = 0x0000_0009;
    cpu.gpr[7] = 2;
}

#[test]
fn what_they_place_store_and_branch_are_per_events() {
    let per = |text: &[u8], cr9: u32, area: (u32, u32), taken: bool| {
        let mut text = text.to_vec();
        if taken && text[0] == 0xEC && !matches!(text[5], 0x72 | 0x73) {
            // Every result of the comparison branches.
            if text[5] & 0x08 == 0 {
                text[4] |= 0xE0;
            } else {
                text[1] |= 0x0E;
            }
        }
        exec(&text, |cpu, mem| {
            operands(cpu, mem);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    for text in all() {
        let branch = text[0] == 0xEC && !matches!(text[5], 0x72 | 0x73);
        // LRL, LHRL, LLHRL, MSFI and MHY place R1; MFY the pair 6 and 7.
        let places = matches!(
            (text[0], text[1] & 0xF),
            (0xC4, 0xD | 0x5 | 0x2) | (0xC2, 0x1)
        ) || text[0] == 0xE3 && matches!(text[5], 0x5C | 0x7C);
        // STRL and STHRL store at X'3000', the moves and the sums at
        // X'3123'.
        let stores_at = match (text[0], text[1], text[1] & 0xF) {
            (0xC4, _, 0xF | 0x7) => Some(0x3000),
            (0xE5, 0x44 | 0x4C | 0x48, _) => Some(0x3123),
            (0xEB, _, _) => Some(0x3123),
            _ => None,
        };
        // Successful branching (CR9 bit 0), when the branch is taken.
        let (_, mem, step) = per(&text, 0x8000_0000, (0, 0), true);
        if branch {
            assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
            assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x8, "{text:02X?}");
            assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
            let (_, _, step) = per(&text, 0x8000_0000, (0, 0), false);
            assert_eq!(step, Step::Executed, "{text:02X?}");
        } else {
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
        // General-register alteration (CR9 bit 3) for registers 1, 6, 7.
        let (_, mem, step) = per(&text, 0x1000_4300, (0, 0), false);
        if places {
            assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
            assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{text:02X?}");
        } else {
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
        // Storage alteration (CR9 bit 2) in the bytes that are stored.
        let area = stores_at.unwrap_or(0x3000);
        let (_, mem, step) = per(&text, 0x2000_0000, (area, area + 1), false);
        if stores_at.is_some() {
            assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
            assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2, "{text:02X?}");
        } else {
            assert_eq!(step, Step::Executed, "{text:02X?}");
        }
    }
}

#[test]
fn all_of_them_in_the_problem_state() {
    let texts = all();
    assert_eq!(texts.len(), 39);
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
                    for id in [
                        LONG,
                        "n3-instructions",
                        "extended-immediate",
                        "extended-translation-2",
                    ] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!((cpu.gpr[1], old_cc(&mem)), (5, 3));
            assert_eq!(mem.read_u32(0x3123).unwrap(), 7);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them() {
    for text in all() {
        let (_, _, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem);
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // The facility's forms for registers of 64 bits and what else
    // Hercules has not in S/370 mode (measured): of X'EC' CGRJ, CLGRJ,
    // CGIT, CLGIT, CGIJ, CLGIJ, CGRB, CLGRB, CGIB, CLGIB and the
    // rotate-then instructions; of X'C4' and X'C6' the other codes; of
    // X'B9' CGRT and CLGRT; of X'E5' and X'EB' the codes beside. Not in
    // the catalogue, an operation exception, and nothing for the
    // operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [
        0x44, 0x45, 0x51, 0x54, 0x55, 0x56, 0x57, 0x64, 0x65, 0x70, 0x71, 0x7C, 0x7D, 0xE4, 0xE5,
        0xFC, 0xFD,
    ] {
        texts.push(rie_b(op, 1, 4, 0, 0x40).to_vec());
    }
    for ext in [0x0, 0x1, 0x3, 0x4, 0x6, 0x8, 0x9, 0xA, 0xB, 0xC, 0xE] {
        texts.push(ril(0xC4, ext, 1, 0x1000).to_vec());
    }
    for ext in [0x1, 0x3, 0x4, 0x6, 0x8, 0x9, 0xA, 0xB, 0xC, 0xE] {
        texts.push(ril(0xC6, ext, 1, 0x1000).to_vec());
    }
    for op in [0x60, 0x61, 0x70, 0x71] {
        texts.push(rrf(op, 1, 4, 0).to_vec());
    }
    for op in [0x40, 0x45, 0x4D, 0x50, 0x5A, 0x60, 0x61] {
        texts.push(sil(op, 3, 0x123, 0x0001).to_vec());
    }
    for op in [0x6B, 0x6F, 0x7B, 0x7F] {
        texts.push(siy(op, 0x01, 3, 0x123, 0).to_vec());
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem);
            for id in [
                "n3-instructions",
                "extended-immediate",
                "extended-translation-2",
            ] {
                cpu.facilities.insert(facility(id));
            }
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
