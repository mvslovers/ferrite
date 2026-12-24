//! COMPRESSION CALL (expansion), as ESA/390 defines it (SA22-7208-01,
//! 1.2.1; D113), on an S/370's registers of 32 bits and addresses of 24.
//! The expansion process is tested in `ferrite_arch::cmpsc`; here are the
//! decoding, the registers, the exceptions and PER. The values are those
//! the oracle gave, except where D113 follows the text against it (H108,
//! H109; N26).

use ferrite_arch_s370::{Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::{MainStorage, StorageKey};

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// CMPSC 2,4.
const CMPSC: [u8; 4] = [0xB2, 0x63, 0x00, 0x24];

/// The expansion dictionary, the first and the second operand.
const DICT: u32 = 0x8000;
const OP1: u32 = 0x4000;
const OP2: u32 = 0x3000;

/// General register 0's expansion bit and its CDSS.
const E: u32 = 0x100;
const fn cdss(n: u32) -> u32 {
    n << 12
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// compression facility and the condition code 2; a program interruption
/// leads to a disabled wait at X'2000'. Main storage has 256K bytes; the
/// dictionary is at X'8000' (its entries 256 "AB" and 257 "ABCDE"), the
/// first operand at X'4000', the second at X'3000'.
fn machine(text: &[u8]) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(256 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x1000, text).unwrap();
    unpreceded(&mem, 256, b"AB");
    preceded(&mem, 257, 256, b"CDE", 2);
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("compression"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    (cpu.gpr[0], cpu.gpr[1]) = (E | cdss(1), DICT);
    (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]) = (OP1, 0x40, OP2);
    (cpu, mem)
}

fn unpreceded(mem: &MainStorage, index: u32, chars: &[u8]) {
    let mut e = [0u8; 8];
    e[0] = chars.len() as u8;
    e[1..1 + chars.len()].copy_from_slice(chars);
    mem.write(u64::from(DICT + index * 8), &e).unwrap();
}

fn preceded(mem: &MainStorage, index: u32, pptr: u16, chars: &[u8], offset: u8) {
    let mut e = [0u8; 8];
    e[0] = (chars.len() as u8) << 5 | (pptr >> 8) as u8;
    e[1] = pptr as u8;
    e[2..2 + chars.len()].copy_from_slice(chars);
    e[7] = offset;
    mem.write(u64::from(DICT + index * 8), &e).unwrap();
}

/// Symbols of `width` bits from bit `cbn` on, the rest zeros.
fn pack(symbols: &[u32], width: u32, cbn: u32) -> Vec<u8> {
    let bits = cbn + width * symbols.len() as u32;
    let mut out = vec![0u8; bits.div_ceil(8) as usize];
    let mut at = cbn;
    for &s in symbols {
        for i in 0..width {
            if s >> (width - 1 - i) & 1 != 0 {
                out[(at / 8) as usize] |= 0x80 >> (at % 8);
            }
            at += 1;
        }
    }
    out
}

/// The second operand `src` at X'3000', its length in general register 5.
fn source(cpu: &mut Cpu, mem: &MainStorage, src: &[u8]) {
    mem.write(u64::from(OP2), src).unwrap();
    cpu.gpr[5] = src.len() as u32;
}

fn bytes(mem: &MainStorage, address: u32, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    mem.read(u64::from(address), &mut b).unwrap();
    b
}

/// The old PSW's instruction address and condition code.
fn old_psw(mem: &MainStorage) -> (u32, u8) {
    let old = bytes(mem, 40, 8);
    (
        u32::from_be_bytes([0, old[5], old[6], old[7]]),
        old[2] >> 4 & 3,
    )
}

#[test]
fn the_special_conditions_and_the_bits_ignored() {
    // R1 or R2 odd, the CDSS 0 or 6 to 15: a specification exception, the
    // condition code as it was. The instruction's bits 16-23 and general
    // register 0's other bits are ignored, z/Architecture's EE, OP and ZP
    // (bits 12-14 here) among them, as on the oracle.
    let src = pack(&[0x41, 256, 0x42], 9, 0);
    for (text, gr0) in [
        ([0xB2, 0x63, 0x00, 0x34], E | cdss(1)),
        ([0xB2, 0x63, 0x00, 0x25], E | cdss(1)),
        (CMPSC, E),
        (CMPSC, E | cdss(6)),
        (CMPSC, E | cdss(9)),
        (CMPSC, E | cdss(15)),
    ] {
        let (mut cpu, mem) = machine(&text);
        source(&mut cpu, &mem, &src);
        cpu.gpr[0] = gr0;
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(P::Specification),
            "{gr0:X}"
        );
        assert_eq!(old_psw(&mem), (0x1004, 2));
    }
    for (text, gr0) in [
        ([0xB2, 0x63, 0xFF, 0x24], E | cdss(1)),
        (CMPSC, E | cdss(1) | 0xFFFE_0E00),
        (CMPSC, E | cdss(1) | 0x0000_00FF),
    ] {
        let (mut cpu, mem) = machine(&text);
        source(&mut cpu, &mem, &src);
        cpu.gpr[0] = gr0;
        assert_eq!(cpu.step(&mem), Step::Executed, "{gr0:X}");
        assert_eq!(bytes(&mem, OP1, 4), b"AABB");
    }
    // Without the facility: an operation exception.
    let (mut cpu, mem) = machine(&CMPSC);
    cpu.facilities.remove(facility("compression"));
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Operation));
}

#[test]
fn the_registers_after_an_expansion() {
    // Bits 0-7 of the addresses and of general register 1 zeros, its bits
    // 20-28 as they were, the CBN new; the lengths by the complete bytes.
    let (mut cpu, mem) = machine(&CMPSC);
    source(&mut cpu, &mem, &pack(&[0x41, 256, 0x42], 9, 0));
    cpu.gpr[1] = DICT | 0xAB00_0FF8;
    cpu.gpr[2] = OP1 | 0xCD00_0000;
    cpu.gpr[4] = OP2 | 0xEF00_0000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (DICT | 0xFFB, OP1 + 4, 0x3C, OP2 + 3, 1)
    );
    assert_eq!(bytes(&mem, OP1, 5), b"AABB\0");
    // Nothing processed (no byte of the first operand): the registers
    // written all the same, condition code 1, as on the oracle.
    let (mut cpu, mem) = machine(&CMPSC);
    source(&mut cpu, &mem, &pack(&[0x41], 9, 3));
    (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (DICT | 0xAB00_0FFB, OP1 | 0xCD00_0000, 0);
    cpu.gpr[4] = OP2 | 0xEF00_0000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (
            cpu.psw.cc, cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]
        ),
        (1, DICT | 0xFFB, OP1, 0, OP2, 2)
    );
    // The CBN replaces the one before (5, then 6 after a 9-bit symbol).
    let (mut cpu, mem) = machine(&CMPSC);
    source(&mut cpu, &mem, &pack(&[0x41], 9, 5));
    cpu.gpr[1] = DICT | 5;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[1], cpu.gpr[4]), (DICT | 6, OP2 + 1));
    // The first operand's length zero, the second beyond the storage: the
    // symbol is still fetched, an addressing exception, the registers as
    // they were.
    let (mut cpu, mem) = machine(&CMPSC);
    (cpu.gpr[1], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (DICT | 0xAB00_0000, 0, 0x4_0000, 2);
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[1], cpu.gpr[4]), (DICT | 0xAB00_0000, 0x4_0000));
}

#[test]
fn r1_or_r2_zero() {
    // General register 0 the operand's address, 1 its length; the control
    // bits from general register 0 as it was; general register 1 written
    // last, from its first value with the new CBN (N27, as on the oracle).
    let (mut cpu, mem) = machine(&[0xB2, 0x63, 0x00, 0x04]);
    source(&mut cpu, &mem, &pack(&[0x41, 256, 0x42], 9, 0));
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[0], cpu.gpr[1]), (0, 0x1104, DICT | 3));
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (OP2 + 3, 1));
    assert_eq!(bytes(&mem, 0x1100, 4), b"AABB");
    let (mut cpu, mem) = machine(&[0xB2, 0x63, 0x00, 0x20]);
    mem.write(0x1100, &pack(&[0x41, 256, 0x42], 9, 0)).unwrap();
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]),
        (1, 0x1146, DICT | 7, OP1 + 0x40, 0)
    );
    assert_eq!(bytes(&mem, OP1, 6), b"AABB\0\0");
}

/// Dynamic address translation with pages of 2K bytes in one segment
/// of 64K bytes, each page at its own address, but page 11 (X'5800')
/// invalid; the CPU in the EC mode with DAT on.
fn translation(cpu: &mut Cpu, mem: &MainStorage) {
    let mut segments = Vec::new();
    segments.extend((0xF000_0000u32 | 0xE100).to_be_bytes());
    for _ in 1..16 {
        segments.extend(1u32.to_be_bytes());
    }
    mem.write(0xE000, &segments).unwrap();
    let mut pages = Vec::new();
    for page in 0..32u16 {
        let entry = if page == 11 { 0x0004 } else { page << 3 };
        pages.extend(entry.to_be_bytes());
    }
    mem.write(0xE100, &pages).unwrap();
    cpu.cr[0] = 0x0040_0000;
    cpu.cr[1] = 0xE000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn an_access_exception_after_symbols() {
    // 4K symbols below 256 into a first operand whose second 2K bytes may
    // not be stored: 2K stored, the registers after them, then the
    // protection exception (D106's rule; the oracle leaves the registers,
    // N26).
    let syms: Vec<u32> = (0..0x1000u32).map(|i| 0x30 + (i & 0xF)).collect();
    let (mut cpu, mem) = machine(&CMPSC);
    source(&mut cpu, &mem, &pack(&syms, 9, 0));
    for b in 0..128 {
        mem.set_key(b * 2048, StorageKey::from_byte(0x80)).unwrap();
    }
    mem.set_key(u64::from(OP1 + 0x800), StorageKey::from_byte(0x90))
        .unwrap();
    cpu.psw = Psw::from_bytes([0x00, 0x88, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[3] = 0x1000;
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5], cpu.gpr[1]),
        (OP1 + 0x800, 0x800, OP2 + 0x900, 0x900, DICT)
    );
    assert_eq!(old_psw(&mem).0, 0x1004);
    // A page-translation exception nullifies: the registers after the
    // symbols done, so that the next execution resumes there; nothing of
    // the failing symbol stored (the oracle leaves the registers: H109).
    let (mut cpu, mem) = machine(&CMPSC);
    source(&mut cpu, &mem, &pack(&syms, 9, 0));
    translation(&mut cpu, &mem);
    (cpu.gpr[2], cpu.gpr[3]) = (0x5000, 0x1000);
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(P::PageTranslation)
    );
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]),
        (0x5800, 0x800, OP2 + 0x900)
    );
    assert_eq!(old_psw(&mem).0, 0x1000);
    assert_eq!(bytes(&mem, 0x57FE, 4), [0x3E, 0x3F, 0, 0]);
    // The page made valid, the next execution goes on from there.
    mem.write(0xE100 + 22, &(11u16 << 3).to_be_bytes()).unwrap();
    cpu.purge_tlb();
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    assert_eq!(cpu.step(&mem), Step::Executed);
    // Both operands end with the last symbol: condition code 0 (1.2.1).
    assert_eq!((cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]), (0, 0x6000, 0));
    assert_eq!(bytes(&mem, 0x5800, 2), [0x30, 0x31]);
}

#[test]
fn a_data_exception_terminates_after_symbols() {
    // A bad entry (PSL 7) as the third symbol: the registers after the
    // two before it; as the first, the registers written as they were,
    // bits 0-7 of general register 1 zeros (as on the oracle).
    let (mut cpu, mem) = machine(&CMPSC);
    mem.write(u64::from(DICT + 300 * 8), &[0xE0, 0, 0, 0, 0, 0, 0, 0])
        .unwrap();
    source(&mut cpu, &mem, &pack(&[0x41, 256, 300], 9, 0));
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (DICT | 2, OP1 + 3, OP2 + 2, 2)
    );
    assert_eq!(old_psw(&mem), (0x1004, 2));
    let (mut cpu, mem) = machine(&CMPSC);
    mem.write(u64::from(DICT + 300 * 8), &[0xE0, 0, 0, 0, 0, 0, 0, 0])
        .unwrap();
    source(&mut cpu, &mem, &pack(&[300], 9, 0));
    cpu.gpr[1] = DICT | 0xAB00_0000;
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (DICT, OP1, OP2, 2)
    );
}

#[test]
fn per_after_the_whole_execution() {
    // Storage alteration within the first operand: the event after the
    // whole execution, its normal case (GA22-7000-10, "Priority of
    // Indication"), as on the oracle; the general registers' alteration
    // is an event too (Figure 1-1's "R"; the oracle has none: H108).
    let syms: Vec<u32> = (0..0x100u32).collect();
    for (cr9, code) in [(0x2000_0000u32, 0x20u8), (0x1000_1000, 0x10)] {
        let (mut cpu, mem) = machine(&CMPSC);
        source(&mut cpu, &mem, &pack(&syms, 9, 0));
        cpu.gpr[3] = 0x100;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = cr9;
        (cpu.cr[10], cpu.cr[11]) = (OP1 + 0x10, OP1 + 0x10);
        assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Per), "{cr9:X}");
        assert_eq!(bytes(&mem, 150, 1)[0], code, "{cr9:X}");
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (OP1 + 0x100, 0), "{cr9:X}");
        assert_eq!(old_psw(&mem), (0x1004, 0), "{cr9:X}");
    }
}

/// The compression dictionary of the probe's part c at X'8000' (CDSS 1):
/// A-B (256) -C with DE (257); T with H (258) and O (259).
fn compression_dictionary(mem: &MainStorage) {
    mem.write(u64::from(DICT), &[0; 0x1000]).unwrap();
    let put = |i: u32, e: [u8; 8]| mem.write(u64::from(DICT + 8 * i), &e).unwrap();
    put(0x41, [0x30, 0x01, 0x00, b'B', 0, 0, 0, 0]);
    put(256, [0x30, 0x01, 0x01, b'C', 0, 0, 0, 0]);
    put(257, [0x00, 0x40, 0x00, b'D', b'E', 0, 0, 0]);
    put(0x54, [0x40, 0x01, 0x02, b'H', b'O', 0, 0, 0]);
}

#[test]
fn compression_and_its_registers() {
    // ABCDEABCX as on the oracle: 257, 256, C, X in 36 bits; the
    // registers' bits 0-7 zeros, general register 1's bits 20-28 kept.
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    source(&mut cpu, &mem, b"ABCDEABCX");
    cpu.gpr[0] = cdss(1);
    cpu.gpr[1] = DICT | 0xAB00_0FF8;
    cpu.gpr[2] = OP1 | 0xCD00_0000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (
            cpu.psw.cc, cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]
        ),
        (0, DICT | 0xFFC, OP1 + 4, 0x3C, OP2 + 9, 0)
    );
    assert_eq!(bytes(&mem, OP1, 6), [0x80, 0xC0, 0x08, 0x65, 0x80, 0]);
    // The first operand too short for the next symbol: condition code 1;
    // the bits left of the CBN as they were.
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    source(&mut cpu, &mem, b"THTO");
    mem.write(u64::from(OP1), &[0xFF]).unwrap();
    (cpu.gpr[0], cpu.gpr[1], cpu.gpr[3]) = (cdss(1), DICT | 6, 2);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[1], cpu.gpr[3], cpu.gpr[5]),
        (1, DICT | 7, 1, 2)
    );
    assert_eq!(bytes(&mem, OP1, 2), [0xFE, 0x04]);
    // Symbol translation (ST, bit 15): the table at the offset in general
    // register 1's bits 20-28 (X'20', 4K), each entry 511 less its index,
    // as in the probe's part c; the offset kept.
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    for i in 0..512u32 {
        mem.write(
            u64::from(DICT + 0x1000 + 2 * i),
            &(511 - i as u16).to_be_bytes(),
        )
        .unwrap();
    }
    source(&mut cpu, &mem, b"ABCDEQ");
    (cpu.gpr[0], cpu.gpr[1]) = (cdss(1) | 0x1_0000, DICT | 0x20 << 3);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[1]), (0, DICT | 0x20 << 3 | 2));
    assert_eq!(bytes(&mem, OP1, 3), [0x7F, 0x6B, 0x80]);
    // Format-1 sibling descriptors (F1, bit 22): K's children a-e and a
    // descriptor at 275 with f and g, its second half in the expansion
    // dictionary after the compression dictionary (part f).
    // Without F1 the same entry is a format-0 descriptor (part f).
    for (gr0, out) in [
        (cdss(1) | 0x200, &[0x8A, 0x45, 0x61, 0xC4, 0xB3, 0x40][..]),
        (cdss(1), &[0x25, 0x99, 0x89, 0x66, 0x78, 0x71, 0x2C, 0xD0]),
    ] {
        let (mut cpu, mem) = machine(&CMPSC);
        compression_dictionary(&mem);
        mem.write(u64::from(DICT + 0x1000), &[0; 0x1000]).unwrap();
        let put = |i: u32, e: [u8; 8]| mem.write(u64::from(DICT + 8 * i), &e).unwrap();
        put(0x4B, [0xC0, 0x01, 0x0E, b'a', b'b', b'c', b'd', b'e']);
        put(275, [0x20, 0x00, b'f', b'g', 0, 0, 0, 0]);
        source(&mut cpu, &mem, b"KfKgKaKh");
        (cpu.gpr[0], cpu.gpr[1]) = (gr0, DICT);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(bytes(&mem, OP1, out.len()), out, "{gr0:X}");
    }
    // The table's offset of nine bits: X'100' is 32K, the dictionary then
    // 4,096 entries with CDSS 1; A as the table's entry X'41' has it.
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    mem.write(u64::from(DICT + 0x8000 + 2 * 0x41), &[0x01, 0x23])
        .unwrap();
    source(&mut cpu, &mem, b"A");
    (cpu.gpr[0], cpu.gpr[1]) = (cdss(1) | 0x1_0000, DICT | 0x100 << 3);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.psw.cc, bytes(&mem, OP1, 2)), (0, vec![0x91, 0x80]));
    // ST and its offset are ignored in an expansion: the dictionary has
    // its 512 entries, so 301 is preceded by 300 (with the offset 2K a
    // compression dictionary would end at 256).
    let (mut cpu, mem) = machine(&CMPSC);
    mem.write(u64::from(DICT), &[0; 0x1000]).unwrap();
    mem.write(
        u64::from(DICT + 8 * 300),
        &[0x02, b'A', b'B', 0, 0, 0, 0, 0],
    )
    .unwrap();
    mem.write(
        u64::from(DICT + 8 * 301),
        &[0x21, 0x2C, b'C', 0, 0, 0, 0, 2],
    )
    .unwrap();
    source(&mut cpu, &mem, &pack(&[301], 9, 0));
    (cpu.gpr[0], cpu.gpr[1]) = (E | cdss(1) | 0x1_0000, DICT | 0x10 << 3);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(bytes(&mem, OP1, 3), b"ABC");
}

#[test]
fn compression_and_its_exceptions() {
    // The second operand runs into a page that is invalid (X'5800') after
    // 4 bytes: the registers after the symbols done, nullified (H109).
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    mem.write(0x57FC, b"ZZZZ").unwrap();
    translation(&mut cpu, &mem);
    (cpu.gpr[0], cpu.gpr[4], cpu.gpr[5]) = (cdss(1), 0x57FC, 8);
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(P::PageTranslation)
    );
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (DICT | 4, OP1 + 4, 0x5800, 4)
    );
    assert_eq!(old_psw(&mem).0, 0x1000);
    // A data exception (a child beyond the dictionary) after a symbol:
    // the registers after it (N26).
    let (mut cpu, mem) = machine(&CMPSC);
    compression_dictionary(&mem);
    mem.write(
        u64::from(DICT + 8 * 0x51),
        &[0x30, 0x1F, 0xFF, b'R', 0, 0, 0, 0],
    )
    .unwrap();
    source(&mut cpu, &mem, b"TQRS");
    cpu.gpr[0] = cdss(1);
    assert_eq!(cpu.step(&mem), Step::ProgramInterruption(P::Data));
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (DICT | 1, OP1 + 1, OP2 + 1, 3)
    );
}

#[test]
fn the_addresses_wrap_at_16m() {
    // With 16M bytes of storage: the first operand across the top of the
    // 24-bit addresses goes on at zero.
    let mem = MainStorage::new(16 * 1024 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x1000, &CMPSC).unwrap();
    mem.write(u64::from(OP2), &pack(&[0x41, 0x42, 0x43, 0x44], 9, 0))
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("compression"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    (cpu.gpr[0], cpu.gpr[1]) = (E | cdss(1), DICT);
    (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0x00FF_FFFE, 0x40, OP2, 5);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (2, 0x3C));
    assert_eq!(bytes(&mem, 0xFF_FFFE, 2), b"AB");
    assert_eq!(bytes(&mem, 0, 2), b"CD");
}
