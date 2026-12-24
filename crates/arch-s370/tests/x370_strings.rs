//! The instructions beyond S/370 that work through storage operands of
//! any length: CLST, MVST and SRST of the string-instruction facility,
//! CLCLE and MVCLE of the compare-and-move-extended facility, CKSM of
//! the checksum facility (SA22-7832-12, chapter 7), and TRE, CUUTF and
//! CUTFU of extended-translation facility 1 (SA22-7201-06 for the two
//! conversions), on an S/370's registers of 32 bits and addresses of 24.
//!
//! What each instruction means is tested in `ferrite_arch::strings`;
//! here are the decoding, the registers, how much one execution
//! processes, the exceptions, EXECUTE, PER and the facilities. The
//! amounts and the other model choices are those measured on
//! Hercules.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const STRING: &str = "string-instruction";
const LONG: &str = "compare-and-move-extended";
const CHECKSUM: &str = "checksum";
const TRANSLATION: &str = "extended-translation-1";

/// Two areas for operands, and the size of storage: an access at or
/// beyond it is an addressing exception.
const A: u32 = 0x4000;
const B: u32 = 0xA000;
const END: u32 = 0x1_0000;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// four facilities; a program interruption leads to a disabled wait at
/// X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(u64::from(END));
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in [STRING, LONG, CHECKSUM, TRANSLATION] {
        cpu.facilities.insert(facility(id));
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    (cpu, mem)
}

/// What a test sets before the step.
type Setup = fn(&mut Cpu, &MainStorage);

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

/// `text` at X'1000' executed again and again while it ends with
/// condition code 3, at most `rounds` times: the condition code and the
/// registers after each execution.
fn rounds(
    text: &[u8],
    rounds: usize,
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Vec<(u8, [u32; 16])>, MainStorage) {
    let (mut cpu, mem) = machine();
    mem.write(0x1000, text).unwrap();
    setup(&mut cpu, &mem);
    let mut seen = Vec::new();
    for _ in 0..rounds {
        cpu.psw.address = 0x1000;
        assert_eq!(cpu.step(&mem), Step::Executed);
        seen.push((cpu.psw.cc, std::array::from_fn(|r| cpu.gpr[r])));
        if cpu.psw.cc != 3 {
            break;
        }
    }
    (seen, mem)
}

/// The amounts by which a register grew from execution to execution.
fn steps(seen: &[(u8, [u32; 16])], r: usize, start: u32) -> Vec<u32> {
    let mut before = start;
    seen.iter()
        .map(|(_, gpr)| {
            let d = gpr[r].wrapping_sub(before);
            before = gpr[r];
            d
        })
        .collect()
}

fn rre(op: u16, r1: u8, r2: u8) -> [u8; 4] {
    [(op >> 8) as u8, op as u8, 0, r1 << 4 | r2]
}

fn rs(op: u8, r1: u8, r3: u8, b2: u8, d2: u16) -> [u8; 4] {
    [op, r1 << 4 | r3, b2 << 4 | (d2 >> 8) as u8, d2 as u8]
}

const CLST: u16 = 0xB25D;
const MVST: u16 = 0xB255;
const SRST: u16 = 0xB25E;
const CKSM: u16 = 0xB241;
const TRE: u16 = 0xB2A5;
const CUUTF: u16 = 0xB2A6;
const CUTFU: u16 = 0xB2A7;
const MVCLE: u8 = 0xA8;
const CLCLE: u8 = 0xA9;

/// Bits 0-7 of an address register: no part of the address.
const HIGH: u32 = 0xAB00_0000;

fn fill(mem: &MainStorage, at: u32, len: usize, byte: u8) {
    mem.write(u64::from(at), &vec![byte; len]).unwrap();
}

fn bytes(mem: &MainStorage, at: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(at), &mut b).unwrap();
    b
}

/// The PSW key 2, and every block of 2K bytes of storage with key 2,
/// but the block at `other` with `key`.
fn keys(cpu: &mut Cpu, mem: &MainStorage, other: u32, key: u8) {
    cpu.psw.key = 2;
    for block in (0..END).step_by(0x800) {
        mem.set_key(u64::from(block), StorageKey::from_byte(0x20))
            .unwrap();
    }
    mem.set_key(u64::from(other), StorageKey::from_byte(key))
        .unwrap();
}

#[test]
fn compare_logical_string() {
    let clst = |r0: u32, a: &[u8], b: &[u8]| {
        exec(&rre(CLST, 1, 2), |cpu, mem| {
            cpu.gpr[0] = r0;
            cpu.gpr[1] = HIGH | A;
            cpu.gpr[2] = HIGH | B;
            mem.write(u64::from(A), a).unwrap();
            mem.write(u64::from(B), b).unwrap();
        })
    };
    // Unequal bytes: the first operand low or high, the registers at the
    // unequal bytes with zeros in bits 0-7.
    let (cpu, _, step) = clst(0, b"ABCD\0", b"ABXD\0");
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, A + 2, B + 2));
    let (cpu, _, _) = clst(0, b"ABXD\0", b"ABCD\0");
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (2, A + 2, B + 2));
    // Both end together: equal, and the registers remain unchanged, their
    // bits 0-7 too.
    let (cpu, _, _) = clst(0, b"ABC\0", b"ABC\0");
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
        (0, HIGH | A, HIGH | B)
    );
    // The operand that ends first is low, also with an ending character
    // above the other's byte.
    let (cpu, _, _) = clst(0x7F, b"AB\x7F", b"ABC\x7F");
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, A + 2, B + 2));
    let (cpu, _, _) = clst(0x7F, b"ABC\x7F", b"AB\x7F");
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (2, A + 2, B + 2));
    // Bits 0-23 of general register 0 must be zeros.
    for r0 in [0x100, 0x8000_0000, 0x00FF_FF00] {
        let (cpu, mem, step) = clst(r0, b"A\0", b"B\0");
        assert_eq!(step, Step::ProgramInterruption(P::Specification), "{r0:X}");
        assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0006);
        assert_eq!(cpu.gpr[1], HIGH | A);
    }
    // R1 is 0: general register 0 is the first operand's address and has
    // the ending character. Location X'41' has a zero, the second
    // operand ends at once: the first is high.
    let (cpu, _, step) = exec(&rre(CLST, 0, 2), |cpu, mem| {
        cpu.gpr[0] = 0x41;
        cpu.gpr[2] = HIGH | B;
        mem.write_u8(u64::from(B), 0x41).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[0], cpu.gpr[2]), (2, 0x41, B));
}

#[test]
fn compare_logical_string_ends_at_a_block_of_either_operand_after_256_bytes() {
    // Equal bytes without an end: condition code 3 at the end of the
    // block of 2K bytes that comes first, but not before 256 bytes.
    for (o1, o2, expected) in [
        (0, 0, [0x800, 0x800, 0x800, 0x800]),
        (0x10, 0, [0x7F0, 0x100, 0x700, 0x100]),
        (0xF00, 0x123, [0x100, 0x5DD, 0x223, 0x5DD]),
        (0xFFF, 0xFFE, [0x100, 0x701, 0x100, 0x700]),
        (0x801, 0x400, [0x400, 0x3FF, 0x401, 0x3FF]),
    ] {
        let (seen, _) = rounds(&rre(CLST, 1, 2), 4, |cpu, mem| {
            fill(mem, A, 0x3000, 0x41);
            fill(mem, B, 0x3000, 0x41);
            cpu.gpr[1] = HIGH | (A + o1);
            cpu.gpr[2] = B + o2;
        });
        assert!(seen.iter().all(|(cc, _)| *cc == 3));
        assert_eq!(steps(&seen, 1, A + o1), expected, "{o1:X} {o2:X}");
        assert_eq!(steps(&seen, 2, B + o2), expected, "{o1:X} {o2:X}");
    }
    // Only what is examined is accessed: an inequality before the end of
    // storage, and then the 256 bytes that reach beyond it, which leave
    // the registers as they were.
    let near = END - 0x10;
    let (cpu, _, step) = exec(&rre(CLST, 1, 2), |cpu, mem| {
        fill(mem, near, 0x10, 0x41);
        fill(mem, B, 0x200, 0x41);
        mem.write_u8(u64::from(B) + 15, 0x42).unwrap();
        cpu.gpr[1] = near;
        cpu.gpr[2] = B;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, END - 1, B + 15));
    let (cpu, mem, step) = exec(&rre(CLST, 1, 2), |cpu, mem| {
        fill(mem, near, 0x10, 0x41);
        fill(mem, B, 0x200, 0x41);
        cpu.gpr[1] = near;
        cpu.gpr[2] = B;
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[1], cpu.gpr[2]), (near, B));
    // The old PSW has the condition code and the address after CLST.
    assert_eq!(mem.read_u64(40).unwrap(), 0x0008_2000_0000_1004);
}

#[test]
fn move_string() {
    // The string with its ending character; R1 gets the address of the
    // ending character in the first operand, R2 remains unchanged.
    let (cpu, mem, step) = exec(&rre(MVST, 1, 2), |cpu, mem| {
        cpu.gpr[0] = 0x7F;
        cpu.gpr[1] = HIGH | A;
        cpu.gpr[2] = HIGH | B;
        fill(mem, A, 8, 0xEE);
        mem.write(u64::from(B), b"ABCD\x7FXYZ").unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, A + 4, HIGH | B));
    assert_eq!(bytes(&mem, A, 8), b"ABCD\x7F\xEE\xEE\xEE");
    // The ending character first: it alone is moved.
    let (cpu, mem, _) = exec(&rre(MVST, 1, 2), |cpu, mem| {
        cpu.gpr[1] = HIGH | A;
        cpu.gpr[2] = B;
        fill(mem, A, 2, 0xEE);
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[1]), (1, A));
    assert_eq!(bytes(&mem, A, 2), [0x00, 0xEE]);
    // No end: condition code 3 at the end of the block of 2K bytes that
    // comes first, be it after one byte, with the next bytes' addresses.
    for (o1, o2, expected) in [
        (0, 0, [0x800, 0x800, 0x800, 0x800]),
        (0x10, 0, [0x7F0, 0x10, 0x7F0, 0x10]),
        (0xFFF, 0xFFE, [1, 1, 0x7FF, 1]),
        (0x7FF, 0, [1, 0x7FF, 1, 0x7FF]),
    ] {
        let (seen, mem) = rounds(&rre(MVST, 1, 2), 4, |cpu, mem| {
            fill(mem, B, 0x3000, 0x41);
            cpu.gpr[1] = HIGH | (A + o1);
            cpu.gpr[2] = HIGH | (B + o2);
        });
        assert!(seen.iter().all(|(cc, _)| *cc == 3));
        assert_eq!(steps(&seen, 1, A + o1), expected, "{o1:X} {o2:X}");
        assert_eq!(steps(&seen, 2, B + o2), expected, "{o1:X} {o2:X}");
        let moved: u32 = expected.iter().sum();
        assert_eq!(
            bytes(&mem, A + o1, moved as usize + 1),
            [vec![0x41; moved as usize], vec![0]].concat()
        );
    }
    // An overlap is not looked for: the byte moved is moved on, and the
    // ending character is never seen.
    let (cpu, mem, _) = exec(&rre(MVST, 1, 2), |cpu, mem| {
        cpu.gpr[1] = A + 1;
        cpu.gpr[2] = A;
        mem.write(u64::from(A), &[1, 2, 3, 0, 9]).unwrap();
    });
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
        (3, A + 0x800, A + 0x7FF)
    );
    assert_eq!(bytes(&mem, A, 6), [1; 6]);
    for r0 in [0x100, 0xFFFF_FF00] {
        let (_, mem, step) = exec(&rre(MVST, 1, 2), |cpu, _| {
            cpu.gpr[0] = r0;
            cpu.gpr[1] = A;
            cpu.gpr[2] = B;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(bytes(&mem, A, 1), [0]);
    }
    // The first operand is checked for the store before the second is
    // fetched: a first operand in a block of another key, a second
    // beyond storage.
    let (_, _, step) = exec(&rre(MVST, 1, 2), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        cpu.gpr[1] = A;
        cpu.gpr[2] = END;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // An execution ends before a block that it may not store in, and the
    // next one is the exception.
    let (seen, mem) = rounds(&rre(MVST, 1, 2), 1, |cpu, mem| {
        keys(cpu, mem, A + 0x800, 0x10);
        fill(mem, B, 0x100, 0x41);
        cpu.gpr[1] = A + 0x7F0;
        cpu.gpr[2] = B;
    });
    assert_eq!(
        (seen[0].0, seen[0].1[1], seen[0].1[2]),
        (3, A + 0x800, B + 0x10)
    );
    assert_eq!(
        bytes(&mem, A + 0x7F0, 0x11),
        [vec![0x41; 0x10], vec![0]].concat()
    );
}

#[test]
fn search_string() {
    let srst = |r0: u32, end: u32, start: u32| {
        exec(&rre(SRST, 1, 2), |cpu, mem| {
            cpu.gpr[0] = r0;
            cpu.gpr[1] = end;
            cpu.gpr[2] = start;
            mem.write(u64::from(A), b"ABCDEFGH").unwrap();
        })
    };
    // Found: R1 gets the character's address, R2 remains unchanged.
    let (cpu, _, step) = srst(0x44, HIGH | (A + 8), HIGH | A);
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, A + 3, HIGH | A));
    let (cpu, _, _) = srst(0x41, A + 8, A);
    assert_eq!((cpu.psw.cc, cpu.gpr[1]), (1, A));
    // Not found before the end: the registers remain unchanged.
    let (cpu, _, _) = srst(0x44, HIGH | (A + 3), HIGH | A);
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
        (2, HIGH | (A + 3), HIGH | A)
    );
    // R1 and R2 with the same address, whatever their bits 0-7: at once,
    // and without an access, here beyond storage.
    let (cpu, _, step) = srst(0, 0x1200_0000 | END, HIGH | END);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 2);
    for r0 in [0x100, 0x0100_0044] {
        let (_, _, step) = srst(r0, A + 8, A);
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
    }
    // Not found, no end near: condition code 3 at the end of the block
    // of 2K bytes, not before 256 bytes, with the next byte's address in
    // R2; then the end, which leaves R2 where it was.
    for (o, expected) in [
        (0, vec![0x800, 0x800, 0x800, 0x800, 0]),
        (0x10, vec![0x7F0, 0x800, 0x800, 0x800, 0]),
        (0xF00, vec![0x100, 0x800, 0x800, 0x800, 0]),
        (0xFFF, vec![0x100, 0x701, 0x800, 0x800, 0]),
    ] {
        let (seen, _) = rounds(&rre(SRST, 1, 2), 8, |cpu, mem| {
            fill(mem, A, 0x3000, 0x41);
            cpu.gpr[0] = 0x7F;
            cpu.gpr[1] = A + o + 0x2000;
            cpu.gpr[2] = HIGH | (A + o);
        });
        assert_eq!(steps(&seen, 2, A + o), expected, "{o:X}");
        let ccs: Vec<u8> = seen.iter().map(|(cc, _)| *cc).collect();
        assert_eq!(ccs.last(), Some(&2));
        assert!(ccs[..ccs.len() - 1].iter().all(|cc| *cc == 3));
        assert!(seen.iter().all(|(_, gpr)| gpr[1] == A + o + 0x2000));
    }
    // The end exactly where an execution ends: condition code 3 first,
    // and 2 with the next execution. The end within the 256 bytes: 2.
    let (seen, _) = rounds(&rre(SRST, 1, 2), 3, |cpu, _| {
        cpu.gpr[0] = 0x7F;
        cpu.gpr[1] = A + 0x8F0;
        cpu.gpr[2] = A + 0x7F0;
    });
    assert_eq!(
        seen.iter().map(|(cc, g)| (*cc, g[2])).collect::<Vec<_>>(),
        [(3, A + 0x8F0), (2, A + 0x8F0)]
    );
    let (cpu, _, _) = srst(0x7F, A + 0x820, A + 0x7F0);
    assert_eq!((cpu.psw.cc, cpu.gpr[2]), (2, A + 0x7F0));
}

#[test]
fn compare_logical_long_extended() {
    let clcle = |pad: u16, first: (u32, u32), third: (u32, u32), set: fn(&MainStorage)| {
        exec(&rs(CLCLE, 2, 4, 0, pad), |cpu, mem| {
            fill(mem, A, 0x100, 0x41);
            fill(mem, B, 0x100, 0x41);
            set(mem);
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | first.0, first.1);
            (cpu.gpr[4], cpu.gpr[5]) = (HIGH | third.0, third.1);
        })
    };
    let state = |cpu: &Cpu| (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]);
    // Equal: the lengths zero, the addresses after the operands, with
    // zeros in bits 0-7.
    let (cpu, _, step) = clcle(0x40, (A, 0x10), (B, 0x10), |_| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, A + 0x10, 0, B + 0x10, 0));
    // Unequal: at the unequal bytes.
    let low = |mem: &MainStorage| mem.write_u8(u64::from(A) + 4, 0x40).unwrap();
    let (cpu, _, _) = clcle(0x40, (A, 0x10), (B, 0x10), low);
    assert_eq!(state(&cpu), (1, A + 4, 0xC, B + 4, 0xC));
    // The shorter operand is extended with the padding byte, bits 24-31
    // of the second-operand address: unequal with it, the shorter one's
    // length is zero.
    let (cpu, _, _) = clcle(0x40, (A, 0x10), (B, 4), |_| {});
    assert_eq!(state(&cpu), (2, A + 4, 0xC, B + 4, 0));
    let (cpu, _, _) = clcle(0x141, (A, 0x10), (B, 4), |_| {});
    assert_eq!(state(&cpu), (0, A + 0x10, 0, B + 4, 0));
    let high = |mem: &MainStorage| mem.write_u8(u64::from(B) + 8, 0x42).unwrap();
    let (cpu, _, _) = clcle(0x41, (A, 4), (B, 0x10), high);
    assert_eq!(state(&cpu), (1, A + 4, 0, B + 8, 8));
    // The lengths are numbers of 32 bits without a sign.
    let (cpu, _, _) = clcle(0x41, (A, 0x8000_0010), (B, 0x10), |_| {});
    assert_eq!(state(&cpu), (1, A + 0x100, 0x7FFF_FF10, B + 0x10, 0));
    // Both of length zero: equal, and the registers stay, bits 0-7 too.
    let (cpu, _, step) = clcle(0x40, (END, 0), (END, 0), |_| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, HIGH | END, 0, HIGH | END, 0));
    // An operand of length zero is not accessed, here beyond storage.
    let (cpu, _, step) = clcle(0x41, (A, 4), (END, 0), |_| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, A + 4, 0, END & 0x00FF_FFFF, 0));
    // The padding byte with a base register.
    let (cpu, _, _) = exec(&rs(CLCLE, 2, 4, 6, 3), |cpu, mem| {
        fill(mem, A, 4, 0x01);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 4);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0);
        cpu.gpr[6] = 0x1FE;
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[3]), (0, 0));
    // R1 and R3 must be even.
    for (r1, r3) in [(3, 4), (2, 5), (1, 1)] {
        let (cpu, mem, step) = exec(&rs(CLCLE, r1, r3, 0, 0), |cpu, _| cpu.gpr[4] = 7);
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0006);
        assert_eq!(cpu.gpr[4], 7);
    }
    // The same pair for both operands: equal, and the registers change
    // by the bytes compared, once.
    let (cpu, _, _) = exec(&rs(CLCLE, 2, 2, 0, 0), |cpu, _| {
        (cpu.gpr[2], cpu.gpr[3]) = (HIGH | A, 0x10);
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (0, A + 0x10, 0));
    let (cpu, _, _) = exec(&rs(CLCLE, 2, 2, 0, 0), |cpu, _| {
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x800);
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (3, A + 0x700, 0x100));
}

#[test]
fn compare_logical_long_extended_ends_after_1792_bytes() {
    // Wherever the operands are: 1792 bytes of the longer one in an
    // execution, then condition code 3.
    for (o1, o2) in [(0, 0), (0x10, 0), (0xF00, 0x123), (0xFFF, 0xFFE)] {
        let (seen, _) = rounds(&rs(CLCLE, 2, 4, 0, 0x41), 9, |cpu, mem| {
            fill(mem, A, 0x4000, 0x41);
            fill(mem, B, 0x4000, 0x41);
            (cpu.gpr[2], cpu.gpr[3]) = (A + o1, 0x3001);
            (cpu.gpr[4], cpu.gpr[5]) = (B + o2, 0x3001);
        });
        assert_eq!(
            steps(&seen, 2, A + o1),
            [0x700, 0x700, 0x700, 0x700, 0x700, 0x700, 0x601]
        );
        assert_eq!(
            steps(&seen, 5, 0x3001)
                .iter()
                .map(|d| d.wrapping_neg())
                .collect::<Vec<_>>(),
            [0x700, 0x700, 0x700, 0x700, 0x700, 0x700, 0x601]
        );
        assert_eq!(seen.last().unwrap().0, 0);
    }
    // The shorter operand ends within an execution, and the padding goes
    // on.
    let (seen, _) = rounds(&rs(CLCLE, 2, 4, 0, 0x41), 9, |cpu, mem| {
        fill(mem, A, 0x1000, 0x41);
        fill(mem, B, 0x1000, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x1000);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0x800);
    });
    assert_eq!(steps(&seen, 2, A), [0x700, 0x700, 0x200]);
    assert_eq!(steps(&seen, 4, B), [0x700, 0x100, 0]);
    // Operands that end with the 1792nd byte: condition code 3 all the
    // same, and 0 with the next execution, which leaves the registers.
    let (seen, _) = rounds(&rs(CLCLE, 2, 4, 0, 0x41), 9, |cpu, mem| {
        fill(mem, A, 0x700, 0x41);
        fill(mem, B, 0x700, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x700);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0x700);
    });
    assert_eq!(
        seen.iter()
            .map(|(cc, g)| (*cc, g[2], g[3]))
            .collect::<Vec<_>>(),
        [(3, A + 0x700, 0), (0, A + 0x700, 0)]
    );
    // An access that fails within the bytes of an execution leaves the
    // registers; one that the comparison does not reach is not made.
    let near = END - 0x10;
    let (cpu, _, step) = exec(&rs(CLCLE, 2, 4, 0, 0), |cpu, mem| {
        fill(mem, near, 0x10, 0x41);
        fill(mem, B, 0x100, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (near, 0x100);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0x100);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[5]), (near, 0x100, 0x100));
    let (cpu, _, step) = exec(&rs(CLCLE, 2, 4, 0, 0), |cpu, mem| {
        fill(mem, near, 0x10, 0x41);
        fill(mem, B, 0x100, 0x41);
        mem.write_u8(u64::from(B) + 15, 0x40).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (near, 0x100);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0x100);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (2, END - 1, 0xF1));
}

#[test]
fn move_long_extended() {
    let mvcle = |pad: u16, first: (u32, u32), third: (u32, u32)| {
        exec(&rs(MVCLE, 2, 4, 0, pad), |cpu, mem| {
            fill(mem, A, 0x18, 0x41);
            mem.write(u64::from(B), &(0..16).collect::<Vec<u8>>())
                .unwrap();
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | first.0, first.1);
            (cpu.gpr[4], cpu.gpr[5]) = (HIGH | third.0, third.1);
        })
    };
    let state = |cpu: &Cpu| (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]);
    // Equal lengths.
    let (cpu, mem, step) = mvcle(0xEE, (A, 0x10), (B, 0x10));
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, A + 0x10, 0, B + 0x10, 0));
    assert_eq!(
        bytes(&mem, A, 0x12),
        [(0..16).collect::<Vec<u8>>(), vec![0x41; 2]].concat()
    );
    // The first operand longer: padding; R3 and R3+1 at the end of the
    // third operand.
    let (cpu, mem, _) = mvcle(0x1EE, (A, 0x10), (B, 4));
    assert_eq!(state(&cpu), (2, A + 0x10, 0, B + 4, 0));
    assert_eq!(
        bytes(&mem, A, 0x12),
        [vec![0, 1, 2, 3], vec![0xEE; 12], vec![0x41; 2]].concat()
    );
    // The first operand shorter: the rest of the third stays.
    let (cpu, mem, _) = mvcle(0xEE, (A, 4), (B, 0x10));
    assert_eq!(state(&cpu), (1, A + 4, 0, B + 4, 0xC));
    assert_eq!(bytes(&mem, A, 6), [0, 1, 2, 3, 0x41, 0x41]);
    // A third operand of length zero is not accessed, here beyond
    // storage: padding alone.
    let (cpu, mem, step) = mvcle(0xEE, (A, 4), (END, 0));
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (2, A + 4, 0, END & 0x00FF_FFFF, 0));
    assert_eq!(bytes(&mem, A, 5), [0xEE, 0xEE, 0xEE, 0xEE, 0x41]);
    // Nothing to store: the lengths are compared, the registers stay
    // with their bits 0-7, and nothing is accessed.
    let (cpu, _, step) = mvcle(0xEE, (END, 0), (END, 0x10));
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (1, HIGH | END, 0, HIGH | END, 0x10));
    let (cpu, _, _) = mvcle(0xEE, (END, 0), (END, 0));
    assert_eq!(state(&cpu), (0, HIGH | END, 0, HIGH | END, 0));
    // The part of the third operand beyond the first's length is not
    // accessed either.
    let (cpu, _, step) = mvcle(0xEE, (A, 8), (END - 8, 0x100));
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (1, A + 8, 0, END & 0x00FF_FFFF, 0xF8));
    // An overlap is not looked for: forward a byte at a time.
    let (cpu, mem, _) = exec(&rs(MVCLE, 2, 4, 0, 0), |cpu, mem| {
        mem.write(u64::from(A), &(1..=20).collect::<Vec<u8>>())
            .unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A + 1, 0x10);
        (cpu.gpr[4], cpu.gpr[5]) = (A, 0x10);
    });
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(bytes(&mem, A, 20), [vec![1; 17], vec![18, 19, 20]].concat());
    for (r1, r3) in [(3, 4), (2, 5)] {
        let (_, mem, step) = exec(&rs(MVCLE, r1, r3, 0, 0xEE), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 4, A);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(bytes(&mem, A, 1), [0]);
    }
}

#[test]
fn move_long_extended_ends_at_4k_of_either_operand() {
    // Condition code 3 at the end of 4K bytes of either operand's
    // addresses, of the third operand's also when it is exhausted.
    for (o1, o3, l3, expected) in [
        (0, 0, 0x3000, vec![0x1000, 0x1000, 0x1000]),
        (0x10, 0, 0x3000, vec![0xFF0, 0x10, 0xFF0, 0x10, 0xFF0, 0x10]),
        (
            0xF00,
            0x123,
            0x3000,
            vec![0x100, 0xDDD, 0x223, 0xDDD, 0x223, 0xDDD, 0x123],
        ),
        (
            0x7FF,
            0,
            0x3000,
            vec![0x801, 0x7FF, 0x801, 0x7FF, 0x801, 0x7FF],
        ),
        (0, 0, 0x10, vec![0x1000, 0xFF0, 0x10, 0xFF0, 0x10]),
        (
            0xFFF,
            0xFFE,
            0x10,
            vec![1, 1, 0xFFF, 0xFF2, 0xE, 0xFF2, 0xD],
        ),
    ] {
        let (seen, mem) = rounds(&rs(MVCLE, 2, 4, 0, 0x40), 9, |cpu, mem| {
            fill(mem, B, 0x4000, 0x41);
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | (A + o1), 0x3000);
            (cpu.gpr[4], cpu.gpr[5]) = (HIGH | (B + o3), l3);
        });
        assert_eq!(steps(&seen, 2, A + o1), expected, "{o1:X} {o3:X} {l3:X}");
        let ccs: Vec<u8> = seen.iter().map(|(cc, _)| *cc).collect();
        assert_eq!(ccs.last(), Some(&if l3 == 0x3000 { 0 } else { 2 }));
        assert!(ccs[..ccs.len() - 1].iter().all(|cc| *cc == 3));
        let (_, last) = seen.last().unwrap();
        assert_eq!(
            (last[2], last[3], last[4], last[5]),
            (A + o1 + 0x3000, 0, B + o3 + l3, 0)
        );
        assert_eq!(
            bytes(&mem, A + o1, 0x3001),
            [
                vec![0x41; l3 as usize],
                vec![0x40; 0x3000 - l3 as usize],
                vec![0]
            ]
            .concat()
        );
    }
    // What an execution moves is checked before it moves a byte: a store
    // into a block of another key within those 4K is the exception, with
    // nothing stored and the registers as they were; so is a fetch.
    let (cpu, mem, step) = exec(&rs(MVCLE, 2, 4, 0, 0x42), |cpu, mem| {
        keys(cpu, mem, A + 0x800, 0x10);
        (cpu.gpr[2], cpu.gpr[3]) = (A + 0x7F0, 0x20);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (A + 0x7F0, 0x20));
    assert_eq!(bytes(&mem, A + 0x7F0, 0x20), [0; 0x20]);
    let (cpu, mem, step) = exec(&rs(MVCLE, 2, 4, 0, 0x42), |cpu, mem| {
        keys(cpu, mem, B + 0x800, 0x18);
        fill(mem, B + 0x7F0, 0x10, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x20);
        (cpu.gpr[4], cpu.gpr[5]) = (B + 0x7F0, 0x20);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (A, 0x20));
    assert_eq!(bytes(&mem, A, 0x20), [0; 0x20]);
    // The first operand before the third: a first operand that may not
    // be stored in, a third beyond storage.
    let (_, _, step) = exec(&rs(MVCLE, 2, 4, 0, 0x42), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x20);
        (cpu.gpr[4], cpu.gpr[5]) = (END, 0x20);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
}

#[test]
fn checksum() {
    let cksm = |sum: u32, at: u32, len: u32, data: &[u8]| {
        exec(&rre(CKSM, 1, 2), |cpu, mem| {
            cpu.gpr[1] = sum;
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | at, len);
            mem.write(u64::from(A), data).unwrap();
        })
    };
    let state = |cpu: &Cpu| (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]);
    // A carry out of bit 0 is added to bit 31.
    let (cpu, _, step) = cksm(0, A, 8, &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 2]);
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, 2, A + 8, 0));
    let (cpu, _, _) = cksm(0xFFFF_FFFF, A, 8, &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 1]);
    assert_eq!(state(&cpu), (0, 1, A + 8, 0));
    // A last element of fewer than four bytes has an execution of its
    // own, with zeros on its right.
    let (seen, _) = rounds(&rre(CKSM, 1, 2), 3, |cpu, mem| {
        cpu.gpr[1] = 0x10;
        (cpu.gpr[2], cpu.gpr[3]) = (A, 7);
        mem.write(u64::from(A), &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    });
    assert_eq!(
        seen.iter()
            .map(|(cc, g)| (*cc, g[1], g[2], g[3]))
            .collect::<Vec<_>>(),
        [(3, 0x0102_0314, A + 4, 3), (0, 0x0608_0A14, A + 7, 0)]
    );
    // Length zero: nothing is added or accessed; R2 gets its address
    // with zeros in bits 0-7.
    let (cpu, _, step) = cksm(0x10, END, 0, &[]);
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, 0x10, END & 0x00FF_FFFF, 0));
    // R2 must be even.
    let (cpu, _, step) = exec(&rre(CKSM, 1, 3), |cpu, _| cpu.gpr[1] = 9);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(cpu.gpr[1], 9);
    // R1 one of the pair, unpredictable in the manual: the address and
    // the length stay in it.
    let (cpu, _, _) = exec(&rre(CKSM, 2, 2), |cpu, _| {
        (cpu.gpr[2], cpu.gpr[3]) = (A, 8);
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (0, A + 8, 0));
    let (cpu, _, _) = exec(&rre(CKSM, 3, 2), |cpu, _| {
        (cpu.gpr[2], cpu.gpr[3]) = (A, 8);
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (0, A + 8, 0));
    // Whole elements to the end of the block of 2K bytes, at least one.
    for (o, expected) in [
        (0, vec![0x800, 0x800, 0x800, 0x800, 0x800, 0x800, 3]),
        (
            0x10,
            vec![0x7F0, 0x800, 0x800, 0x800, 0x800, 0x800, 0x10, 3],
        ),
        (0xFFF, vec![4, 0x7FC, 4, 0x7FC, 4, 0x7FC, 4, 0x7FC]),
        (0x801, vec![0x7FC, 4, 0x7FC, 4, 0x7FC, 4, 0x7FC, 4]),
    ] {
        let (seen, _) = rounds(&rre(CKSM, 1, 2), 8, |cpu, mem| {
            fill(mem, A, 0x4000, 0x41);
            (cpu.gpr[2], cpu.gpr[3]) = (A + o, 0x3003);
        });
        assert_eq!(steps(&seen, 2, A + o), expected, "{o:X}");
    }
    let (seen, _) = rounds(&rre(CKSM, 1, 2), 8, |cpu, mem| {
        fill(mem, A, 0x4000, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x3003);
    });
    let (cc, gpr) = seen.last().unwrap();
    assert_eq!((*cc, gpr[1], gpr[3]), (0, 0x5050_500F, 0));
    // An element that reaches into a block that may not be fetched.
    let (seen, _) = rounds(&rre(CKSM, 1, 2), 1, |cpu, mem| {
        keys(cpu, mem, A + 0x800, 0x18);
        fill(mem, A, 0x800, 0x41);
        (cpu.gpr[2], cpu.gpr[3]) = (A + 0x7F2, 0x100);
    });
    assert_eq!(
        (seen[0].0, seen[0].1[2], seen[0].1[3]),
        (3, A + 0x7FE, 0xF4)
    );
    let (cpu, _, step) = exec(&rre(CKSM, 1, 2), |cpu, mem| {
        keys(cpu, mem, A + 0x800, 0x18);
        (cpu.gpr[2], cpu.gpr[3]) = (A + 0x7FE, 0xF4);
        cpu.gpr[1] = 5;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]), (5, A + 0x7FE, 0xF4));
}

#[test]
fn translate_extended() {
    let table: Vec<u8> = (0..=255u8).map(|b| b.wrapping_add(1)).collect();
    let tre = |r0: u32, len: u32, set: fn(&MainStorage)| {
        let table = table.clone();
        exec(&rre(TRE, 2, 4), move |cpu, mem| {
            cpu.gpr[0] = r0;
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | A, len);
            cpu.gpr[4] = HIGH | (B + 0x100);
            fill(mem, A, 0x18, 0x41);
            mem.write(u64::from(B) + 0x100, &table).unwrap();
            set(mem);
        })
    };
    let state = |cpu: &Cpu| (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]);
    // No test byte: all translated. Only bits 24-31 of general register
    // 0 are the test byte.
    let (cpu, mem, step) = tre(0xFFFF_FF7F, 0x10, |_| {});
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, A + 0x10, 0, HIGH | (B + 0x100)));
    assert_eq!(
        bytes(&mem, A, 0x12),
        [vec![0x42; 0x10], vec![0x41; 2]].concat()
    );
    // The test byte ends it: R1 at it, and it stays as it is.
    let (cpu, mem, _) = tre(0x7F, 0x10, |mem| {
        mem.write_u8(u64::from(A) + 4, 0x7F).unwrap()
    });
    assert_eq!(state(&cpu), (1, A + 4, 0xC, HIGH | (B + 0x100)));
    assert_eq!(bytes(&mem, A, 6), [0x42, 0x42, 0x42, 0x42, 0x7F, 0x41]);
    let (cpu, mem, _) = tre(0x41, 0x10, |_| {});
    assert_eq!(state(&cpu), (1, A, 0x10, HIGH | (B + 0x100)));
    assert_eq!(bytes(&mem, A, 2), [0x41, 0x41]);
    // Length zero: nothing is accessed, and the registers stay with
    // their bits 0-7.
    let (cpu, _, step) = exec(&rre(TRE, 2, 4), |cpu, _| {
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (HIGH | END, 0, END);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(state(&cpu), (0, HIGH | END, 0, END));
    // R1 must be even.
    let (_, _, step) = exec(&rre(TRE, 3, 4), |cpu, _| cpu.gpr[4] = 8);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    // The table is fetched whole and first: a first operand over it does
    // not change it, and a table that reaches beyond storage is the
    // exception whatever bytes are used.
    let (cpu, mem, _) = exec(&rre(TRE, 2, 4), |cpu, mem| {
        cpu.gpr[0] = 0xFF;
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A + 2, 6, A);
        mem.write(u64::from(A), &[7, 6, 5, 4, 3, 2, 1, 0]).unwrap();
    });
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(bytes(&mem, A, 8), [7, 6, 2, 3, 4, 5, 6, 7]);
    let (cpu, mem, step) = exec(&rre(TRE, 2, 4), |cpu, mem| {
        fill(mem, A, 4, 0x01);
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 4, END - 0x80);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (A, 4));
    assert_eq!(bytes(&mem, A, 1), [1]);
    // The table before the first operand: a table beyond storage, a
    // first operand that may not be stored in.
    let (_, _, step) = exec(&rre(TRE, 2, 4), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 4, END);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    // The first operand is checked for the store before a byte of it is
    // looked at: a test byte first does not save it.
    let (_, _, step) = exec(&rre(TRE, 2, 4), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 4, B);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // Condition code 3 at the end of the first operand's block of 2K
    // bytes, wherever the table is; 0 when the operand ends there.
    for (o, expected) in [
        (0, vec![0x800, 0x800, 0x800, 0x800]),
        (0x10, vec![0x7F0, 0x800, 0x800, 0x800, 0x10]),
        (0xFFF, vec![1, 0x800, 0x800, 0x800, 0x7FF]),
    ] {
        let table = table.clone();
        let (seen, _) = rounds(&rre(TRE, 2, 4), 8, move |cpu, mem| {
            fill(mem, A, 0x4000, 0x41);
            mem.write(u64::from(B) + 0x123, &table).unwrap();
            cpu.gpr[0] = 0x7F;
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A + o, 0x2000, B + 0x123);
        });
        assert_eq!(steps(&seen, 2, A + o), expected, "{o:X}");
        let ccs: Vec<u8> = seen.iter().map(|(cc, _)| *cc).collect();
        assert_eq!(ccs.last(), Some(&0));
        assert!(ccs[..ccs.len() - 1].iter().all(|cc| *cc == 3));
    }
}

/// CUUTF or CUTFU of `text` at B into `room` bytes at A: the step, the
/// condition code, the bytes stored, and what is left of the second
/// operand's length.
fn convert(op: u16, text: &[u8], room: u32) -> (Step, u8, Vec<u8>, u32) {
    let (cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, mem| {
        mem.write(u64::from(B), text).unwrap();
        fill(mem, A, 0x40, 0xEE);
        (cpu.gpr[2], cpu.gpr[3]) = (A, room);
        (cpu.gpr[4], cpu.gpr[5]) = (B, text.len() as u32);
    });
    let stored = (cpu.gpr[2] - A) as usize;
    assert_eq!(cpu.gpr[3], room - stored as u32);
    assert_eq!(cpu.gpr[4] + cpu.gpr[5], B + text.len() as u32);
    assert!(bytes(&mem, A + stored as u32, 8).iter().all(|b| *b == 0xEE));
    (step, cpu.psw.cc, bytes(&mem, A, stored), cpu.gpr[5])
}

#[test]
fn convert_utf8_to_unicode() {
    // One to four bytes; four give a surrogate pair.
    assert_eq!(
        convert(
            CUTFU,
            &[0x41, 0xC2, 0x80, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80],
            0x10
        ),
        (
            Step::Executed,
            0,
            vec![0x00, 0x41, 0x00, 0x80, 0x20, 0xAC, 0xD8, 0x3D, 0xDE, 0x00],
            0
        )
    );
    // A byte that cannot begin a character: condition code 2, R2 at it.
    assert_eq!(
        convert(CUTFU, &[0x41, 0x80, 0x42], 0x10),
        (Step::Executed, 2, vec![0, 0x41], 2)
    );
    // The second operand without the whole character: 0. The first
    // without room: 1.
    assert_eq!(
        convert(CUTFU, &[0x41, 0xE2, 0x82], 0x10),
        (Step::Executed, 0, vec![0, 0x41], 2)
    );
    assert_eq!(
        convert(CUTFU, &[0xF0, 0x9F, 0x98, 0x80], 2),
        (Step::Executed, 1, vec![], 4)
    );
    // The first operand full: 1; with a second operand that has no whole
    // character left 0, and with an invalid one 2, as z/Architecture
    // rules where ESA/390 says nothing.
    assert_eq!(
        convert(CUTFU, &[0x41, 0x42], 2),
        (Step::Executed, 1, vec![0, 0x41], 1)
    );
    assert_eq!(
        convert(CUTFU, &[0x41, 0xE2, 0x82], 2),
        (Step::Executed, 0, vec![0, 0x41], 2)
    );
    assert_eq!(
        convert(CUTFU, &[0x41, 0xF8], 2),
        (Step::Executed, 2, vec![0, 0x41], 1)
    );
    assert_eq!(convert(CUTFU, &[0xF8], 0), (Step::Executed, 2, vec![], 1));
    // Nothing but the first byte is checked, as in ESA/390.
    assert_eq!(
        convert(CUTFU, &[0xC0, 0x81, 0xED, 0xA0, 0x80], 0x10),
        (Step::Executed, 0, vec![0x00, 0x01, 0xD8, 0x00], 0)
    );
}

#[test]
fn convert_unicode_to_utf8() {
    assert_eq!(
        convert(
            CUUTF,
            &[
                0x00, 0x41, 0x00, 0x80, 0x07, 0xFF, 0x08, 0x00, 0xFF, 0xFF, 0xDC, 0x00
            ],
            0x10
        ),
        (
            Step::Executed,
            0,
            vec![
                0x41, 0xC2, 0x80, 0xDF, 0xBF, 0xE0, 0xA0, 0x80, 0xEF, 0xBF, 0xBF, 0xED, 0xB0, 0x80
            ],
            0
        )
    );
    // A surrogate pair is one character of four bytes; the second half
    // is not checked.
    assert_eq!(
        convert(
            CUUTF,
            &[0xD8, 0x3D, 0xDE, 0x00, 0xD8, 0x00, 0x00, 0x41],
            0x10
        ),
        (
            Step::Executed,
            0,
            vec![0xF0, 0x9F, 0x98, 0x80, 0xF0, 0x90, 0x81, 0x81],
            0
        )
    );
    // The second operand without a whole character: 0. The first
    // without room: 1, but 0 when the second has no whole character
    // left.
    assert_eq!(
        convert(CUUTF, &[0x00, 0x41, 0xD8, 0x00], 0x10),
        (Step::Executed, 0, vec![0x41], 2)
    );
    assert_eq!(
        convert(CUUTF, &[0x00, 0x41, 0x20, 0xAC], 3),
        (Step::Executed, 1, vec![0x41], 2)
    );
    assert_eq!(
        convert(CUUTF, &[0x00, 0x41, 0x00], 1),
        (Step::Executed, 0, vec![0x41], 1)
    );
}

#[test]
fn the_conversions_and_their_registers() {
    for op in [CUUTF, CUTFU] {
        // Bits 16-23 of the instruction, where z/Architecture has M3 and
        // its bit for well-formedness checking, are ignored: C0 81 and a
        // high surrogate before a character that is none are converted.
        let (text, out): (&[u8], &[u8]) = if op == CUTFU {
            (&[0xC0, 0x81], &[0x00, 0x01])
        } else {
            (&[0xD8, 0x00, 0x00, 0x41], &[0xF0, 0x90, 0x81, 0x81])
        };
        for m3 in [0x10, 0xFF] {
            let (cpu, mem, step) = exec(&[(op >> 8) as u8, op as u8, m3, 0x24], |cpu, mem| {
                mem.write(u64::from(B), text).unwrap();
                (cpu.gpr[2], cpu.gpr[3]) = (HIGH | A, 0x10);
                (cpu.gpr[4], cpu.gpr[5]) = (HIGH | B, text.len() as u32);
            });
            assert_eq!(step, Step::Executed);
            // The addresses get zeros in bits 0-7.
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
                (0, A + out.len() as u32, B + text.len() as u32, 0)
            );
            assert_eq!(bytes(&mem, A, out.len()), out);
        }
        // R1 and R2 must be even.
        for (r1, r2) in [(3, 4), (2, 5)] {
            let (_, _, step) = exec(&rre(op, r1, r2), |cpu, _| cpu.gpr[5] = 4);
            assert_eq!(step, Step::ProgramInterruption(P::Specification));
        }
        // Nothing converted: the registers stay, bits 0-7 too, and an
        // operand of length zero is not accessed, here beyond storage.
        for (room, len, cc) in [(0, 0, 0), (0x10, 0, 0), (0, 4, 1)] {
            let (first, second) = (
                if room == 0 { END } else { A },
                if len == 0 { END } else { B },
            );
            let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, mem| {
                mem.write(u64::from(B), &[0x00, 0x41, 0x00, 0x41]).unwrap();
                (cpu.gpr[2], cpu.gpr[3]) = (HIGH | first, room);
                (cpu.gpr[4], cpu.gpr[5]) = (HIGH | second, len);
            });
            assert_eq!(step, Step::Executed, "{op:X} {room} {len}");
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4]),
                (cc, HIGH | first, HIGH | second)
            );
        }
        // 4096 characters in an execution, then condition code 3.
        let (seen, _) = rounds(&rre(op, 2, 4), 4, |cpu, mem| {
            fill(mem, B, 0x4000, 0x00);
            (cpu.gpr[2], cpu.gpr[3]) = (A, 0x6000);
            (cpu.gpr[4], cpu.gpr[5]) = (B, 0x2800);
        });
        let unit = if op == CUTFU { 1 } else { 2 };
        assert_eq!(
            seen.iter()
                .map(|(cc, g)| (*cc, 0x2800 - g[5]))
                .collect::<Vec<_>>(),
            if op == CUTFU {
                vec![(3, 0x1000), (3, 0x2000), (0, 0x2800)]
            } else {
                vec![(3, 0x2000), (0, 0x2800)]
            }
        );
        assert_eq!(seen[0].1[4], B + 0x1000 * unit);
        // The registers follow each character converted, also when the
        // next one cannot be stored: a first operand that ends with
        // storage, and a character across the end is stored not at all.
        let room = if op == CUTFU { 5 } else { 3 };
        let (cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            let text: &[u8] = if op == CUTFU {
                &[0x41, 0x42, 0x43]
            } else {
                &[0x00, 0x41, 0x00, 0x42, 0x20, 0xAC]
            };
            mem.write(u64::from(B), text).unwrap();
            (cpu.gpr[2], cpu.gpr[3]) = (HIGH | (END - room), 0x10);
            (cpu.gpr[4], cpu.gpr[5]) = (B, text.len() as u32);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing));
        let stored = room - 1;
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
            (END - 1, 0x10 - stored, B + unit * 2, unit)
        );
        assert_eq!(bytes(&mem, END - 1, 1), [0]);
    }
    // CUTFU makes a store access to the first byte of a first operand
    // that has one, whatever the second operand has: a first operand
    // beyond storage and nothing to convert. CUUTF does not.
    for (op, expected) in [
        (CUTFU, Step::ProgramInterruption(P::Addressing)),
        (CUUTF, Step::Executed),
    ] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3]) = (END, 0x10);
            (cpu.gpr[4], cpu.gpr[5]) = (B, 0);
            cpu.psw.cc = 0;
        });
        assert_eq!((step, cpu.gpr[2]), (expected, END));
    }
    // CUTFU checks the next byte of the first operand for the store
    // before each character, not the first alone: a second byte that
    // begins no character, where the first operand goes on in a block
    // of another key. The first character stays converted.
    let (cpu, mem, step) = exec(&rre(CUTFU, 2, 4), |cpu, mem| {
        keys(cpu, mem, A + 0x800, 0x10);
        mem.write(u64::from(B), &[0x41, 0x80]).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A + 0x7FE, 0x10);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 2);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (A + 0x800, 0xE, B + 1, 1)
    );
    assert_eq!(bytes(&mem, A + 0x7FE, 2), [0x00, 0x41]);
    // CUTFU checks the first operand for the store before it looks at
    // the character, CUUTF when it has found room in it: an invalid
    // first byte and no room, each with a first operand in a block of
    // another key.
    let (_, _, step) = exec(&rre(CUTFU, 2, 4), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        mem.write_u8(u64::from(B), 0x80).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x10);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 1);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    let (cpu, _, step) = exec(&rre(CUUTF, 2, 4), |cpu, mem| {
        keys(cpu, mem, A, 0x10);
        mem.write(u64::from(B), &[0x20, 0xAC]).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 2);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 2);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 1);
}

#[test]
fn a_conversion_ends_before_a_character_whose_access_nullifies() {
    // Dynamic address translation with pages of 2K bytes, each at its
    // own address, but the page at X'5800' invalid. The first operand
    // runs into it after two characters. Neither conversion is
    // interruptible, and a page-translation exception nullifies: the
    // execution ends before the third character with condition code 3,
    // and the next has the exception with nothing changed (SA22-7201-06,
    // pp. 5-17 and 5-19).
    for (op, text, first) in [
        (CUTFU, &b"ABCD"[..], 0x57FCu32),
        (
            CUUTF,
            &[0x00, 0x41, 0x00, 0x42, 0x00, 0x43, 0x00, 0x44][..],
            0x57FE,
        ),
    ] {
        let (mut cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            let mut segments = (0xF000_0000u32 | 0xE100).to_be_bytes().to_vec();
            for _ in 1..16 {
                segments.extend(1u32.to_be_bytes());
            }
            mem.write(0xE000, &segments).unwrap();
            let pages: Vec<u8> = (0..32u16)
                .flat_map(|page| (if page == 11 { 0x0004 } else { page << 3 }).to_be_bytes())
                .collect();
            mem.write(0xE100, &pages).unwrap();
            cpu.cr[0] = 0x0040_0000;
            cpu.cr[1] = 0xE000;
            cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            mem.write(u64::from(B), text).unwrap();
            (cpu.gpr[2], cpu.gpr[3]) = (first, 0x20);
            (cpu.gpr[4], cpu.gpr[5]) = (B, text.len() as u32);
        });
        assert_eq!(step, Step::Executed, "{op:04X}");
        let half = text.len() as u32 / 2;
        let after = (0x5800, 0x20 - (0x5800 - first), B + half, half);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
            (after.0, after.1, after.2, after.3, 3),
            "{op:04X}"
        );
        cpu.psw.address = 0x1000;
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(P::PageTranslation),
            "{op:04X}"
        );
        assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
            after,
            "{op:04X}"
        );
    }
}

#[test]
fn execute_executes_them_and_ors_into_the_second_byte_of_the_operation_code() {
    // EX 0,X'800' of CLST 1,2 that ends with condition code 3: the
    // address after EXECUTE, for the branch back to it.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rre(CLST, 1, 2)).unwrap();
        fill(mem, A, 0x800, 0x41);
        fill(mem, B, 0x800, 0x41);
        cpu.gpr[1] = A;
        cpu.gpr[2] = B;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.psw.cc, cpu.psw.address, cpu.gpr[1]),
        (3, 0x1004, A + 0x800)
    );
    // EX 3,X'800' of MVST with X'08' in R3: X'B255' becomes X'B25D',
    // CLST, and nothing is moved.
    let (cpu, mem, step) = exec(&[0x44, 0x30, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rre(MVST, 1, 2)).unwrap();
        mem.write(u64::from(A), b"AB\0").unwrap();
        mem.write(u64::from(B), b"AC\0").unwrap();
        cpu.gpr[1] = A;
        cpu.gpr[2] = B;
        cpu.gpr[3] = 0x08;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]), (1, A + 1, B + 1));
    assert_eq!(bytes(&mem, A, 3), b"AB\0");
    // EX of MVCLE with the registers from R3's byte, X'24', which is
    // the first operand's length too.
    let (cpu, mem, step) = exec(&[0x44, 0x30, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rs(MVCLE, 0, 0, 0, 0x5C)).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x24);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (2, A + 0x24, 0));
    assert_eq!(bytes(&mem, A, 0x25), [vec![0x5C; 0x24], vec![0]].concat());
}

#[test]
fn per_sees_the_bytes_stored_and_the_registers_replaced() {
    // The storage area of PER is CR10 to CR11; CR9 bit 2 is storage
    // alteration, bit 3 general-register alteration with the registers'
    // mask in bits 16-31.
    let per = |text: [u8; 4], cr: [u32; 3], setup: fn(&mut Cpu, &MainStorage)| {
        exec(&text, |cpu, mem| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            (cpu.cr[9], cpu.cr[10], cpu.cr[11]) = (cr[0], cr[1], cr[2]);
            fill(mem, A, 0x100, 0x41);
            fill(mem, B, 0x100, 0x41);
            setup(cpu, mem);
        })
    };
    let event = |mem: &MainStorage| (mem.read_u16(142).unwrap(), mem.read_u16(150).unwrap() >> 12);
    // The condition code in the program old PSW.
    let old_cc = |mem: &MainStorage| mem.read_u8(42).unwrap() >> 4 & 3;
    const SA: u32 = 0x2000_0000;
    // MVST of four bytes and the ending character to A: an event for
    // the area of the ending character, none for the byte after it,
    // though it is in the block that the execution could have filled.
    let mvst = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[0] = 0x7F;
        (cpu.gpr[1], cpu.gpr[2]) = (A, B);
        mem.write_u8(u64::from(B) + 4, 0x7F).unwrap();
    };
    let (_, mem, step) = per(rre(MVST, 1, 2), [SA, A + 4, A + 4], mvst);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(event(&mem), (0x0080, 0x2));
    let (cpu, _, step) = per(rre(MVST, 1, 2), [SA, A + 5, A + 0x7FF], mvst);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 1);
    // MVCLE: the bytes that this execution stores, not those that a
    // later one will.
    let mvcle = |cpu: &mut Cpu, _: &MainStorage| {
        (cpu.gpr[2], cpu.gpr[3]) = (A + 0xF00, 0x200);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 0);
    };
    let (cpu, _, step) = per(rs(MVCLE, 2, 4, 0, 0), [SA, A + 0x1000, A + 0x10FF], mvcle);
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[2]), (3, A + 0x1000));
    let (_, mem, step) = per(rs(MVCLE, 2, 4, 0, 0), [SA, A + 0xFFF, A + 0xFFF], mvcle);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(event(&mem), (0x0080, 0x2));
    // TRE: all the bytes that the execution may translate are a store
    // access, the test byte and those after it too, and the first byte
    // when it is the test byte and nothing is stored (as on the oracle);
    // not a byte after the operand, nor one in the next block of 2K
    // bytes, where the execution ends.
    let tre = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[0] = 0x7F;
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 8, B + 0x100);
        mem.write_u8(u64::from(A) + 2, 0x7F).unwrap();
    };
    for area in [[A + 1, A + 1], [A + 2, A + 7]] {
        let (cpu, mem, step) = per(rre(TRE, 2, 4), [SA, area[0], area[1]], tre);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{area:X?}");
        assert_eq!(event(&mem), (0x0080, 0x2));
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (A + 2, 6));
    }
    let (_, _, step) = per(rre(TRE, 2, 4), [SA, A + 8, A + 0x7FF], tre);
    assert_eq!(step, Step::Executed);
    let first = |cpu: &mut Cpu, _: &MainStorage| {
        cpu.gpr[0] = 0x41;
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 0x1000, B + 0x100);
    };
    let (cpu, mem, step) = per(rre(TRE, 2, 4), [SA, A + 0x7FF, A + 0x7FF], first);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(
        (event(&mem), cpu.gpr[2], cpu.gpr[3]),
        ((0x0080, 0x2), A, 0x1000)
    );
    let (cpu, _, step) = per(rre(TRE, 2, 4), [SA, A + 0x800, A + 0xFFF], first);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 1);
    // CUTFU: the first byte of the first operand is a store access
    // before anything is looked at, also when nothing is stored (as on
    // the oracle); beyond it, the bytes stored.
    let invalid = |cpu: &mut Cpu, mem: &MainStorage| {
        mem.write_u8(u64::from(B), 0x80).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x10);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 1);
    };
    let (_, mem, step) = per(rre(CUTFU, 2, 4), [SA, A, A], invalid);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(event(&mem), (0x0080, 0x2));
    assert_eq!(old_cc(&mem), 2);
    let (cpu, _, step) = per(rre(CUTFU, 2, 4), [SA, A + 1, A + 0x7FF], invalid);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 2);
    let cutfu = |cpu: &mut Cpu, mem: &MainStorage| {
        mem.write(u64::from(B), &[0x41, 0x80]).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 0x10);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 2);
    };
    let (_, mem, step) = per(rre(CUTFU, 2, 4), [SA, A + 1, A + 1], cutfu);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(event(&mem), (0x0080, 0x2));
    // The byte after the character, which the next one would begin at,
    // is checked for the store and is no event.
    let (cpu, _, step) = per(rre(CUTFU, 2, 4), [SA, A + 2, A + 0xFF], cutfu);
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[2]), (2, A + 2));
    // CUUTF without room for its character: nothing stored, no event.
    let (cpu, _, step) = per(rre(CUUTF, 2, 4), [SA, 0, 0x00FF_FFFF], |cpu, mem| {
        mem.write(u64::from(B), &[0x20, 0xAC]).unwrap();
        (cpu.gpr[2], cpu.gpr[3]) = (A, 2);
        (cpu.gpr[4], cpu.gpr[5]) = (B, 2);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.psw.cc, 1);
    // Instructions that store nothing: no storage-alteration event.
    for text in [
        rre(CLST, 1, 2),
        rre(SRST, 1, 2),
        rre(CKSM, 1, 2),
        rs(CLCLE, 2, 4, 0, 0),
    ] {
        let (_, _, step) = per(text, [SA, 0, 0x00FF_FFFF], |cpu, _| {
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (A + 8, A, 8);
            (cpu.gpr[4], cpu.gpr[5]) = (B, 8);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }

    // General-register alteration, of every register: an event when an
    // instruction places a value in a register, be it the value that
    // was there (GA22-7000-10, p. 4-20).
    const GRA: [u32; 3] = [0x1000_FFFF, 0, 0];
    let altering: [([u8; 4], Setup); 8] = [
        // CLST with unequal first bytes: R1 and R2 get their own values.
        (rre(CLST, 1, 2), |cpu, mem| {
            (cpu.gpr[1], cpu.gpr[2]) = (A, B);
            mem.write_u8(u64::from(A), 0x40).unwrap();
        }),
        // MVST of the ending character alone.
        (rre(MVST, 1, 2), |cpu, _| {
            cpu.gpr[0] = 0x41;
            (cpu.gpr[1], cpu.gpr[2]) = (A, B);
        }),
        // SRST that finds the character.
        (rre(SRST, 1, 2), |cpu, _| {
            cpu.gpr[0] = 0x41;
            (cpu.gpr[1], cpu.gpr[2]) = (A + 8, A);
        }),
        (rs(CLCLE, 2, 4, 0, 0), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 8, B, 8);
        }),
        (rs(MVCLE, 2, 4, 0, 0), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 8, B, 8);
        }),
        // CKSM of length zero places its results all the same.
        (rre(CKSM, 1, 2), |cpu, _| (cpu.gpr[2], cpu.gpr[3]) = (A, 0)),
        // TRE with the test byte first.
        (rre(TRE, 2, 4), |cpu, _| {
            cpu.gpr[0] = 0x41;
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 8, B);
        }),
        (rre(CUTFU, 2, 4), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 8, B, 1);
        }),
    ];
    for (text, setup) in altering {
        let (_, mem, step) = per(text, GRA, setup);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(event(&mem), (0x0080, 0x1), "{text:02X?}");
    }
    // Where the registers remain unchanged, there is none.
    let leaving: [([u8; 4], Setup); 7] = [
        // CLST of equal strings.
        (rre(CLST, 1, 2), |cpu, _| {
            cpu.gpr[0] = 0x41;
            (cpu.gpr[1], cpu.gpr[2]) = (A, B);
        }),
        // SRST that does not find the character before the end.
        (rre(SRST, 1, 2), |cpu, _| {
            cpu.gpr[0] = 0x7F;
            (cpu.gpr[1], cpu.gpr[2]) = (A + 8, A);
        }),
        // CLCLE and MVCLE with nothing to do.
        (rs(CLCLE, 2, 4, 0, 0), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 0, B, 0);
        }),
        (rs(MVCLE, 2, 4, 0, 0), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 0, B, 8);
        }),
        // TRE of length zero; conversions that convert nothing.
        (rre(TRE, 2, 4), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (A, 0, B);
        }),
        (rre(CUTFU, 2, 4), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 0, B, 1);
        }),
        (rre(CUUTF, 2, 4), |cpu, _| {
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 8, B, 1);
        }),
    ];
    for (text, setup) in leaving {
        let (_, _, step) = per(text, GRA, setup);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_its_facility_each_is_an_operation_exception() {
    let all = [
        (STRING, rre(CLST, 1, 2)),
        (STRING, rre(MVST, 1, 2)),
        (STRING, rre(SRST, 1, 2)),
        (LONG, rs(CLCLE, 2, 4, 0, 0)),
        (LONG, rs(MVCLE, 2, 4, 0, 0)),
        (CHECKSUM, rre(CKSM, 1, 2)),
        (TRANSLATION, rre(TRE, 2, 4)),
        (TRANSLATION, rre(CUUTF, 2, 4)),
        (TRANSLATION, rre(CUTFU, 2, 4)),
    ];
    for (id, text) in all {
        // In the problem state as in the supervisor state.
        let (cpu, _, step) = exec(&text, |cpu, mem| {
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
            fill(mem, A, 8, 0x41);
            fill(mem, B, 8, 0x42);
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (A, 4, B, 4);
            cpu.gpr[1] = A + 8;
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert!(cpu.not_installed.is_none());
        // On an S/370 with the standard facilities, and with the other
        // three of these facilities.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for other in [STRING, LONG, CHECKSUM, TRANSLATION] {
                        if other != id {
                            cpu.facilities.insert(facility(other));
                        }
                    }
                }
                cpu.gpr[2] = 0x1234_5678;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1004);
            assert_eq!(cpu.gpr[2], 0x1234_5678);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (id, 0x1000));
            assert_eq!(noted.text, text);
        }
    }
    // None of them is a standard facility.
    for id in [STRING, LONG, CHECKSUM, TRANSLATION] {
        assert!(!S370_STANDARD_FACILITIES.contains(facility(id)), "{id}");
    }
}
