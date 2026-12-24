//! z/Architecture's interlocked-access facility 1 on an S/370: LAA,
//! LAAL, LAN, LAX and LAO of X'EB', which update a word of storage with
//! R3 and load what it held into R1 as one interlocked update, and LPD
//! (X'C8x4'), which loads a pair of registers from two locations; each
//! as SA22-7832-12 defines it for registers of 32 bits. And what the
//! facility does to ASI, ALSI, AGSI and ALGSI of the
//! general-instructions extension: their update of an operand on its
//! boundary is interlocked.
//!
//! Here are the decoding, the operands, the condition codes, the
//! exceptions, PER, EXECUTE and the facility, and two CPUs on threads
//! of their own: what they update with these instructions stays whole.

use std::sync::Arc;
use std::thread;

use ferrite_arch_s370::{
    Configuration, Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES,
    S370_STANDARD_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const FACILITY: &str = "interlocked-access-1";
const LONG: &str = "long-displacement";
const GIE: &str = "general-instructions-extension";

const LAA: u8 = 0xF8;
const LAAL: u8 = 0xFA;
const LAN: u8 = 0xF4;
const LAX: u8 = 0xF7;
const LAO: u8 = 0xF6;
const FIVE: [u8; 5] = [LAA, LAAL, LAN, LAX, LAO];

/// What register 1 holds before.
const REGISTER: u32 = 0x1111_1111;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with
/// condition code 3 and the facility; a program interruption leads to a
/// disabled wait at X'2000'. Register 1 has [`REGISTER`], register 6
/// X'3000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[1] = REGISTER;
    cpu.gpr[6] = 0x3000;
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

/// One of the five (RSY-a): R1, R3, the base, the displacement's low 12
/// bits and its high 8.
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

/// LPD (SSF): R3, D1(B1), D2(B2).
fn lpd(r3: u8, b1: u8, d1: u16, b2: u8, d2: u16) -> [u8; 6] {
    [
        0xC8,
        r3 << 4 | 0x4,
        b1 << 4 | (d1 >> 8) as u8,
        d1 as u8,
        b2 << 4 | (d2 >> 8) as u8,
        d2 as u8,
    ]
}

/// ASI, ALSI, AGSI or ALGSI (SIY): I2, the base, the displacement.
fn siy(op: u8, i2: u8, b1: u8, dl: u16) -> [u8; 6] {
    [0xEB, i2, b1 << 4 | (dl >> 8) as u8, dl as u8, 0x00, op]
}

fn word(mem: &MainStorage, at: u64) -> u32 {
    mem.read_u32(at).unwrap()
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

/// The word at X'3000' and register 1 after `op` 1,3,0(6) with the
/// second operand in storage and the third in register 3, and the
/// condition code.
fn update(op: u8, second: u32, third: u32) -> (u32, u32, u8) {
    let (cpu, mem, step) = exec(&rsy(op, 1, 3, 6, 0, 0), |cpu, mem| {
        mem.write(0x3000, &second.to_be_bytes()).unwrap();
        cpu.gpr[3] = third;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[3], cpu.gpr[6], cpu.psw.address),
        (third, 0x3000, 0x1006)
    );
    (word(&mem, 0x3000), cpu.gpr[1], cpu.psw.cc)
}

#[test]
fn the_word_is_updated_and_what_it_held_is_loaded() {
    // LAA: signed, the condition code of the sum that is stored.
    assert_eq!(update(LAA, 5, 3), (8, 5, 2));
    assert_eq!(update(LAA, 5, 0xFFFF_FFFB), (0, 5, 0));
    assert_eq!(update(LAA, 5, 0xFFFF_FFF0), (0xFFFF_FFF5, 5, 1));
    assert_eq!(update(LAA, 0x7FFF_FFFF, 1), (0x8000_0000, 0x7FFF_FFFF, 3));
    assert_eq!(
        update(LAA, 0x8000_0000, 0xFFFF_FFFF),
        (0x7FFF_FFFF, 0x8000_0000, 3)
    );
    // LAAL: unsigned, the carry in the condition code.
    assert_eq!(update(LAAL, 5, 3), (8, 5, 1));
    assert_eq!(update(LAAL, 0, 0), (0, 0, 0));
    assert_eq!(update(LAAL, 0xFFFF_FFFF, 1), (0, 0xFFFF_FFFF, 2));
    assert_eq!(
        update(LAAL, 0x8000_0000, 0xFFFF_FFFF),
        (0x7FFF_FFFF, 0x8000_0000, 3)
    );
    // LAN, LAX, LAO: zero or not.
    assert_eq!(
        update(LAN, 0x1234_5678, 0x8000_00FF),
        (0x0000_0078, 0x1234_5678, 1)
    );
    assert_eq!(update(LAN, 0x0F0F_0F0F, 0xF0F0_F0F0), (0, 0x0F0F_0F0F, 0));
    assert_eq!(
        update(LAX, 0x1234_5678, 0x8000_00FF),
        (0x9234_5687, 0x1234_5678, 1)
    );
    assert_eq!(update(LAX, 0x1234_5678, 0x1234_5678), (0, 0x1234_5678, 0));
    assert_eq!(
        update(LAO, 0x1234_5678, 0x8000_00FF),
        (0x9234_56FF, 0x1234_5678, 1)
    );
    assert_eq!(update(LAO, 0, 0), (0, 0, 0));
    // What is loaded is what was there, also when it is what register 1
    // held.
    assert_eq!(update(LAO, REGISTER, 0), (REGISTER, REGISTER, 1));
}

#[test]
fn one_register_for_two_operands() {
    for op in FIVE {
        // R1 is R3: the operand is what the register held before, and
        // it gets what the word held.
        let (cpu, mem, step) = exec(&rsy(op, 3, 3, 6, 0, 0), |cpu, mem| {
            mem.write(0x3000, &[0, 0, 0, 5]).unwrap();
            cpu.gpr[3] = 3;
        });
        assert_eq!(step, Step::Executed);
        let expect = match op {
            LAA | LAAL => 8,
            LAN => 1,
            LAX => 6,
            _ => 7,
        };
        assert_eq!((word(&mem, 0x3000), cpu.gpr[3]), (expect, 5), "{op:02X}");
        // R1 is the base: the address is the register's before.
        let (cpu, mem, _) = exec(&rsy(op, 6, 3, 6, 0, 0), |cpu, mem| {
            mem.write(0x3000, &[0, 0, 0, 5]).unwrap();
            cpu.gpr[3] = 3;
        });
        assert_eq!((word(&mem, 0x3000), cpu.gpr[6]), (expect, 5), "{op:02X}");
    }
}

#[test]
fn the_operand_must_be_on_a_word_boundary() {
    for op in FIVE {
        for d in [1u16, 2, 3] {
            let (cpu, mem, step) = exec(&rsy(op, 1, 3, 6, d, 0), |cpu, mem| {
                mem.write(0x3000, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
                cpu.gpr[3] = 3;
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Specification),
                "{op:02X}"
            );
            assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 6, 3));
            assert_eq!(
                (cpu.gpr[1], mem.read_u64(0x3000).unwrap()),
                (REGISTER, 0x0102_0304_0506_0708)
            );
        }
        // Before an access exception of the operand.
        let (_, _, step) = exec(&rsy(op, 1, 3, 6, 1, 0), |cpu, _| cpu.gpr[6] = 0x00F0_0000);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X}"
        );
    }
}

#[test]
fn the_displacement_goes_by_the_long_displacement_facility() {
    // The high part X'FF' with the low part X'FFC': four bytes below
    // the base with the facility, X'FFC' above it without.
    for long in [true, false] {
        let at: u64 = if long { 0x2FFC } else { 0x3FFC };
        let (cpu, mem, step) = exec(&rsy(LAA, 1, 3, 6, 0xFFC, 0xFF), |cpu, mem| {
            mem.write(at, &[0, 0, 0, 5]).unwrap();
            cpu.gpr[3] = 3;
            if long {
                cpu.facilities.insert(facility(LONG));
            }
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (word(&mem, at), cpu.gpr[1], cpu.psw.cc),
            (8, 5, 2),
            "{long}"
        );
    }
    // No index: bits 12-15 are R3. Register 0 is no base.
    let (cpu, mem, _) = exec(&rsy(LAA, 1, 15, 0, 0x800, 0), |cpu, mem| {
        mem.write(0x800, &[0, 0, 0, 5]).unwrap();
        cpu.gpr[15] = 0x40;
        cpu.gpr[0] = 0x4000;
    });
    assert_eq!((word(&mem, 0x800), cpu.gpr[1]), (0x45, 5));
}

/// 4K pages in segments of 64K, DAT on, the page X'6000' invalid.
fn page_6_invalid(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x8000, &0xF000_8100u32.to_be_bytes()).unwrap();
    let pt: Vec<u8> = (0..16u16)
        .flat_map(|p| (p << 4 | if p == 6 { 8 } else { 0 }).to_be_bytes())
        .collect();
    mem.write(0x8100, &pt).unwrap();
    cpu.cr[0] = 0x0080_0000;
    cpu.cr[1] = 0x0000_8000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
}

/// The PSW key 2 for a block with another key.
fn key_2(cpu: &mut Cpu) {
    cpu.psw = Psw::from_bytes([0x00, 0x28, 0x30, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn the_access_is_one_for_a_store() {
    for op in FIVE {
        let text = rsy(op, 1, 3, 7, 0, 0);
        // Beyond the storage.
        let (cpu, mem, step) = exec(&text, |cpu, _| cpu.gpr[7] = 0x00F0_0000);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
        assert_eq!((cpu.gpr[1], interruption(&mem)), (REGISTER, 6 << 16 | 5));
        // A block with another key, with and without fetch protection:
        // nothing is loaded and nothing stored.
        for key in [0x10u8, 0x18] {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                cpu.gpr[7] = 0x6000;
                cpu.gpr[3] = 3;
                mem.write(0x6000, &[0, 0, 0, 5]).unwrap();
                key_2(cpu);
                mem.set_key(0x6000, StorageKey::from_byte(key)).unwrap();
            });
            assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
            assert_eq!((cpu.gpr[1], word(&mem, 0x6000)), (REGISTER, 5));
            assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 4, 3));
        }
        // A page that is invalid: nullified.
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            cpu.gpr[7] = 0x6000;
            page_6_invalid(cpu, mem);
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::PageTranslation),
            "{op:02X}"
        );
        assert_eq!((cpu.gpr[1], word(&mem, 44)), (REGISTER, 0x1000));
        // The word is stored also when it is what was there: the change
        // bit of its block is set.
        let third = if op == LAN { 0xFFFF_FFFF } else { 0 };
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            cpu.gpr[7] = 0x6000;
            cpu.gpr[3] = third;
            mem.write(0x6000, &[0, 0, 0, 5]).unwrap();
            mem.set_key(0x6000, StorageKey::from_byte(0x00)).unwrap();
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!((cpu.gpr[1], word(&mem, 0x6000)), (5, 5), "{op:02X}");
        assert_eq!(mem.key(0x6000).unwrap().to_byte(), 0x06, "{op:02X}");
    }
}

#[test]
fn an_overflow_of_laa_completes_and_interrupts_when_its_mask_is_one() {
    for (second, third, sum) in [
        (0x7FFF_FFFFu32, 1u32, 0x8000_0000u32),
        (0x8000_0000, 0xFFFF_FFFF, 0x7FFF_FFFF),
    ] {
        let (cpu, mem, step) = exec(&rsy(LAA, 1, 3, 6, 0, 0), |cpu, mem| {
            mem.write(0x3000, &second.to_be_bytes()).unwrap();
            cpu.gpr[3] = third;
            cpu.psw.program_mask = 0x8;
            cpu.psw.cc = 0;
        });
        assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
        // The sum is stored, register 1 has what the word held, and the
        // old PSW has condition code 3 and the next instruction.
        assert_eq!((word(&mem, 0x3000), cpu.gpr[1]), (sum, second));
        assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 8, 3));
        assert_eq!(word(&mem, 44), 0x1006);
    }
    // LAAL's carry is no overflow, with a sum of zero and with another.
    for (second, cc) in [(0xFFFF_FFFFu32, 2), (0x8000_0001, 3)] {
        let (cpu, _, step) = exec(&rsy(LAAL, 1, 3, 6, 0, 0), |cpu, mem| {
            mem.write(0x3000, &second.to_be_bytes()).unwrap();
            cpu.gpr[3] = if cc == 2 { 1 } else { 0xFFFF_FFFF };
            cpu.psw.program_mask = 0x8;
        });
        assert_eq!((step, cpu.psw.cc, cpu.gpr[1]), (Step::Executed, cc, second));
    }
}

#[test]
fn the_store_and_the_load_are_per_events() {
    for op in FIVE {
        // Storage alteration of X'3000' to X'3FFF'.
        let (cpu, mem, step) = exec(&rsy(op, 1, 3, 6, 0, 0), |cpu, mem| {
            mem.write(0x3000, &[0, 0, 0, 5]).unwrap();
            cpu.gpr[3] = 3;
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x2000_0000;
            cpu.cr[10] = 0x3000;
            cpu.cr[11] = 0x3FFF;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2, "{op:02X}");
        assert_eq!((cpu.gpr[1], word(&mem, 152) & 0x00FF_FFFF), (5, 0x1000));
        // General-register alteration of register 1, not of register 3.
        let per = |cr9: u32| {
            exec(&rsy(op, 1, 3, 6, 0, 0), |cpu, mem| {
                mem.write(0x3000, &[0, 0, 0, 5]).unwrap();
                cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
                cpu.cr[9] = cr9;
            })
        };
        let (_, mem, step) = per(0x1000_4000);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{op:02X}");
        let (_, _, step) = per(0x1000_BFFF);
        assert_eq!(step, Step::Executed, "{op:02X}");
    }
}

/// Register 6 has X'3000', register 7 X'6000'; X'3000' has two words,
/// X'6000' one.
fn pair(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x3000, &[0, 0, 0, 5, 0xA1, 0xA2, 0xA3, 0xA4])
        .unwrap();
    mem.write(0x6000, &[0xB1, 0xB2, 0xB3, 0xB4]).unwrap();
    cpu.gpr[2] = 0x2222_2222;
    cpu.gpr[3] = 0x3333_3333;
    cpu.gpr[7] = 0x6000;
}

#[test]
fn load_pair_disjoint_loads_two_words_into_a_pair_of_registers() {
    let run = |text: [u8; 6]| {
        let (cpu, _, step) = exec(&text, pair);
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_eq!(cpu.psw.address, 0x1006);
        // In a configuration of one CPU no other stores between the
        // two fetches.
        assert_eq!(cpu.psw.cc, 0, "{text:02X?}");
        cpu
    };
    let cpu = run(lpd(2, 6, 0, 6, 4));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (5, 0xA1A2_A3A4));
    let cpu = run(lpd(2, 6, 4, 6, 0));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0xA1A2_A3A4, 5));
    // One word twice; two pages; displacements of 12 bits without a
    // base.
    let cpu = run(lpd(2, 6, 0, 6, 0));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (5, 5));
    let cpu = run(lpd(4, 6, 0, 7, 0));
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (5, 0xB1B2_B3B4));
    let (cpu, _, _) = exec(&lpd(4, 0, 0xFFC, 7, 0), |cpu, mem| {
        pair(cpu, mem);
        mem.write(0xFFC, &[9, 9, 9, 9]).unwrap();
        cpu.gpr[0] = 0x4000;
    });
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x0909_0909, 0xB1B2_B3B4));
    let (cpu, _, _) = exec(&lpd(4, 7, 0, 0, 0xFFC), |cpu, mem| {
        pair(cpu, mem);
        mem.write(0xFFC, &[9, 9, 9, 9]).unwrap();
        cpu.gpr[0] = 0x4000;
    });
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0xB1B2_B3B4, 0x0909_0909));
    // The bases are the pair: the addresses are theirs before.
    let cpu = run(lpd(6, 6, 0, 7, 0));
    assert_eq!((cpu.gpr[6], cpu.gpr[7]), (5, 0xB1B2_B3B4));
}

#[test]
fn load_pair_disjoint_wants_an_even_register_and_word_boundaries() {
    let texts = [
        lpd(3, 6, 0, 6, 4), // R3 odd
        lpd(2, 6, 1, 6, 4), // the first operand off a word boundary
        lpd(2, 6, 2, 6, 4),
        lpd(2, 6, 0, 6, 6), // the second
        lpd(2, 6, 0, 6, 7),
    ];
    for text in texts {
        let (cpu, mem, step) = exec(&text, pair);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 6, 3));
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x2222_2222, 0x3333_3333));
    }
    // Before an access exception of an operand.
    let (_, _, step) = exec(&lpd(3, 7, 0, 6, 4), |cpu, mem| {
        pair(cpu, mem);
        cpu.gpr[7] = 0x00F0_0000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
}

#[test]
fn load_pair_disjoint_fetches_both_operands() {
    // Either operand beyond the storage; nothing is loaded.
    for text in [lpd(2, 7, 0, 6, 4), lpd(2, 6, 0, 7, 0)] {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            pair(cpu, mem);
            cpu.gpr[7] = 0x00F0_0000;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Addressing),
            "{text:02X?}"
        );
        assert_eq!(interruption(&mem), 6 << 16 | 5);
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x2222_2222, 0x3333_3333));
    }
    // A fetch-protected block with another key, as the first operand
    // and as the second.
    for text in [lpd(2, 7, 0, 6, 4), lpd(2, 6, 0, 7, 0)] {
        let (cpu, _, step) = exec(&text, |cpu, mem| {
            pair(cpu, mem);
            key_2(cpu);
            mem.set_key(0x6000, StorageKey::from_byte(0x18)).unwrap();
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Protection),
            "{text:02X?}"
        );
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x2222_2222, 0x3333_3333));
    }
    // A block with another key and no fetch protection is fetched, and
    // nothing is stored: its change bit stays.
    let (cpu, mem, step) = exec(&lpd(2, 7, 0, 6, 4), |cpu, mem| {
        pair(cpu, mem);
        key_2(cpu);
        mem.set_key(0x6000, StorageKey::from_byte(0x10)).unwrap();
    });
    assert_eq!((step, cpu.gpr[2]), (Step::Executed, 0xB1B2_B3B4));
    assert_eq!(mem.key(0x6000).unwrap().to_byte(), 0x14);
    // The pair is a PER event of either register.
    for cr9 in [0x1000_2000u32, 0x1000_1000] {
        let (_, mem, step) = exec(&lpd(2, 6, 0, 6, 4), |cpu, mem| {
            pair(cpu, mem);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{cr9:08X}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
    }
}

#[test]
fn by_execute() {
    // EX 9,X'800' ORs register 9 into the second byte: R1 and R3 of
    // LAA, and R3 of LPD (with the operation code's bits beside it).
    let (cpu, mem, step) = exec(&[0x44, 0x90, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(LAA, 0, 0, 6, 0, 0)).unwrap();
        mem.write(0x3000, &[0, 0, 0, 5]).unwrap();
        cpu.gpr[9] = 0x0000_0053;
        cpu.gpr[3] = 3;
    });
    assert_eq!((step, cpu.gpr[5]), (Step::Executed, 5));
    assert_eq!(
        (word(&mem, 0x3000), cpu.psw.cc, cpu.psw.address),
        (8, 2, 0x1004)
    );
    let (cpu, _, step) = exec(&[0x44, 0x90, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &lpd(0, 6, 0, 6, 4)).unwrap();
        pair(cpu, mem);
        cpu.gpr[9] = 0x0000_0040;
    });
    assert_eq!(
        (step, cpu.gpr[4], cpu.gpr[5]),
        (Step::Executed, 5, 0xA1A2_A3A4)
    );
    // An exception of the target has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |_, mem| {
        mem.write(0x800, &rsy(LAN, 1, 3, 6, 2, 0)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(interruption(&mem), 4 << 16 | 6);
}

/// The six, each with its result in register 1 or the pair 2 and 3.
fn all() -> Vec<Vec<u8>> {
    let mut texts: Vec<Vec<u8>> = FIVE
        .iter()
        .map(|op| rsy(*op, 1, 3, 6, 0, 0).to_vec())
        .collect();
    texts.push(lpd(2, 6, 0, 6, 4).to_vec());
    texts
}

/// Whether one of [`all`] was performed.
fn performed(cpu: &Cpu) -> bool {
    cpu.gpr[1] != REGISTER || cpu.gpr[2] != 0x2222_2222
}

#[test]
fn all_of_them_in_the_problem_state() {
    let texts = all();
    assert_eq!(texts.len(), 6);
    for text in texts {
        let (cpu, _, step) = exec(&text, |cpu, mem| {
            pair(cpu, mem);
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert!(performed(&cpu), "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // facilities of the instructions beside these.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                pair(cpu, mem);
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [LONG, GIE, "distinct-operands", "load-store-on-condition-1"] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            assert_eq!((interruption(&mem), word(&mem, 44)), (6 << 16 | 1, 0x1006));
            assert!(!performed(&cpu));
            assert_eq!(word(&mem, 0x3000), 5);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..6], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them_and_the_extension_has_the_facility() {
    for text in all() {
        let (cpu, _, step) = exec(&text, |cpu, mem| {
            pair(cpu, mem);
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert!(performed(&cpu), "{text:02X?}");
    }
    // The instructions beside them stay their facilities': LOC and
    // SLLK of X'EB'. The facility alone does not bring ASI.
    for (text, theirs) in [
        (
            vec![0xEB, 0x18, 0x60, 0x00, 0x00, 0xF2],
            "load-store-on-condition-1",
        ),
        (
            vec![0xEB, 0x12, 0x00, 0x04, 0x00, 0xDF],
            "distinct-operands",
        ),
        (siy(0x6A, 1, 6, 0).to_vec(), GIE),
    ] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(cpu.not_installed.expect("noted").facility.id, theirs);
    }
    // It requires no other facility (SA22-7832-12, p. 1-17).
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
    // not in S/370 mode (measured): LAAG, LAALG, LANG, LAXG, LAOG
    // (X'EBE8', X'EBEA', X'EBE4', X'EBE7', X'EBE6') and LPDG (X'C8x5');
    // and the codes beside that are not assigned or of facilities that
    // are not here (X'C8x0', X'C8x1', X'C8x3'). Not in the catalogue,
    // an operation exception, and nothing for the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0xE8, 0xEA, 0xE4, 0xE7, 0xE6, 0xF5, 0xF9, 0xFB, 0xFC] {
        texts.push(rsy(op, 1, 3, 6, 0, 0).to_vec());
    }
    for ext in [0x5u8, 0x0, 0x1, 0x3, 0x6] {
        let mut text = lpd(2, 6, 0, 6, 4);
        text[1] = 0x20 | ext;
        texts.push(text.to_vec());
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            pair(cpu, mem);
            for f in S370_FACILITIES {
                if f.id == "hercules-370-extension" {
                    for member in f.members {
                        cpu.facilities.insert(facility(member));
                    }
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(interruption(&mem), 6 << 16 | 1);
        assert!(!performed(&cpu));
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}

// ---------------------------------------------------------------------
// The sums in storage of the general-instructions extension
// ---------------------------------------------------------------------

/// ASI (X'6A'), ALSI (X'6E'), AGSI (X'7A') and ALGSI (X'7E') with the
/// size of their operand.
const SUMS: [(u8, u32); 4] = [(0x6A, 4), (0x6E, 4), (0x7A, 8), (0x7E, 8)];

#[test]
fn the_sums_in_storage_are_the_same_with_the_facility() {
    // With the interlocked-access facility an operand on its boundary
    // is updated by an interlocked update, one off it as before: what
    // is stored and the condition code are the same in each case.
    for (op, size) in SUMS {
        for d in [0u16, 1, 4, 5] {
            for (before, i2) in [
                (0x0000_0000_0000_0005u64, 0x03u8),
                (0x0000_0005_0000_0005, 0xFB),
                (0x7FFF_FFFF_7FFF_FFFF, 0x01),
                (0xFFFF_FFFF_FFFF_FFFF, 0x01),
                (0x7FFF_FFFF_FFFF_FFFF, 0x01),
                (0x0000_0000_0000_0000, 0x00),
            ] {
                let run = |interlocked: bool| {
                    let (cpu, mem, step) = exec(&siy(op, i2, 6, d), |cpu, mem| {
                        mem.write(0x3000 + u64::from(d), &before.to_be_bytes())
                            .unwrap();
                        cpu.facilities.insert(facility(GIE));
                        if !interlocked {
                            cpu.facilities.remove(facility(FACILITY));
                        }
                    });
                    assert_eq!(step, Step::Executed, "{op:02X} {d}");
                    (mem.read_u64(0x3000 + u64::from(d)).unwrap(), cpu.psw.cc)
                };
                let aligned = u32::from(d) % size == 0;
                assert_eq!(
                    run(true),
                    run(false),
                    "{op:02X} {d} {before:016X} {aligned}"
                );
            }
        }
    }
}

#[test]
fn an_interlocked_sum_has_a_stores_exceptions() {
    for (op, _) in SUMS {
        let text = siy(op, 1, 7, 0);
        let with = |setup: &dyn Fn(&mut Cpu, &MainStorage)| {
            exec(&text, |cpu, mem| {
                cpu.facilities.insert(facility(GIE));
                cpu.gpr[7] = 0x6000;
                setup(cpu, mem);
            })
        };
        // A block with another key: protection, and nothing stored.
        let (_, mem, step) = with(&|cpu, mem| {
            key_2(cpu);
            mem.set_key(0x6000, StorageKey::from_byte(0x10)).unwrap();
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(mem.read_u64(0x6000).unwrap(), 0);
        // Beyond the storage; an invalid page.
        let (_, _, step) = with(&|cpu, _| cpu.gpr[7] = 0x00F0_0000);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
        let (_, mem, step) = with(&|cpu, mem| page_6_invalid(cpu, mem));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::PageTranslation),
            "{op:02X}"
        );
        assert_eq!(word(&mem, 44), 0x1000);
        // An overflow of the signed ones completes and interrupts.
        let (_, mem, step) = with(&|cpu, mem| {
            mem.write(0x6000, &[0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
                .unwrap();
            cpu.psw.program_mask = 0x8;
        });
        if op & 0x04 == 0 {
            assert_eq!(
                step,
                Step::ProgramInterruption(P::FixedPointOverflow),
                "{op:02X}"
            );
            assert_eq!(mem.read_u8(0x6000).unwrap(), 0x80);
            assert_eq!(old_cc(&mem), 3);
        } else {
            assert_eq!(step, Step::Executed, "{op:02X}");
        }
        // The store is a PER event, and the change bit is set also when
        // zero is added.
        let (_, mem, step) = exec(&siy(op, 0, 7, 0), |cpu, mem| {
            cpu.facilities.insert(facility(GIE));
            cpu.gpr[7] = 0x6000;
            mem.set_key(0x6000, StorageKey::from_byte(0x00)).unwrap();
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x2000_0000;
            cpu.cr[10] = 0x6000;
            cpu.cr[11] = 0x6FFF;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
        assert_eq!(mem.key(0x6000).unwrap().to_byte(), 0x06, "{op:02X}");
    }
}

// ---------------------------------------------------------------------
// Two CPUs
// ---------------------------------------------------------------------

/// The times each CPU counts.
const TIMES: u32 = 200_000;

/// The code at X'1000' (register 11) and the data at X'3000' (register
/// 12), above the prefix areas of both CPUs.
const CODE: u32 = 0x1000;
const DATA: u32 = 0x3000;

/// The instructions a CPU may execute before a test fails.
const LIMIT: u64 = 400_000_000;

/// Runs `program` on two CPUs at once, each on a thread of its own with
/// its own prefix and the facilities `ids`, until each is in the
/// disabled wait that the program ends with (its PSW is at X'1040');
/// returns the storage, which `prepare` has set up before. Register 3
/// has [`TIMES`], register 4 is 1 on the first CPU and -1 on the
/// second.
fn run_on_two_cpus(
    program: &[u8],
    ids: &'static [&'static str],
    prepare: impl FnOnce(&MainStorage),
) -> Arc<MainStorage> {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    mem.write(u64::from(CODE), program).unwrap();
    mem.write(u64::from(CODE) + 0x40, &[0x00, 0x02, 0, 0, 0, 0, 0, 0])
        .unwrap();
    prepare(&mem);
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                cpu.prefix = 0x4000 * u32::from(address + 1);
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                for id in ids {
                    cpu.facilities.insert(facility(id));
                }
                cpu.gpr[3] = TIMES;
                cpu.gpr[4] = if address == 0 { 1 } else { 0xFFFF_FFFF };
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let mut executed = 0;
                loop {
                    match cpu.run(&mem, 100_000) {
                        (n, Step::Executed) => executed += n,
                        (_, Step::Wait) => break,
                        (_, step) => panic!("CPU {address}: {step:?} at {:?}", cpu.psw),
                    }
                    assert!(executed < LIMIT, "CPU {address} did not finish");
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    mem
}

#[test]
fn load_and_add_loses_no_count() {
    // Both CPUs add 1 to one word, LAA and LAAL in turn.
    let program = [
        0x41, 0x50, 0x00, 0x01, //       LA    5,1
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xF8, // +4 LAA 1,5,0(12)
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xFA, //    LAAL 1,5,0(12)
        0x46, 0x30, 0xB0, 0x04, //       BCT   3,4(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)      wait
    ];
    let mem = run_on_two_cpus(&program, &[FACILITY], |_| {});
    assert_eq!(word(&mem, u64::from(DATA)), 4 * TIMES);
}

#[test]
fn the_logical_updates_lose_no_bit() {
    // Each CPU turns its own bit on and off again, the first with LAO
    // and LAN, the second with LAX twice, in a word whose other bits
    // belong to neither: no update of one CPU is lost to the other, so
    // at the end both bits are off and the others as they were.
    let program = [
        0x12, 0x44, //                   LTR   4,4            which CPU
        0x47, 0x40, 0xB0, 0x22, //       BC    4,X'22'(,11)   the second
        0x58, 0x50, 0xC0, 0x10, //  +6   L     5,16(,12)      X'00000001'
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xF6, //     LAO 1,5,0(12)
        0x58, 0x50, 0xC0, 0x14, //       L     5,20(,12)      X'FFFFFFFE'
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xF4, //     LAN 1,5,0(12)
        0x46, 0x30, 0xB0, 0x06, //       BCT   3,6(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)
        0x58, 0x50, 0xC0, 0x18, //  +22  L     5,24(,12)      X'80000000'
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xF7, // +26 LAX 1,5,0(12)
        0xEB, 0x15, 0xC0, 0x00, 0x00, 0xF7, //     LAX 1,5,0(12)
        0x46, 0x30, 0xB0, 0x26, //       BCT   3,X'26'(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)
    ];
    let mem = run_on_two_cpus(&program, &[FACILITY], |mem| {
        let words = [
            0x0FF0_0FF0u32,
            0,
            0,
            0,
            0x0000_0001,
            0xFFFF_FFFE,
            0x8000_0000,
        ];
        for (k, w) in words.iter().enumerate() {
            mem.write(u64::from(DATA) + 4 * k as u64, &w.to_be_bytes())
                .unwrap();
        }
    });
    assert_eq!(word(&mem, u64::from(DATA)), 0x0FF0_0FF0);
}

#[test]
fn the_sums_in_storage_lose_no_count_with_the_facility() {
    // ASI and ALSI on a word, AGSI and ALGSI on a doubleword, each on
    // its boundary: one CPU adds 1, the other subtracts 1 from the word
    // and adds 1 to the doubleword.
    let program = [
        0x12, 0x44, //                   LTR   4,4            which CPU
        0x47, 0x40, 0xB0, 0x20, //       BC    4,X'20'(,11)   the second
        0xEB, 0x01, 0xC0, 0x00, 0x00, 0x6A, // +6  ASI  0(12),1
        0xEB, 0x01, 0xC0, 0x00, 0x00, 0x6E, //     ALSI 0(12),1
        0xEB, 0x01, 0xC0, 0x08, 0x00, 0x7A, //     AGSI 8(12),1
        0x46, 0x30, 0xB0, 0x06, //       BCT   3,6(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)
        0xEB, 0xFF, 0xC0, 0x00, 0x00, 0x6A, // +20 ASI  0(12),-1
        0xEB, 0xFF, 0xC0, 0x00, 0x00, 0x6E, //     ALSI 0(12),-1
        0xEB, 0x01, 0xC0, 0x08, 0x00, 0x7E, //     ALGSI 8(12),1
        0x46, 0x30, 0xB0, 0x20, //       BCT   3,X'20'(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)
    ];
    let mem = run_on_two_cpus(&program, &[FACILITY, GIE], |_| {});
    assert_eq!(word(&mem, u64::from(DATA)), 0);
    assert_eq!(
        mem.read_u64(u64::from(DATA) + 8).unwrap(),
        u64::from(2 * TIMES)
    );
}

#[test]
fn a_pair_is_not_fetched_interlocked_where_another_cpu_could_store() {
    // No CPU can hold off the stores of another between the two
    // fetches, nor tell afterwards that there was none. So in a
    // configuration of more than one CPU the condition code is 3, which
    // a program must be able to live with (programming note 3), and the
    // pair is loaded all the same; with one CPU it is 0.
    for (cpus, cc) in [(1u16, 0u8), (2, 3), (4, 3)] {
        let mem = MainStorage::new(64 * 1024);
        mem.write(u64::from(CODE), &lpd(2, 12, 0, 12, 4)).unwrap();
        mem.write(u64::from(DATA), &[0, 0, 0, 5, 0xA1, 0xA2, 0xA3, 0xA4])
            .unwrap();
        let config = Configuration::new(cpus);
        for address in 0..cpus {
            let mut cpu = config.cpu(address);
            cpu.prefix = 0x4000 * u32::from(address + 1);
            cpu.facilities.insert(facility(FACILITY));
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[12] = DATA;
            assert_eq!(cpu.step(&mem), Step::Executed);
            assert_eq!((cpu.gpr[2], cpu.gpr[3]), (5, 0xA1A2_A3A4));
            assert_eq!(cpu.psw.cc, cc, "{cpus} CPUs, CPU {address}");
        }
    }
}
