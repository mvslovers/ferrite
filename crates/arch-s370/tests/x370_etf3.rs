//! z/Architecture's extended-translation facility 3 and its
//! parsing-enhancement facility, as SA22-7832-12 defines them, on an
//! S/370's registers of 32 bits and addresses of 24: CU24, CU42, CU41
//! and CU14, SRSTU and TRTR; TRTE and TRTRE.
//!
//! What each instruction means is tested in `ferrite_arch::etf3`; here
//! are the decoding, the registers, how much one execution processes,
//! the exceptions, EXECUTE, PER and the facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const ETF3: &str = "extended-translation-3";
const PARSING: &str = "parsing-enhancement";

const CU14: u8 = 0xB0;
const CU24: u8 = 0xB1;
const CU41: u8 = 0xB2;
const CU42: u8 = 0xB3;
const TRTRE: u8 = 0xBD;
const SRSTU: u8 = 0xBE;
const TRTE: u8 = 0xBF;

/// The step of an instruction that was executed.
const X: Step = Step::Executed;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// two facilities; a program interruption leads to a disabled wait at
/// X'2000'. Main storage has 256K bytes.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(256 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(ETF3));
    cpu.facilities.insert(facility(PARSING));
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

/// An instruction of X'B9': the operation code's second byte, the M3
/// field, R1 and R2.
fn rre(op: u8, m3: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB9, op, m3 << 4, r1 << 4 | r2]
}

/// TRTR: the length field, B1, D1, B2, D2.
fn trtr(l: u8, b1: u8, d1: u16, b2: u8, d2: u16) -> [u8; 6] {
    [
        0xD0,
        l,
        b1 << 4 | (d1 >> 8) as u8,
        d1 as u8,
        b2 << 4 | (d2 >> 8) as u8,
        d2 as u8,
    ]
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

fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|w| w.to_be_bytes()).collect()
}

fn halves(h: &[u16]) -> Vec<u8> {
    h.iter().flat_map(|h| h.to_be_bytes()).collect()
}

/// The registers of a conversion `2,4`: the second operand `source` at
/// X'3000', the first at X'5000' with `room` bytes of X'EE'. Bits 0-7
/// of both addresses are ones.
fn operands(cpu: &mut Cpu, mem: &MainStorage, source: &[u8], room: u32) {
    mem.write(0x3000, source).unwrap();
    mem.write(0x5000, &[0xEE; 0x40]).unwrap();
    cpu.gpr[2] = 0xFF00_5000;
    cpu.gpr[3] = room;
    cpu.gpr[4] = 0xAA00_3000;
    cpu.gpr[5] = source.len() as u32;
}

/// A conversion `2,4` of `source` into `room` bytes: the step, the
/// condition code, the four registers and what was placed.
fn convert(op: u8, source: &[u8], room: u32) -> (Step, u8, [u32; 4], Vec<u8>) {
    let (cpu, mem, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, source, room);
        cpu.psw.cc = 2;
    });
    let placed = (room - cpu.gpr[3]) as usize;
    (
        step,
        cpu.psw.cc,
        [cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]],
        bytes(&mem, 0x5000, placed),
    )
}

#[test]
fn the_conversions_place_their_registers_after_the_characters_converted() {
    // The addresses with zeros in bits 0-7, the lengths less.
    assert_eq!(
        convert(CU24, &halves(&[0x0041, 0xD83D, 0xDE00]), 0x40),
        (
            Step::Executed,
            0,
            [0x5008, 0x38, 0x3006, 0],
            words(&[0x41, 0x1_F600])
        )
    );
    assert_eq!(
        convert(CU42, &words(&[0x41, 0x1_F600]), 0x40),
        (
            Step::Executed,
            0,
            [0x5006, 0x3A, 0x3008, 0],
            halves(&[0x0041, 0xD83D, 0xDE00])
        )
    );
    assert_eq!(
        convert(CU41, &words(&[0x41, 0xE4, 0x20AC, 0x1_F600]), 0x40),
        (
            Step::Executed,
            0,
            [0x500A, 0x36, 0x3010, 0],
            vec![0x41, 0xC3, 0xA4, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80]
        )
    );
    assert_eq!(
        convert(
            CU14,
            &[0x41, 0xC3, 0xA4, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80],
            0x40
        ),
        (
            Step::Executed,
            0,
            [0x5010, 0x30, 0x300A, 0],
            words(&[0x41, 0xE4, 0x20AC, 0x1_F600])
        )
    );
    // The first operand is full after one character: 1.
    assert_eq!(
        convert(CU24, &halves(&[0x41, 0x42]), 7),
        (Step::Executed, 1, [0x5004, 3, 0x3002, 2], words(&[0x41]))
    );
    assert_eq!(
        convert(CU41, &words(&[0x41, 0x20AC]), 3),
        (Step::Executed, 1, [0x5001, 2, 0x3004, 4], vec![0x41])
    );
    // An invalid character: 2, the second operand left at it.
    assert_eq!(
        convert(CU42, &words(&[0x41, 0xD800, 0x42]), 0x40),
        (
            Step::Executed,
            2,
            [0x5002, 0x3E, 0x3004, 8],
            halves(&[0x41])
        )
    );
    assert_eq!(
        convert(CU14, &[0x41, 0x80, 0x42], 0x40),
        (Step::Executed, 2, [0x5004, 0x3C, 0x3001, 2], words(&[0x41]))
    );
    // A character cut off by the second operand's end: 0.
    assert_eq!(
        convert(CU14, &[0x41, 0xE2, 0x82], 0x40),
        (Step::Executed, 0, [0x5004, 0x3C, 0x3001, 2], words(&[0x41]))
    );
    // Nothing is converted: the registers stay, bits 0-7 too.
    for (op, source, room, cc) in [
        (CU24, vec![], 0x40, 0),
        (CU24, vec![0x00], 0x40, 0),
        (CU24, halves(&[0x41]), 3, 1),
        (CU42, words(&[0xD800]), 0x40, 2),
        (CU41, vec![0, 0, 0], 0x40, 0),
        (CU14, vec![0xFF], 0x40, 2),
        (CU14, vec![0x41], 0, 1),
    ] {
        assert_eq!(
            convert(op, &source, room),
            (
                Step::Executed,
                cc,
                [0xFF00_5000, room, 0xAA00_3000, source.len() as u32],
                vec![]
            ),
            "{op:02X} {source:02X?}"
        );
    }
}

#[test]
fn the_second_operand_is_looked_at_before_the_first_operand_s_room() {
    // "Condition code 1 is set, except that condition code 0 is set if
    // the second-operand location also is exhausted", and "when the
    // conditions for setting condition codes 1 and 2 are both met,
    // condition code 2 is set".
    assert_eq!(convert(CU24, &halves(&[0xD800]), 0).1, 0);
    assert_eq!(convert(CU24, &halves(&[0xD800, 0xDC00]), 3).1, 1);
    assert_eq!(convert(CU42, &words(&[0xD800]), 1).1, 2);
    assert_eq!(convert(CU41, &words(&[0x11_0000]), 0).1, 2);
    assert_eq!(convert(CU14, &[0x80], 3).1, 2);
    assert_eq!(convert(CU14, &[0xE2, 0x82], 0).1, 0);
    assert_eq!(convert(CU14, &[0x41], 3).1, 1);
}

#[test]
fn the_m3_field_of_a_conversion_is_ignored() {
    // It belongs to the ETF3-enhancement facility, which is not there:
    // nothing but the first byte of a UTF-8 character is checked, and
    // the first six bits of a pair's second character are ignored.
    for m3 in [0u8, 1, 8, 15] {
        let (cpu, mem, step) = exec(&rre(CU14, m3, 2, 4), |cpu, mem| {
            operands(cpu, mem, &[0x41, 0xC0, 0x80, 0xF5, 0x80, 0x80, 0x80], 0x40);
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{m3}");
        assert_eq!(bytes(&mem, 0x5000, 12), words(&[0x41, 0, 0x14_0000]));
        let (cpu, mem, step) = exec(&rre(CU24, m3, 2, 4), |cpu, mem| {
            operands(cpu, mem, &halves(&[0xD800, 0x0041, 0xDC00]), 0x40);
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{m3}");
        assert_eq!(bytes(&mem, 0x5000, 8), words(&[0x1_0041, 0xDC00]));
        // Bits 16-23 of the two without the field.
        for op in [CU42, CU41] {
            let (cpu, _, step) = exec(&[0xB9, op, m3 << 4 | m3, 0x24], |cpu, mem| {
                operands(cpu, mem, &words(&[0x41]), 0x40);
            });
            assert_eq!((step, cpu.psw.cc, cpu.gpr[5]), (Step::Executed, 0, 0));
        }
    }
}

#[test]
fn a_conversion_ends_an_execution_after_4096_bytes_of_its_second_operand() {
    // The first operand at X'8000'; the condition code and the bytes
    // of the second operand that are left after each execution.
    let run = |op: u8, source: Vec<u8>| {
        let (mut cpu, mem) = machine();
        mem.write(0x1000, &rre(op, 0, 2, 4)).unwrap();
        mem.write(0x3000, &source).unwrap();
        cpu.gpr[2] = 0x8000;
        cpu.gpr[3] = 0x8000;
        cpu.gpr[4] = 0x3000;
        cpu.gpr[5] = source.len() as u32;
        let mut ends = Vec::new();
        loop {
            cpu.psw.address = 0x1000;
            assert_eq!(cpu.step(&mem), Step::Executed);
            ends.push((cpu.psw.cc, cpu.gpr[5]));
            assert_eq!(cpu.gpr[4], 0x3000 + source.len() as u32 - cpu.gpr[5]);
            if cpu.psw.cc != 3 {
                return ends;
            }
        }
    };
    assert_eq!(run(CU14, vec![0x41; 4095]), [(0, 0)]);
    // Also when the operand ends with them: 3, then 0.
    assert_eq!(run(CU14, vec![0x41; 4096]), [(3, 0), (0, 0)]);
    assert_eq!(run(CU14, vec![0x41; 4097]), [(3, 1), (0, 0)]);
    assert_eq!(run(CU14, vec![0x41; 8192]), [(3, 4096), (3, 0), (0, 0)]);
    // The character with which the 4096 bytes are reached is whole:
    // 1366 characters of three bytes.
    assert_eq!(
        run(CU14, [0xE2, 0x82, 0xAC].repeat(1400)),
        [(3, 102), (0, 0)]
    );
    assert_eq!(run(CU24, halves(&[0x41]).repeat(2050)), [(3, 4), (0, 0)]);
    assert_eq!(
        run(CU24, halves(&[0x41, 0xD83D, 0xDE00]).repeat(700)),
        [(3, 102), (0, 0)]
    );
    assert_eq!(run(CU42, words(&[0x1_F600]).repeat(1025)), [(3, 4), (0, 0)]);
    assert_eq!(run(CU41, words(&[0x20AC]).repeat(1025)), [(3, 4), (0, 0)]);
    // What follows the 4096 bytes is looked at by the next execution.
    let mut cut = vec![0x41; 4096];
    cut.push(0x80);
    assert_eq!(run(CU14, cut), [(3, 1), (2, 1)]);
}

#[test]
fn what_the_conversions_specify() {
    // "The R1 and R2 fields ... must designate an even-numbered
    // register; otherwise, a specification exception is recognized",
    // and no operand is accessed.
    for op in [CU14, CU24, CU41, CU42] {
        for (r1, r2) in [(3, 4), (2, 5), (3, 5)] {
            let (cpu, mem, step) = exec(&rre(op, 0, r1, r2), |cpu, _| {
                for r in 2..7 {
                    cpu.gpr[r] = 0x00F0_0000;
                }
                cpu.psw.cc = 2;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Specification));
            assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
            assert_eq!(
                (cpu.gpr[2], cpu.gpr[5], old_cc(&mem)),
                (0x00F0_0000, 0x00F0_0000, 2)
            );
        }
    }
}

#[test]
fn an_operand_of_length_zero_is_not_accessed() {
    // "When the length of an operand is zero, no access exceptions are
    // recognized for that operand."
    for op in [CU14, CU24, CU41, CU42] {
        // The second operand beyond the storage, of length zero.
        let (cpu, mem, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, &[], 0x40);
            cpu.gpr[4] = 0x00F0_0000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{op:02X}");
        assert_eq!(bytes(&mem, 0x5000, 4), [0xEE; 4]);
        // The first operand beyond the storage, of length zero.
        let (cpu, _, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, &words(&[0x41]), 0);
            cpu.gpr[2] = 0x00F0_0000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 1), "{op:02X}");
        // Both.
        let (cpu, _, step) = exec(&rre(op, 0, 2, 4), |cpu, _| {
            cpu.gpr[2] = 0x00F0_0000;
            cpu.gpr[4] = 0x00F2_0000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{op:02X}");
    }
}

#[test]
fn cu14_accesses_the_first_byte_of_each_operand_that_has_one_first() {
    // The first operand beyond the storage, and a second operand that
    // begins with an invalid character: the access exception, not
    // condition code 2. The others look at the character first.
    let beyond = |op: u8, source: &[u8]| {
        exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, source, 0x40);
            cpu.gpr[2] = 0x00F0_0000;
            cpu.psw.cc = 1;
        })
    };
    let (cpu, mem, step) = beyond(CU14, &[0x80]);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], old_cc(&mem)),
        (0x00F0_0000, 0xAA00_3000, 1)
    );
    let (cpu, _, step) = beyond(CU42, &words(&[0xD800]));
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 2));
    let (cpu, _, step) = beyond(CU41, &words(&[0xD800]));
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 2));
    // A second operand beyond the storage, and no room in the first.
    let (_, _, step) = exec(&rre(CU14, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, &[0x41], 0);
        cpu.gpr[4] = 0x00F0_0000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    // The second operand's fetch comes before the first operand's
    // store: beyond the storage, and a first operand that is protected.
    let (_, _, step) = exec(&rre(CU14, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, &[0x41], 0x40);
        cpu.gpr[4] = 0x00F0_0000;
        mem.set_key(0x1000, StorageKey::from_byte(0x10)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    let (_, _, step) = exec(&rre(CU14, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, &[], 0x40);
        mem.set_key(0x1000, StorageKey::from_byte(0x10)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // It is a store access: the block is changed for the storage key,
    // also when nothing is converted. CU24 accesses nothing then.
    for (op, key) in [(CU14, 0x06), (CU24, 0x00)] {
        let (_, mem, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, &[], 0x40);
            mem.set_key(0x5000, StorageKey::from_byte(0x00)).unwrap();
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(mem.key(0x5000).unwrap().to_byte(), key, "{op:02X}");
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

/// A page-table entry that is invalid.
const INVALID: u16 = 0x0004;

#[test]
fn an_exception_that_nullifies_ends_a_conversion_before_its_character() {
    // The first operand of CU14 runs from X'57F8' into a page that is
    // invalid. A conversion is not interruptible, and a page-translation
    // exception nullifies: the execution ends before the third
    // character with condition code 3.
    let (mut cpu, mem, step) = exec(&rre(CU14, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, b"ABCD", 0x40);
        translation(cpu, mem, INVALID);
        cpu.gpr[2] = 0x57F8;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0x5800, 0x38, 0x3002, 2, 3)
    );
    assert_eq!(bytes(&mem, 0x57F8, 8), words(&[0x41, 0x42]));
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
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0x5800, 0x38, 0x3002, 2)
    );
    assert_eq!(old_cc(&mem), 2);
    // The same for the second operand, and for the others.
    for (op, source, at, left) in [
        (CU14, b"ABCD".to_vec(), 0x57FE, 2),
        (CU24, halves(&[0x41, 0x42, 0x43]), 0x57FC, 2),
        (CU42, words(&[0x41, 0x42]), 0x57FC, 4),
        (CU41, words(&[0x41, 0x42]), 0x57FC, 4),
    ] {
        let (cpu, _, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, &[], 0x40);
            mem.write(at, &source).unwrap();
            translation(cpu, mem, INVALID);
            cpu.gpr[4] = at as u32;
            cpu.gpr[5] = source.len() as u32;
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(
            (cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
            (0x5800, left, 3),
            "{op:02X}"
        );
    }
}

#[test]
fn an_exception_that_terminates_a_conversion_is_taken_at_its_character() {
    // A protection exception terminates the operation, and what the
    // instruction was due to change is unpredictable (GA22-7000-10,
    // pp. 5-9 and 6-23). As on Hercules: the interruption at the
    // character, with the old PSW at the next instruction, the
    // characters before it stored, the registers after them and the
    // condition code as it was.
    let keys = |cpu: &mut Cpu, mem: &MainStorage| {
        // The PSW key 1, and that key for the first operand's first
        // block; its second block at X'5800' keeps the key 0.
        for block in [0x1000u64, 0x3000, 0x5000] {
            mem.set_key(block, StorageKey::from_byte(0x10)).unwrap();
        }
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    };
    for (op, source, first, placed, taken) in [
        (CU14, b"ABCD".to_vec(), 0x57F8, 8, 2),
        (CU24, halves(&[0x41, 0x42, 0x43]), 0x57F8, 8, 4),
        (CU42, words(&[0x41, 0x42, 0x43]), 0x57FC, 4, 8),
        (CU41, words(&[0x41, 0x42, 0x43]), 0x57FE, 2, 8),
    ] {
        let (cpu, mem, step) = exec(&rre(op, 0, 2, 4), |cpu, mem| {
            operands(cpu, mem, &source, 0x40);
            keys(cpu, mem);
            cpu.gpr[2] = first;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0004);
        assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], old_cc(&mem)),
            (0x5800, 0x40 - placed, 0x3000 + taken, 2),
            "{op:02X}"
        );
        assert_eq!(bytes(&mem, 0x5800, 2), [0, 0]);
    }
    // At the first character: the registers stay as they were.
    let (cpu, mem, step) = exec(&rre(CU24, 0, 2, 4), |cpu, mem| {
        operands(cpu, mem, &halves(&[0x41]), 0x40);
        keys(cpu, mem);
        cpu.gpr[2] = 0xFF00_5800;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0xFF00_5800, 0x40, 0xAA00_3000, 2)
    );
    assert_eq!(bytes(&mem, 0x5800, 4), [0; 4]);
}

/// SRSTU 6,7 on the text 0041 0042 0043 0044 0045 at X'3000': R0 the
/// character, R6 the end and R7 the start.
fn search(r0: u32, end: u32, start: u32) -> (Step, u8, u32, u32, MainStorage) {
    let (cpu, mem, step) = exec(&rre(SRSTU, 0, 6, 7), |cpu, mem| {
        mem.write(0x3000, &halves(&[0x41, 0x42, 0x43, 0x44, 0x45]))
            .unwrap();
        cpu.gpr[0] = r0;
        cpu.gpr[6] = end;
        cpu.gpr[7] = start;
        cpu.psw.cc = 0;
    });
    (step, cpu.psw.cc, cpu.gpr[6], cpu.gpr[7], mem)
}

#[test]
fn search_string_unicode_places_the_address_of_what_it_finds() {
    let found = |r0, end, start| {
        let (step, cc, r6, r7, _) = search(r0, end, start);
        assert_eq!(step, Step::Executed);
        (cc, r6, r7)
    };
    // Found: the first operand's register gets the address, with zeros
    // in bits 0-7; the second's stays.
    assert_eq!(
        found(0x43, 0xFF00_300A, 0xAA00_3000),
        (1, 0x3004, 0xAA00_3000)
    );
    assert_eq!(found(0x41, 0x300A, 0x3000), (1, 0x3000, 0x3000));
    assert_eq!(found(0x45, 0x300A, 0x3000), (1, 0x3008, 0x3000));
    // Not found: both stay.
    assert_eq!(
        found(0x46, 0xFF00_300A, 0xAA00_3000),
        (2, 0xFF00_300A, 0xAA00_3000)
    );
    assert_eq!(found(0x45, 0x3008, 0x3000), (2, 0x3008, 0x3000));
    // An end that is odd where the start is even is one less than the
    // address of the first character after the operand.
    assert_eq!(found(0x45, 0x3009, 0x3000), (1, 0x3008, 0x3000));
    assert_eq!(found(0x45, 0x3007, 0x3000), (2, 0x3007, 0x3000));
    assert_eq!(found(0x4200, 0x3009, 0x3001), (1, 0x3003, 0x3001));
    assert_eq!(found(0x4500, 0x3008, 0x3001), (2, 0x3008, 0x3001));
    // The end is the start, by bits 8-31: nothing is examined, nor
    // accessed.
    assert_eq!(found(0x41, 0xFF00_3000, 0x3000), (2, 0xFF00_3000, 0x3000));
    assert_eq!(
        found(0x41, 0x00F0_0000, 0x00F0_0000),
        (2, 0x00F0_0000, 0x00F0_0000)
    );
    // With the end one less than the start the first character is
    // examined: the operand is all of storage.
    assert_eq!(found(0x43, 0x3003, 0x3004), (1, 0x3004, 0x3004));
    // M3 and the bits beside it are ignored.
    let (cpu, _, step) = exec(&[0xB9, SRSTU, 0xFF, 0x67], |cpu, mem| {
        mem.write(0x3000, &halves(&[0x41, 0x42])).unwrap();
        (cpu.gpr[0], cpu.gpr[6], cpu.gpr[7]) = (0x42, 0x3004, 0x3000);
    });
    assert_eq!((step, cpu.psw.cc, cpu.gpr[6]), (Step::Executed, 1, 0x3002));
    // R1 is register 0: the character is the end's low bits too.
    let (cpu, _, step) = exec(&rre(SRSTU, 0, 0, 7), |cpu, mem| {
        mem.write(0x3000, &halves(&[0x41, 0x42, 0x43])).unwrap();
        (cpu.gpr[0], cpu.gpr[7]) = (0x43, 0x3000);
    });
    assert_eq!((step, cpu.psw.cc, cpu.gpr[0]), (Step::Executed, 1, 0x3004));
}

#[test]
fn what_search_string_unicode_specifies_and_accesses() {
    // Bits 0-15 of general register 0 "must contain all zeros;
    // otherwise, a specification exception is recognized", also when
    // nothing would be examined.
    for (r0, end) in [
        (0x0001_0043, 0x300A),
        (0x8000_0043, 0x300A),
        (0x0001_0043, 0x3000),
    ] {
        let (step, cc, r6, r7, mem) = search(r0, end, 0x3000);
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
        assert_eq!((cc, r6, r7), (0, end, 0x3000));
    }
    // An operand that runs out of the storage: the registers stay.
    let (step, _, r6, r7, mem) = search(0x46, 0x0004_0100, 0x0003_FFFC);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
    assert_eq!((r6, r7), (0x0004_0100, 0x0003_FFFC));
    // Only what is examined is accessed: found before the storage ends.
    let (cpu, _, step) = exec(&rre(SRSTU, 0, 6, 7), |cpu, mem| {
        mem.write(0x3_FFFC, &halves(&[0x41, 0x42])).unwrap();
        (cpu.gpr[0], cpu.gpr[6], cpu.gpr[7]) = (0x42, 0x4_0100, 0x3_FFFC);
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.gpr[6]),
        (Step::Executed, 1, 0x3_FFFE)
    );
}

#[test]
fn search_string_unicode_ends_an_execution_after_4096_characters() {
    // Characters X'4141' from X'8000' on; the character searched for
    // is not among them.
    let run = |characters: u32, start: u32| {
        let (mut cpu, mem) = machine();
        mem.write(0x1000, &rre(SRSTU, 0, 6, 7)).unwrap();
        mem.write(0x8000, &[0x41; 0x4000]).unwrap();
        cpu.gpr[0] = 0x0046;
        cpu.gpr[6] = 0xFF00_0000 | (start + 2 * characters);
        cpu.gpr[7] = 0xAA00_0000 | start;
        assert_eq!(cpu.step(&mem), Step::Executed);
        (cpu.psw.cc, cpu.gpr[6] & 0x00FF_FFFF, cpu.gpr[7])
    };
    assert_eq!(run(256, 0x8000), (2, 0x8200, 0xAA00_8000));
    assert_eq!(run(4095, 0x8000), (2, 0x9FFE, 0xAA00_8000));
    // The second operand's register gets the next character's address,
    // with zeros in bits 0-7; the first's stays.
    assert_eq!(run(4097, 0x8000), (3, 0xA002, 0xA000));
    assert_eq!(run(6000, 0x87FF), (3, 0xB6DF, 0xA7FF));
    // The 4096th character is the operand's last: "condition code 3 is
    // set, except that condition code 2 is set if the conditions for
    // setting it also apply".
    assert_eq!(run(4096, 0x8000), (2, 0xA000, 0xAA00_8000));
}

/// TRTR with L, on the bytes X'30' to X'3F' at X'3000' and a table at
/// X'4000' with these function bytes; general registers 1 and 2 have
/// X'AA111111' and X'BB222222'.
fn reverse(l: u8, functions: &[(u8, u8)]) -> (Step, u8, u32, u32) {
    let (cpu, _, step) = exec(&trtr(l, 6, 0x00F, 7, 0), |cpu, mem| {
        mem.write(0x3000, &(0x30..0x40).collect::<Vec<u8>>())
            .unwrap();
        for (argument, function) in functions {
            mem.write_u8(0x4000 + u64::from(*argument), *function)
                .unwrap();
        }
        (cpu.gpr[1], cpu.gpr[2]) = (0xAA11_1111, 0xBB22_2222);
        (cpu.gpr[6], cpu.gpr[7]) = (0x3000, 0x4000);
        cpu.psw.cc = 3;
    });
    (step, cpu.psw.cc, cpu.gpr[1], cpu.gpr[2])
}

#[test]
fn translate_and_test_reverse_places_bits_of_two_registers() {
    // None: the registers stay.
    assert_eq!(reverse(15, &[]), (X, 0, 0xAA11_1111, 0xBB22_2222));
    // The address in bits 8-31 of general register 1, the function
    // byte in bits 24-31 of general register 2; the other bits stay.
    assert_eq!(
        reverse(15, &[(0x3F, 0x11)]),
        (X, 1, 0xAA00_300F, 0xBB22_2211)
    );
    assert_eq!(
        reverse(15, &[(0x38, 0x77)]),
        (X, 1, 0xAA00_3008, 0xBB22_2277)
    );
    // The rightmost of two.
    assert_eq!(
        reverse(15, &[(0x33, 0x33), (0x3A, 0x44)]),
        (X, 1, 0xAA00_300A, 0xBB22_2244)
    );
    // The leftmost byte's: 2.
    assert_eq!(
        reverse(15, &[(0x30, 0x55)]),
        (X, 2, 0xAA00_3000, 0xBB22_2255)
    );
    assert_eq!(
        reverse(14, &[(0x31, 0x77)]),
        (X, 2, 0xAA00_3001, 0xBB22_2277)
    );
    // The L field is the length less one: left of it is not looked at.
    assert_eq!(
        reverse(14, &[(0x30, 0x66)]),
        (X, 0, 0xAA11_1111, 0xBB22_2222)
    );
    assert_eq!(
        reverse(0, &[(0x3E, 0x99)]),
        (X, 0, 0xAA11_1111, 0xBB22_2222)
    );
    assert_eq!(
        reverse(0, &[(0x3F, 0xAA)]),
        (X, 2, 0xAA00_300F, 0xBB22_22AA)
    );
    // Displacements of twelve bits.
    let (cpu, _, step) = exec(&trtr(15, 6, 0x10F, 7, 0x100), |cpu, mem| {
        mem.write(0x3000, &(0x30..0x40).collect::<Vec<u8>>())
            .unwrap();
        mem.write_u8(0x4000 + 0x38, 0x22).unwrap();
        (cpu.gpr[6], cpu.gpr[7]) = (0x2F00, 0x3F00);
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
        (X, 1, 0x3008, 0x22)
    );
}

#[test]
fn translate_and_test_reverse_checks_its_table_first() {
    // All 256 bytes of the table are checked before the first operand
    // is looked at, whichever of them the arguments select.
    let run = |operand: u32, table: u32, setup: &dyn Fn(&mut Cpu, &MainStorage)| {
        exec(&trtr(3, 6, 3, 7, 0), |cpu, mem| {
            (cpu.gpr[6], cpu.gpr[7]) = (operand, table);
            cpu.psw.cc = 3;
            setup(cpu, mem);
        })
    };
    let (cpu, _, step) = run(0x3000, 0x3_FF00, &|_, _| {});
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    let (_, mem, step) = run(0x3000, 0x3_FF01, &|_, _| {});
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 6 << 16 | 0x0005);
    assert_eq!(old_cc(&mem), 3);
    // The table is protected against fetching and the operand beyond
    // the storage: the table's exception.
    let protect = |cpu: &mut Cpu, mem: &MainStorage| {
        mem.set_key(0x4000, StorageKey::from_byte(0x28)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0x30, 0, 0, 0, 0x10, 0x00]);
    };
    let (_, _, step) = run(0x00F0_0000, 0x4000, &protect);
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    let (_, _, step) = run(0x00F0_0000, 0x4000, &|_, _| {});
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    // Both blocks of a table that is in two are referenced; of the
    // first operand only what is looked at: found in the block to the
    // right, the one to the left is not.
    let (cpu, mem, step) = exec(&trtr(15, 6, 0, 7, 0), |cpu, mem| {
        (cpu.gpr[6], cpu.gpr[7]) = (0x3804, 0x47F0);
        mem.write(0x3800, &[0x41; 5]).unwrap();
        mem.write_u8(0x47F0 + 0x41, 0x55).unwrap();
    });
    assert_eq!((step, cpu.psw.cc, cpu.gpr[1]), (Step::Executed, 1, 0x3804));
    let key = |at: u64| mem.key(at).unwrap().to_byte();
    assert_eq!(
        (key(0x4000), key(0x4800), key(0x3800), key(0x3000)),
        (4, 4, 4, 0)
    );
    // Below location 0 the operand wraps to the top of storage.
    let (_, _, step) = exec(&trtr(15, 0, 8, 7, 0), |cpu, _| cpu.gpr[7] = 0x4000);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
}

#[test]
fn by_execute_the_length_of_the_reverse_test_is_the_register_s() {
    // EX 5,X'300': TRTR with L = 0 in storage, 15 by the register.
    let (cpu, _, step) = exec(&[0x44, 0x50, 0x03, 0x00], |cpu, mem| {
        mem.write(0x300, &trtr(0, 6, 0x00F, 7, 0)).unwrap();
        mem.write(0x3000, &(0x30..0x40).collect::<Vec<u8>>())
            .unwrap();
        mem.write_u8(0x4000 + 0x30, 0x55).unwrap();
        (cpu.gpr[5], cpu.gpr[6], cpu.gpr[7]) = (15, 0x3000, 0x4000);
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
        (Step::Executed, 2, 0x3000, 0x55)
    );
}

/// TRTE or TRTRE `2,4` with M3 on `text` at X'3000' and a table at
/// X'20000' with these function codes, of one byte or two: the first
/// operand's address and length as given, general register 4 with
/// X'CC444444'. The step, the condition code and the registers 2, 3, 4.
fn parse(
    op: u8,
    m3: u8,
    text: &[u8],
    codes: &[(u32, u16)],
    operand: (u32, u32),
) -> (Step, u8, u32, u32, u32) {
    let (cpu, _, step) = exec(&rre(op, m3, 2, 4), |cpu, mem| {
        table(mem, m3, codes);
        mem.write(0x3000, text).unwrap();
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, operand.0, operand.1);
        cpu.gpr[4] = 0xCC44_4444;
        cpu.psw.cc = 2;
    });
    (step, cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4])
}

/// Function codes in the table at X'20000', of two bytes with the F
/// bit of M3.
fn table(mem: &MainStorage, m3: u8, codes: &[(u32, u16)]) {
    for (argument, code) in codes {
        if m3 & 4 != 0 {
            mem.write_u16(0x2_0000 + 2 * u64::from(*argument), *code)
                .unwrap();
        } else {
            mem.write_u8(0x2_0000 + u64::from(*argument), *code as u8)
                .unwrap();
        }
    }
}

#[test]
fn translate_and_test_extended_places_the_function_code_and_its_argument() {
    let text: Vec<u8> = (0x30..0x40).collect();
    let start = 0xFF00_3000;
    // A function code: R2 has it, R1 its argument's address with zeros
    // in bits 0-7, R1 + 1 the bytes from there on.
    assert_eq!(
        parse(TRTE, 0, &text, &[(0x38, 0x22)], (start, 16)),
        (X, 1, 0x3008, 8, 0x22)
    );
    assert_eq!(
        parse(TRTE, 0, &text, &[(0x30, 0x55)], (start, 16)),
        (X, 1, 0x3000, 16, 0x55)
    );
    // None: R1 past the operand, R1 + 1 and R2 zero.
    assert_eq!(
        parse(TRTE, 0, &text, &[], (start, 16)),
        (X, 0, 0x3010, 0, 0)
    );
    assert_eq!(
        parse(TRTE, 0, &text, &[(0x3F, 0x66)], (start, 15)),
        (X, 0, 0x300F, 0, 0)
    );
    // The reverse form goes from R1 to the left.
    assert_eq!(
        parse(TRTRE, 0, &text, &[(0x38, 0x22)], (0xFF00_300F, 16)),
        (X, 1, 0x3008, 9, 0x22)
    );
    assert_eq!(
        parse(TRTRE, 0, &text, &[(0x33, 0x33), (0x3A, 0x44)], (0x300F, 16)),
        (X, 1, 0x300A, 11, 0x44)
    );
    assert_eq!(
        parse(TRTRE, 0, &text, &[], (0xFF00_300F, 16)),
        (X, 0, 0x2FFF, 0, 0)
    );
    // The M3 field: F, function codes of two bytes; A, argument
    // characters of two bytes, for the reverse form designated by the
    // left one; L, no function code for a character above 255; bit 3
    // is ignored.
    assert_eq!(
        parse(TRTE, 4, &text, &[(0x38, 0x1234)], (start, 16)),
        (X, 1, 0x3008, 8, 0x1234)
    );
    assert_eq!(
        parse(TRTE, 4, &text, &[(0x38, 0x1200)], (start, 16)),
        (X, 1, 0x3008, 8, 0x1200)
    );
    assert_eq!(
        parse(TRTE, 8, &text, &[(0x3839, 0x22)], (start, 16)),
        (X, 1, 0x3008, 8, 0x22)
    );
    assert_eq!(
        parse(TRTE, 8, &text, &[(0x3938, 0x22)], (start, 16)),
        (X, 0, 0x3010, 0, 0)
    );
    assert_eq!(
        parse(TRTRE, 8, &text, &[(0x3839, 0x22)], (0x300E, 16)),
        (X, 1, 0x3008, 10, 0x22)
    );
    assert_eq!(
        parse(TRTRE, 8, &text, &[], (0x300E, 16)),
        (X, 0, 0x2FFE, 0, 0)
    );
    assert_eq!(
        parse(TRTE, 12, &text, &[(0x3839, 0x1234)], (start, 16)),
        (X, 1, 0x3008, 8, 0x1234)
    );
    let wide = [0x00, 0x41, 0x01, 0x42, 0x00, 0x43, 0xFF, 0x44, 0x00, 0x45];
    let codes = [(0x0142, 0x31), (0xFF44, 0x32)];
    assert_eq!(
        parse(TRTE, 8, &wide, &codes, (start, 10)),
        (X, 1, 0x3002, 8, 0x31)
    );
    assert_eq!(
        parse(TRTE, 10, &wide, &codes, (start, 10)),
        (X, 0, 0x300A, 0, 0)
    );
    assert_eq!(
        parse(
            TRTE,
            15,
            &wide,
            &[(0x43, 0x1235), (0x0142, 0x31)],
            (start, 10)
        ),
        (X, 1, 0x3004, 6, 0x1235)
    );
    assert_eq!(
        parse(TRTE, 3, &text, &[(0x38, 0x22)], (start, 16)),
        (X, 1, 0x3008, 8, 0x22)
    );
}

#[test]
fn what_translate_and_test_extended_specifies() {
    let text: Vec<u8> = (0x30..0x40).collect();
    for op in [TRTE, TRTRE] {
        // "The R1 field ... must designate an even-numbered register",
        // and with the A bit the length "must specify an even number of
        // bytes".
        let (cpu, mem, step) = exec(&rre(op, 0, 3, 5), |cpu, _| {
            (cpu.gpr[1], cpu.gpr[3], cpu.gpr[4]) = (0x00F0_0000, 0x00F2_0000, 16);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
        assert_eq!(cpu.gpr[5], 0);
        for m3 in [8, 12, 10] {
            for length in [15, 1] {
                let (step, _, r2, r3, r4) = parse(op, m3, &text, &[], (0x3000, length));
                assert_eq!(step, Step::ProgramInterruption(P::Specification));
                assert_eq!((r2, r3, r4), (0x3000, length, 0xCC44_4444));
            }
        }
        // Without the A bit any length.
        assert_eq!(parse(op, 2, &text, &[], (0x3008, 7)).1, 0);
    }
}

#[test]
fn the_registers_of_translate_and_test_extended_may_be_one() {
    let text: Vec<u8> = (0x30..0x40).collect();
    let run = |r1: u8, r2: u8, codes: &[(u32, u16)], length: u32| {
        let (cpu, _, step) = exec(&rre(TRTE, 0, r1, r2), |cpu, mem| {
            table(mem, 0, codes);
            mem.write(0x3000, &text).unwrap();
            cpu.gpr[1] = 0x2_0000;
            (cpu.gpr[2], cpu.gpr[3]) = (0xFF00_3000, length);
            cpu.gpr[4] = 0xCC44_4444;
        });
        assert_eq!(step, Step::Executed);
        (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2], cpu.gpr[3])
    };
    // "When the R2 field designates the same register as register R1,
    // the updated first-operand address is placed in the register",
    // and with R1 + 1 the length.
    assert_eq!(run(2, 2, &[(0x38, 0x22)], 16), (1, 0x2_0000, 0x3008, 8));
    assert_eq!(run(2, 3, &[(0x38, 0x22)], 16), (1, 0x2_0000, 0x3008, 8));
    assert_eq!(run(2, 2, &[], 16), (0, 0x2_0000, 0x3010, 0));
    assert_eq!(run(2, 3, &[], 16), (0, 0x2_0000, 0x3010, 0));
    assert_eq!(run(2, 2, &[], 0), (0, 0x2_0000, 0xFF00_3000, 0));
    // R2 is the table's register.
    assert_eq!(run(2, 1, &[(0x38, 0x22)], 16), (1, 0x22, 0x3008, 8));
    assert_eq!(run(2, 1, &[], 16), (0, 0, 0x3010, 0));
    // R1 is register 0, and R1 + 1 the table's: the length is the
    // table's address.
    let (cpu, _, step) = exec(&rre(TRTE, 0, 0, 4), |cpu, mem| {
        mem.write(0x3000, &text).unwrap();
        mem.write_u8(0x2_0000 + 0x38, 0x22).unwrap();
        (cpu.gpr[0], cpu.gpr[1]) = (0x3000, 0x2_0000);
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.gpr[0], cpu.gpr[1], cpu.gpr[4]),
        (Step::Executed, 1, 0x3008, 0x1_FFF8, 0x22)
    );
}

#[test]
fn the_function_code_table_is_on_a_doubleword_boundary_and_checked_whole() {
    let text: Vec<u8> = (0x30..0x40).collect();
    // "The function-code table is treated as being on a doubleword
    // boundary": bits 29-31 of general register 1 are ignored, and
    // bits 0-7 are no part of the address.
    for gr1 in [0x2_0001u32, 0x2_0007, 0xFF02_0000, 0xFF02_0005] {
        let (cpu, _, step) = exec(&rre(TRTE, 0, 2, 4), |cpu, mem| {
            table(mem, 0, &[(0x38, 0x22)]);
            mem.write(0x3000, &text).unwrap();
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (gr1, 0x3000, 16);
        });
        assert_eq!(
            (step, cpu.psw.cc, cpu.gpr[2]),
            (Step::Executed, 1, 0x3008),
            "{gr1:X}"
        );
        assert_eq!(cpu.gpr[1], gr1);
    }
    // All of the table is checked before the first operand is looked
    // at, of the size that the M3 field gives it (Figure 7-366): a
    // table that ends with the storage, and one a doubleword further.
    // The first operand is two bytes of zeros.
    for op in [TRTE, TRTRE] {
        for (m3, size) in [
            (0u8, 0x100u32),
            (4, 0x200),
            (8, 0x1_0000),
            (12, 0x2_0000),
            (10, 0x100),
            (14, 0x200),
            (2, 0x100),
            (6, 0x200),
        ] {
            let run = |table: u32| {
                exec(&rre(op, m3, 2, 4), |cpu, _| {
                    (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (table, 0x3000, 2);
                    cpu.gpr[4] = 0xCC44_4444;
                    cpu.psw.cc = 2;
                })
            };
            let (cpu, _, step) = run(0x4_0000 - size);
            assert_eq!(step, Step::Executed, "{op:02X} {m3}");
            assert_ne!(cpu.psw.cc, 2);
            let (cpu, mem, step) = run(0x4_0000 - size + 8);
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Addressing),
                "{op:02X} {m3}"
            );
            assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
            assert_eq!(
                (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]),
                (0x3000, 2, 0xCC44_4444)
            );
            assert_eq!(old_cc(&mem), 2);
        }
    }
    // The table before the operand: a table protected against fetching
    // and an operand beyond the storage.
    let (_, _, step) = exec(&rre(TRTE, 0, 2, 4), |cpu, mem| {
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, 0x00F0_0000, 4);
        mem.set_key(0x2_0000, StorageKey::from_byte(0x28)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // Every block of the table is referenced: 64K bytes with the A bit.
    let (_, mem, step) = exec(&rre(TRTE, 8, 2, 4), |cpu, _| {
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, 0x3000, 2);
    });
    assert_eq!(step, Step::Executed);
    let key = |at: u64| mem.key(at).unwrap().to_byte();
    assert_eq!(
        (key(0x2_0000), key(0x2_8000), key(0x2_F800), key(0x3_0000)),
        (4, 4, 4, 0)
    );
}

#[test]
fn a_first_operand_of_length_zero_accesses_nothing() {
    for op in [TRTE, TRTRE] {
        // The operand and the table beyond the storage. R2 is set "as
        // though a function code of zero was selected"; R1 stays, bits
        // 0-7 too.
        let (cpu, _, step) = exec(&rre(op, 0, 2, 4), |cpu, _| {
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x00F0_0000, 0xFFF2_0000, 0);
            cpu.gpr[4] = 0xCC44_4444;
            cpu.psw.cc = 2;
        });
        assert_eq!(
            (step, cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]),
            (Step::Executed, 0, 0xFFF2_0000, 0, 0),
            "{op:02X}"
        );
    }
}

#[test]
fn translate_and_test_extended_ends_an_execution_with_its_block_of_2k() {
    // Bytes X'41' from X'3000' on, without a function code: one
    // execution processes the characters that begin in the block of
    // its first one, and R2 stays at condition code 3.
    let run = |op: u8, m3: u8, at: u32, length: u32, code: Option<u64>| {
        let (mut cpu, mem) = machine();
        mem.write(0x1000, &rre(op, m3, 2, 4)).unwrap();
        mem.write(0x3000, &[0x41; 0x2000]).unwrap();
        if let Some(code) = code {
            mem.write_u8(code, 0x42).unwrap();
            mem.write_u8(0x2_0042, 0x55).unwrap();
        }
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, 0xFF00_0000 | at, length);
        cpu.gpr[4] = 0xCC44_4444;
        let mut ends = Vec::new();
        loop {
            cpu.psw.address = 0x1000;
            assert_eq!(cpu.step(&mem), Step::Executed);
            ends.push((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]));
            if cpu.psw.cc != 3 {
                return ends;
            }
        }
    };
    let kept = 0xCC44_4444;
    assert_eq!(
        run(TRTE, 0, 0x3000, 0x1000, None),
        [(3, 0x3800, 0x800, kept), (0, 0x4000, 0, 0)]
    );
    assert_eq!(
        run(TRTE, 0, 0x37FF, 0x802, None),
        [
            (3, 0x3800, 0x801, kept),
            (3, 0x4000, 1, kept),
            (0, 0x4001, 0, 0)
        ]
    );
    // An operand that ends with the block: 0.
    assert_eq!(run(TRTE, 0, 0x37F0, 16, None), [(0, 0x3800, 0, 0)]);
    // A function code in the block's last byte, and right behind it.
    assert_eq!(
        run(TRTE, 0, 0x37F0, 32, Some(0x37FF)),
        [(1, 0x37FF, 17, 0x55)]
    );
    assert_eq!(
        run(TRTE, 0, 0x37F0, 32, Some(0x3800)),
        [(3, 0x3800, 16, kept), (1, 0x3800, 16, 0x55)]
    );
    // A character of two bytes across the block's end belongs to the
    // block of its first byte.
    assert_eq!(
        run(TRTE, 8, 0x37FF, 0x804, None),
        [
            (3, 0x3801, 0x802, kept),
            (3, 0x4001, 2, kept),
            (0, 0x4003, 0, 0)
        ]
    );
    // The reverse form: down to the block's first character.
    assert_eq!(
        run(TRTRE, 0, 0x3FFF, 0x1000, None),
        [(3, 0x37FF, 0x800, kept), (0, 0x2FFF, 0, 0)]
    );
    assert_eq!(
        run(TRTRE, 0, 0x3800, 3, None),
        [(3, 0x37FF, 2, kept), (0, 0x37FD, 0, 0)]
    );
    assert_eq!(run(TRTRE, 0, 0x380F, 16, None), [(0, 0x37FF, 0, 0)]);
    assert_eq!(
        run(TRTRE, 0, 0x380F, 32, Some(0x37FF)),
        [(3, 0x37FF, 16, kept), (1, 0x37FF, 16, 0x55)]
    );
    assert_eq!(
        run(TRTRE, 8, 0x3FFD, 0x1000, None),
        [
            (3, 0x37FF, 0x802, kept),
            (3, 0x2FFF, 2, kept),
            (0, 0x2FFD, 0, 0)
        ]
    );
}

#[test]
fn an_operand_that_cannot_be_accessed_places_nothing() {
    // The fourth character of two bytes is cut by the storage's end.
    for (op, at) in [(TRTE, 0x0003_FFF9u32), (TRTRE, 0x0003_FFFF)] {
        let (cpu, mem, step) = exec(&rre(op, 8, 2, 4), |cpu, _| {
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, at, 16);
            cpu.gpr[4] = 0xCC44_4444;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
        assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]), (at, 16, 0xCC44_4444));
        assert_eq!(old_cc(&mem), 2);
    }
    // TRTRE below location 0: at the top of storage.
    let (cpu, _, step) = exec(&rre(TRTRE, 0, 2, 4), |cpu, _| {
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, 3, 16);
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 3));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x00FF_FFFF, 12));
}

#[test]
fn what_they_store_and_place_are_per_events() {
    // CR9 and the storage area for a step with the PER mask on.
    let per = |text: Vec<u8>, cr9: u32, area: (u32, u32), source: &[u8], room: u32| {
        exec(&text, |cpu, mem| {
            operands(cpu, mem, source, room);
            mem.write(0x3100, &halves(&[0x41, 0x42, 0x43])).unwrap();
            mem.write_u8(0x2_0000 + 0x38, 0x22).unwrap();
            mem.write(0x3200, &(0x30..0x40).collect::<Vec<u8>>())
                .unwrap();
            (cpu.gpr[0], cpu.gpr[6], cpu.gpr[7]) = (0x43, 0x3106, 0x3100);
            (cpu.gpr[1], cpu.gpr[8], cpu.gpr[9]) = (0x2_0000, 0x3200, 16);
            (cpu.gpr[12], cpu.gpr[13]) = (0x3200, 0x2_0000);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    let event = |mem: &MainStorage, kind: u16| {
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, kind);
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
    };
    // Storage alteration (CR9 bit 2) for what a conversion stores in
    // the storage area; the instruction is completed.
    for (op, source) in [
        (CU14, vec![0x41, 0x42]),
        (CU24, halves(&[0x41, 0x42])),
        (CU42, words(&[0x1_F600])),
        (CU41, words(&[0x1_F600])),
    ] {
        let text = rre(op, 0, 2, 4).to_vec();
        let (cpu, mem, step) = per(text.clone(), 0x2000_0000, (0x5003, 0x5003), &source, 0x40);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        event(&mem, 0x2);
        assert_eq!(cpu.gpr[5], 0);
        // Not beside what it stores.
        let (_, _, step) = per(text, 0x2000_0000, (0x5020, 0x5030), &source, 0x40);
        assert_eq!(step, X, "{op:02X}");
    }
    // CU14 accesses the first byte of a first operand that has one for
    // a store before it looks at anything: an alteration also when
    // nothing is stored. With the interruption the condition code is
    // the instruction's.
    for (source, room, cc) in [
        (vec![0x80], 0x40, 2),
        (vec![0xE2, 0x82], 0x40, 0),
        (vec![], 4, 0),
    ] {
        let text = rre(CU14, 0, 2, 4).to_vec();
        let (_, mem, step) = per(text.clone(), 0x2000_0000, (0x5000, 0x5000), &source, room);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{source:02X?}");
        event(&mem, 0x2);
        assert_eq!(old_cc(&mem), cc);
        let (_, _, step) = per(text, 0x2000_0000, (0x5001, 0x5003), &source, room);
        assert_eq!(step, X, "{source:02X?}");
    }
    // Not of a first operand of length zero, and not by the others.
    let text = rre(CU14, 0, 2, 4).to_vec();
    let (_, _, step) = per(text, 0x2000_0000, (0x5000, 0x5000), &[0x41], 0);
    assert_eq!(step, X);
    let text = rre(CU24, 0, 2, 4).to_vec();
    let (_, _, step) = per(
        text,
        0x2000_0000,
        (0x5000, 0x5000),
        &halves(&[0xD800]),
        0x40,
    );
    assert_eq!(step, X);
    // SRSTU, TRTR, TRTE and TRTRE store nothing.
    for text in [
        rre(SRSTU, 0, 6, 7).to_vec(),
        trtr(15, 12, 0x00F, 13, 0).to_vec(),
        rre(TRTE, 0, 8, 10).to_vec(),
        rre(TRTRE, 0, 8, 10).to_vec(),
    ] {
        let (_, _, step) = per(text.clone(), 0x2000_0000, (0, 0x00FF_FFFF), &[], 0);
        assert_eq!(step, X, "{text:02X?}");
    }
    // General-register alteration (CR9 bit 3) for each register that
    // an instruction places a value in, by the general rule of
    // GA22-7000-10, p. 4-20.
    let registers = |text: Vec<u8>, altered: &[usize], source: &[u8]| {
        for register in 0..16 {
            let cr9 = 0x1000_0000 | 0x8000 >> register;
            let (_, mem, step) = per(text.clone(), cr9, (0, 0), source, 0x40);
            if altered.contains(&register) {
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Per),
                    "{text:02X?} {register}"
                );
                event(&mem, 0x1);
            } else {
                assert_eq!(step, X, "{text:02X?} {register}");
            }
        }
    };
    // A conversion's two pairs, when a character is converted.
    registers(rre(CU14, 0, 2, 4).to_vec(), &[2, 3, 4, 5], &[0x41]);
    registers(rre(CU42, 0, 2, 4).to_vec(), &[2, 3, 4, 5], &words(&[0x41]));
    registers(rre(CU42, 0, 2, 4).to_vec(), &[], &words(&[0xD800]));
    // SRSTU's R1 when the character is found.
    registers(rre(SRSTU, 0, 6, 7).to_vec(), &[6], &[]);
    // General registers 1 and 2 of TRTR for a function byte.
    registers(trtr(15, 12, 0x00F, 13, 0).to_vec(), &[1, 2], &[]);
    registers(trtr(15, 12, 0x00F, 12, 0).to_vec(), &[], &[]);
    // R1, R1 + 1 and R2 of TRTE and TRTRE.
    registers(rre(TRTE, 0, 8, 10).to_vec(), &[8, 9, 10], &[]);
    registers(rre(TRTRE, 0, 8, 10).to_vec(), &[8, 9, 10], &[]);
}

/// One of each of the eight.
fn all() -> Vec<(Vec<u8>, &'static str)> {
    let mut all: Vec<(Vec<u8>, &str)> = [CU14, CU24, CU41, CU42, SRSTU]
        .iter()
        .map(|&op| (rre(op, 0, 2, 4).to_vec(), ETF3))
        .collect();
    all.push((trtr(3, 9, 0, 9, 0x100).to_vec(), ETF3));
    all.push((rre(TRTE, 0, 2, 4).to_vec(), PARSING));
    all.push((rre(TRTRE, 0, 2, 4).to_vec(), PARSING));
    assert_eq!(all.len(), 8);
    all
}

#[test]
fn all_of_them_in_the_problem_state() {
    // None is privileged.
    for (text, _) in all() {
        let (_, _, step) = exec(&text, |cpu, _| {
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4]) = (0x2_0000, 0x5000, 0x3000);
            cpu.gpr[9] = 0x3000;
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_its_facility_each_is_an_operation_exception() {
    for (text, own) in all() {
        // On an S/370 with the standard facilities, and with the other
        // of the two facilities alone.
        for other in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if other {
                    cpu.facilities
                        .insert(facility(if own == ETF3 { PARSING } else { ETF3 }));
                }
                (cpu.gpr[2], cpu.gpr[3]) = (0xFF00_5000, 8);
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0xFF00_5000, 8));
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (own, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
        // With its own facility alone it is executed.
        let (_, _, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(own));
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4]) = (0x2_0000, 0x5000, 0x3000);
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // What X'B9' has between and beside them is not in the catalogue:
    // an operation exception, and nothing for the operator.
    for op in [0xAF, 0xB4, 0xB8, 0xBC, 0xC0] {
        let (cpu, mem, step) = exec(&rre(op, 0, 2, 4), |_, _| {});
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{op:02X}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0001);
        assert!(cpu.not_installed.is_none(), "{op:02X}");
    }
}
