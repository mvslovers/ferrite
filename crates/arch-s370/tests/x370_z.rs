//! What z/Architecture alone defines of the instructions beyond S/370,
//! on an S/370's registers of 32 bits and addresses of 24, as
//! SA22-7832-12 defines the forms of 32 bits: the eight halfword
//! immediates of X'A5' (IILH, IILL, NILH, NILL, OILH, OILL, LLILH,
//! LLILL), and the nineteen instructions of the long-displacement
//! facility that Hercules has in S/370 mode (LY, STY, AY, SY, ALY, SLY,
//! CY, CLY, NY, OY, XY, MSY, LHY, AHY, SHY, CHY, CVBY, CVDY and LB).
//!
//! What the new functions mean is tested in `ferrite_arch::general`;
//! here are the decoding, the operands, that a form with the long
//! displacement does what its RX instruction does, the exceptions,
//! EXECUTE, PER and the facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const IMMEDIATES: &str = "hercules-halfword-immediates";
const LONG: &str = "long-displacement";

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// two facilities; a program interruption leads to a disabled wait at
/// X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(IMMEDIATES));
    cpu.facilities.insert(facility(LONG));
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

/// An instruction of X'A5': R1, the operation code's last four bits, I2.
fn ri(r1: u8, ext: u8, i2: u16) -> [u8; 4] {
    [0xA5, r1 << 4 | ext, (i2 >> 8) as u8, i2 as u8]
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

const IILH: u8 = 0x2;
const IILL: u8 = 0x3;
const NILH: u8 = 0x6;
const NILL: u8 = 0x7;
const OILH: u8 = 0xA;
const OILL: u8 = 0xB;
const LLILH: u8 = 0xE;
const LLILL: u8 = 0xF;

#[test]
fn the_halfword_immediates() {
    // Each on X'12345678' with X'FF00', the condition code 2 before:
    // the result, and the condition code after. The insertions and the
    // loads leave the code.
    for (ext, result, cc) in [
        (IILH, 0xFF00_5678, 2),
        (IILL, 0x1234_FF00, 2),
        (NILH, 0x1200_5678, 1),
        (NILL, 0x1234_5600, 1),
        (OILH, 0xFF34_5678, 1),
        (OILL, 0x1234_FF78, 1),
        (LLILH, 0xFF00_0000, 2),
        (LLILL, 0x0000_FF00, 2),
    ] {
        let (cpu, _, step) = exec(&ri(1, ext, 0xFF00), |cpu, _| {
            cpu.gpr[1] = 0x1234_5678;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed, "A5x{ext:X}");
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (result, cc), "A5x{ext:X}");
        assert_eq!(cpu.psw.address, 0x1004);
    }
    // The condition code of an AND and an OR is of the sixteen bits
    // that are replaced, whatever the other half has.
    for (ext, register, i2, result) in [
        (NILH, 0x1234_5678, 0x0C00, 0x0000_5678),
        (NILL, 0x1234_5678, 0x8101, 0x1234_0000),
        (OILH, 0x0000_5678, 0x0000, 0x0000_5678),
        (OILL, 0x1234_0000, 0x0000, 0x1234_0000),
    ] {
        let (cpu, _, step) = exec(&ri(15, ext, i2), |cpu, _| {
            cpu.gpr[15] = register;
            cpu.psw.cc = 3;
        });
        assert_eq!(step, Step::Executed, "A5x{ext:X}");
        assert_eq!((cpu.gpr[15], cpu.psw.cc), (result, 0), "A5x{ext:X}");
    }
    // Register 0 is a register like any other here.
    let (cpu, _, step) = exec(&ri(0, LLILL, 0xFFFF), |cpu, _| cpu.gpr[0] = 0x1234_5678);
    assert_eq!((step, cpu.gpr[0]), (Step::Executed, 0x0000_FFFF));
}

/// The RX instructions of S/370 and the second byte of their forms with
/// the long displacement.
const FORMS: [(&str, u8, u8); 17] = [
    ("L", 0x58, 0x58),
    ("ST", 0x50, 0x50),
    ("A", 0x5A, 0x5A),
    ("S", 0x5B, 0x5B),
    ("AL", 0x5E, 0x5E),
    ("SL", 0x5F, 0x5F),
    ("C", 0x59, 0x59),
    ("CL", 0x55, 0x55),
    ("N", 0x54, 0x54),
    ("O", 0x56, 0x56),
    ("X", 0x57, 0x57),
    ("LH", 0x48, 0x78),
    ("AH", 0x4A, 0x7A),
    ("SH", 0x4B, 0x7B),
    ("CH", 0x49, 0x79),
    ("CVB", 0x4F, 0x06),
    ("CVD", 0x4E, 0x26),
];

/// Operands for every one of [`FORMS`]: a register, and at X'3123' a
/// packed number that is a fullword and a halfword too.
fn operands(cpu: &mut Cpu, mem: &MainStorage, register: u32, storage: [u8; 8]) {
    mem.write(0x3123, &storage).unwrap();
    cpu.gpr[1] = register;
    cpu.gpr[2] = 0x0000_1000;
    cpu.gpr[3] = 0xFF00_2000;
}

#[test]
fn a_form_with_the_long_displacement_does_what_its_rx_instruction_does() {
    // Each RX instruction with X'123'(2,3), and its form with the same
    // operand, on several values: the registers, the condition code,
    // the storage and the end are the same; only the instruction's
    // length differs.
    let values: [(u32, [u8; 8]); 7] = [
        (0x0000_0005, [0x00, 0x00, 0x00, 0x07, 0, 0, 0x12, 0x3C]),
        (0x7FFF_FFFF, [0x00, 0x00, 0x00, 0x01, 0, 0, 0, 0x1C]),
        // Low as a signed number and high as an unsigned one: CY and
        // CLY differ here.
        (0x8000_0000, [0x00, 0x00, 0x00, 0x01, 0, 0, 0, 0x2D]),
        (
            0x8000_0000,
            [0xFF, 0xFF, 0xFF, 0xFF, 0x12, 0x34, 0x56, 0x7D],
        ),
        (0xFFFF_FFFF, [0x80, 0x00, 0x00, 0x01, 0, 0, 0, 0x0F]),
        (
            0x1234_5678,
            [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0],
        ),
        (
            0x0000_0000,
            [0x21, 0x47, 0x48, 0x36, 0x48, 0x21, 0x47, 0x4C],
        ),
    ];
    for (name, rx, second) in FORMS {
        for (register, storage) in values {
            // The fixed-point-overflow mask on: an overflow interrupts.
            let setup = |cpu: &mut Cpu, mem: &MainStorage| {
                operands(cpu, mem, register, storage);
                cpu.psw.program_mask = 0x8;
                cpu.psw.cc = 3;
            };
            let (a, mem_a, step_a) = exec(&[rx, 0x12, 0x31, 0x23], setup);
            let (b, mem_b, step_b) = exec(&rxy(second, 1, 2, 3, 0x123, 0), setup);
            let what = format!("{name} {register:08X} {storage:02X?}");
            assert_eq!(step_a, step_b, "{what}");
            assert_eq!((b.gpr[1], b.psw.cc), (a.gpr[1], a.psw.cc), "{what}");
            let (mut x, mut y) = ([0u8; 8], [0u8; 8]);
            mem_a.read(0x3123, &mut x).unwrap();
            mem_b.read(0x3123, &mut y).unwrap();
            assert_eq!(x, y, "{what}");
            // The interruption code is the same, the length is 4 and 6.
            if step_a != Step::Executed {
                assert_eq!(interruption(&mem_a) & 0xFFFF, interruption(&mem_b) & 0xFFFF);
                assert_eq!(interruption(&mem_a) >> 16, 4, "{what}");
                assert_eq!(interruption(&mem_b) >> 16, 6, "{what}");
            } else {
                assert_eq!((a.psw.address, b.psw.address), (0x1004, 0x1006), "{what}");
            }
        }
    }
    // The forms are not without effect: LY loads, AY overflows, CVBY
    // has a data exception and a fixed-point divide, STY stores, and CY
    // compares signed numbers where CLY compares unsigned ones.
    for (second, cc) in [(0x59, 1), (0x55, 2)] {
        let (cpu, _, step) = exec(&rxy(second, 1, 2, 3, 0x123, 0), |cpu, mem| {
            operands(cpu, mem, 0x8000_0000, [0, 0, 0, 1, 0, 0, 0, 0]);
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc), "{second:X}");
    }
    let (cpu, _, step) = exec(&rxy(0x58, 1, 2, 3, 0x123, 0), |cpu, mem| {
        operands(cpu, mem, 5, [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x1234_5678));
    let (cpu, mem, step) = exec(&rxy(0x5A, 1, 2, 3, 0x123, 0), |cpu, mem| {
        operands(cpu, mem, 0x7FFF_FFFF, [0, 0, 0, 1, 0, 0, 0, 0]);
        cpu.psw.program_mask = 0x8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
    assert_eq!((cpu.gpr[1], interruption(&mem)), (0x8000_0000, 6 << 16 | 8));
    let (_, mem, step) = exec(&rxy(0x06, 1, 2, 3, 0x123, 0), |cpu, mem| {
        operands(
            cpu,
            mem,
            5,
            [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0],
        );
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(interruption(&mem), 6 << 16 | 7);
    let (cpu, _, step) = exec(&rxy(0x06, 1, 2, 3, 0x123, 0), |cpu, mem| {
        operands(
            cpu,
            mem,
            5,
            [0x21, 0x47, 0x48, 0x36, 0x48, 0x21, 0x47, 0x4C],
        );
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointDivide));
    // 214,748,364,821,474 is 100,000 times 2 to the 31st and 21,474.
    assert_eq!(cpu.gpr[1], 21_474);
    let (_, mem, step) = exec(&rxy(0x50, 1, 2, 3, 0x123, 0), |cpu, mem| {
        operands(cpu, mem, 0xCAFE_F00D, [0; 8]);
    });
    assert_eq!(
        (step, mem.read_u32(0x3123).unwrap()),
        (Step::Executed, 0xCAFE_F00D)
    );
}

#[test]
fn the_displacement_has_20_bits_and_a_sign() {
    // LY 1,d(2,3) with X'1000' and X'2000' in the registers and a word
    // at each place.
    for (dl, dh, at) in [
        (0x123u16, 0x00u8, 0x3123u64),
        (0x123, 0x01, 0x4123),
        (0xFFF, 0x07, 0xAFFF),
        (0xFF0, 0xFF, 0x2FF0),
        (0x000, 0xFF, 0x2000),
        (0x000, 0x00, 0x3000),
    ] {
        let (cpu, _, step) = exec(&rxy(0x58, 1, 2, 3, dl, dh), |cpu, mem| {
            mem.write(at, &0xC0DE_0000u32.wrapping_add(at as u32).to_be_bytes())
                .unwrap();
            cpu.gpr[2] = 0x1000;
            cpu.gpr[3] = 0x2000;
        });
        assert_eq!(step, Step::Executed, "{dl:X} {dh:X}");
        assert_eq!(cpu.gpr[1], 0xC0DE_0000 + at as u32, "{dl:X} {dh:X}");
    }
    // Below zero the address wraps in 24 bits: location X'FFFFFC' is
    // not there. Without a base and an index the displacement alone:
    // a zero in the field is no register, and what register 0 holds
    // does not count.
    let (_, mem, step) = exec(&rxy(0x58, 1, 0, 0, 0xFFC, 0xFF), |cpu, _| {
        cpu.gpr[0] = 0x0000_2000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 6 << 16 | 5);
    let (cpu, _, step) = exec(&rxy(0x58, 1, 0, 0, 0x010, 0x03), |cpu, mem| {
        mem.write(0x3010, &[1, 2, 3, 4]).unwrap();
        cpu.gpr[0] = 0x0000_2000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0102_0304));
    // The same with a base alone and with an index alone.
    for (x2, b2) in [(0, 3), (3, 0)] {
        let (cpu, _, step) = exec(&rxy(0x58, 1, x2, b2, 0x010, 0x01), |cpu, mem| {
            mem.write(0x3010, &[5, 6, 7, 8]).unwrap();
            cpu.gpr[0] = 0x0000_4000;
            cpu.gpr[3] = 0x0000_2000;
        });
        assert_eq!(
            (step, cpu.gpr[1]),
            (Step::Executed, 0x0506_0708),
            "{x2} {b2}"
        );
    }
    // A store with it: STY, and CVDY's eight bytes.
    let (_, mem, step) = exec(&rxy(0x50, 1, 0, 3, 0xFFC, 0xFF), |cpu, _| {
        cpu.gpr[1] = 0x1122_3344;
        cpu.gpr[3] = 0x3000;
    });
    assert_eq!(
        (step, mem.read_u32(0x2FFC).unwrap()),
        (Step::Executed, 0x1122_3344)
    );
    let (_, mem, step) = exec(&rxy(0x26, 1, 0, 3, 0xFF8, 0xFF), |cpu, _| {
        cpu.gpr[1] = 0xFFFF_FFFF;
        cpu.gpr[3] = 0x3000;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(mem.read_u32(0x2FFC).unwrap(), 0x0000_001D);
}

#[test]
fn multiply_single_and_load_byte() {
    // MSY: the rightmost 32 bits of the signed product; no overflow,
    // and the condition code stays.
    for (register, word, product) in [
        (7u32, 6u32, 42u32),
        (0xFFFF_FFFF, 5, 0xFFFF_FFFB),
        (0x7FFF_FFFF, 2, 0xFFFF_FFFE),
        (0x0001_0000, 0x0001_0000, 0),
    ] {
        let (cpu, _, step) = exec(&rxy(0x51, 1, 2, 3, 0xFFF, 0xFF), |cpu, mem| {
            mem.write(0x2FFF, &word.to_be_bytes()).unwrap();
            cpu.gpr[1] = register;
            cpu.gpr[2] = 0x1000;
            cpu.gpr[3] = 0x2000;
            cpu.psw.program_mask = 0x8;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (product, 2));
    }
    // LB: the byte with its sign; the condition code stays.
    for (byte, value) in [
        (0x7Fu8, 0x0000_007Fu32),
        (0x80, 0xFFFF_FF80),
        (0xFF, 0xFFFF_FFFF),
        (0, 0),
    ] {
        let (cpu, _, step) = exec(&rxy(0x76, 1, 2, 3, 0x001, 0x00), |cpu, mem| {
            mem.write(0x3000, &[0x55, byte, 0x55]).unwrap();
            cpu.gpr[1] = 0x1234_5678;
            cpu.gpr[2] = 0x1000;
            cpu.gpr[3] = 0x2000;
            cpu.psw.cc = 1;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.gpr[1], cpu.psw.cc, cpu.psw.address),
            (value, 1, 0x1006)
        );
    }
    // Their operands are accessed as any: beyond storage an addressing
    // exception, the register as it was.
    for op in [0x51, 0x76] {
        let (cpu, mem, step) = exec(&rxy(op, 1, 0, 3, 0, 0), |cpu, _| {
            cpu.gpr[1] = 7;
            cpu.gpr[3] = 0x0001_0000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing));
        assert_eq!((cpu.gpr[1], interruption(&mem)), (7, 6 << 16 | 5));
    }
}

#[test]
fn by_execute() {
    // EX 0,X'800' of LY and of IILH; EX 5,X'800' ORs register 5 into
    // the second byte: another R1 and index of LY, another register
    // and another of the eight for X'A5'.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rxy(0x58, 1, 2, 3, 0x123, 0)).unwrap();
        operands(cpu, mem, 5, [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x1234_5678));
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rxy(0x58, 0, 0, 3, 0x123, 0)).unwrap();
        operands(cpu, mem, 5, [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
        cpu.gpr[5] = 0x0000_0042;
    });
    assert_eq!((step, cpu.gpr[4]), (Step::Executed, 0x1234_5678));
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &ri(0, IILH, 0xFF00)).unwrap();
        cpu.gpr[5] = 0x0000_0061;
        cpu.gpr[6] = 0x1234_5678;
    });
    assert_eq!((step, cpu.gpr[6]), (Step::Executed, 0x1234_FF00));
    // An exception of the target has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |_, mem| {
        mem.write(0x800, &rxy(0x58, 1, 0, 0, 0xFFC, 0xFF)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 5);
}

#[test]
fn what_they_store_and_place_are_per_events() {
    let per = |text: Vec<u8>, cr9: u32, area: (u32, u32)| {
        exec(&text, |cpu, mem| {
            operands(cpu, mem, 5, [0, 0, 0, 7, 0, 0, 0x12, 0x3C]);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    // General-register alteration (CR9 bit 3) for R1 of each that
    // places a value in it.
    let mut places: Vec<Vec<u8>> = [IILH, IILL, NILH, NILL, OILH, OILL, LLILH, LLILL]
        .iter()
        .map(|ext| ri(1, *ext, 0x00FF).to_vec())
        .collect();
    for second in [
        0x58, 0x5A, 0x5B, 0x5E, 0x5F, 0x54, 0x56, 0x57, 0x51, 0x78, 0x7A, 0x7B, 0x06, 0x76,
    ] {
        places.push(rxy(second, 1, 2, 3, 0x123, 0).to_vec());
    }
    for text in places {
        let (_, mem, step) = per(text.clone(), 0x1000_4000, (0, 0));
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{text:02X?}");
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        // Not for another register.
        let (_, _, step) = per(text.clone(), 0x1000_BFFF, (0, 0));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // The comparisons and the stores place nothing.
    for second in [0x59, 0x55, 0x79, 0x50, 0x26] {
        let (_, _, step) = per(rxy(second, 1, 2, 3, 0x123, 0).to_vec(), 0x1000_FFFF, (0, 0));
        assert_eq!(step, Step::Executed, "E3{second:02X}");
    }
    // Storage alteration (CR9 bit 2) for what STY and CVDY store.
    for (second, last) in [(0x50, 0x3126), (0x26, 0x312A)] {
        let text = rxy(second, 1, 2, 3, 0x123, 0).to_vec();
        let (_, mem, step) = per(text.clone(), 0x2000_0000, (last, last));
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
        let (_, _, step) = per(text, 0x2000_0000, (last + 1, last + 1));
        assert_eq!(step, Step::Executed);
    }
}

fn all() -> Vec<(Vec<u8>, &'static str)> {
    let mut texts: Vec<(Vec<u8>, &'static str)> =
        [IILH, IILL, NILH, NILL, OILH, OILL, LLILH, LLILL]
            .iter()
            .map(|ext| (ri(1, *ext, 0x00FF).to_vec(), IMMEDIATES))
            .collect();
    for (_, _, second) in FORMS {
        texts.push((rxy(second, 1, 2, 3, 0x123, 0).to_vec(), LONG));
    }
    for second in [0x51, 0x76] {
        texts.push((rxy(second, 1, 2, 3, 0x123, 0).to_vec(), LONG));
    }
    texts
}

#[test]
fn all_of_them_in_the_problem_state() {
    let texts = all();
    assert_eq!(texts.len(), 27);
    for (text, _) in texts {
        let (_, _, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem, 5, [0, 0, 0, 7, 0, 0, 0x12, 0x3C]);
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_its_facility_each_is_an_operation_exception() {
    for (text, id) in all() {
        // On an S/370 with the standard facilities, and with the other
        // of the two facilities.
        for other in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                operands(cpu, mem, 5, [0, 0, 0, 7, 0, 0, 0x12, 0x3C]);
                cpu.facilities = S370_STANDARD_FACILITIES;
                if other {
                    let other = if id == LONG { IMMEDIATES } else { LONG };
                    cpu.facilities.insert(facility(other));
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!(cpu.gpr[1], 5);
            assert_eq!(mem.read_u32(0x3123).unwrap(), 7);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (id, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // X'A5' with the eight codes for the left half of a register of 64
    // bits, and the long-displacement facility's instructions that
    // Hercules has not in S/370 mode (LAY, STHY, STCY, ICY, LGB; of
    // X'EB' LMY and STMY): not in the catalogue, an operation
    // exception, and nothing for the operator.
    let mut texts: Vec<Vec<u8>> = [0x0, 0x1, 0x4, 0x5, 0x8, 0x9, 0xC, 0xD]
        .iter()
        .map(|ext| ri(1, *ext, 0x00FF).to_vec())
        .collect();
    for second in [0x70, 0x71, 0x72, 0x73, 0x77, 0x04, 0x52, 0x53, 0x5D] {
        texts.push(rxy(second, 1, 2, 3, 0x123, 0).to_vec());
    }
    for second in [0x90, 0x98] {
        texts.push(vec![0xEB, 0x12, 0x30, 0x00, 0x00, second]);
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            operands(cpu, mem, 5, [0, 0, 0, 7, 0, 0, 0x12, 0x3C]);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            interruption(&mem),
            (text.len() as u32) << 16 | 0x0001,
            "{text:02X?}"
        );
        assert_eq!(cpu.gpr[1], 5);
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
