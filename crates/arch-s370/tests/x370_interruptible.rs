//! The three interruptible instructions on an S/370's registers of 32
//! bits and addresses of 24, as ESA/390 defines them (SA22-7201-08):
//! UPDATE TREE (pp. 7-141 to 7-143), COMPARE AND FORM CODEWORD (pp.
//! 7-36 to 7-39) and COMPARE UNTIL SUBSTRING EQUAL (pp. 7-51 to
//! 7-54).
//!
//! What each instruction means is tested in `ferrite_arch::sort` and
//! `ferrite_arch::strings`; here are the registers, what they must
//! contain, what an exception leaves and how the instruction resumes,
//! EXECUTE, PER and the facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const CFC_UPT: &str = "hercules-cfc-upt";
const CUSE_FACILITY: &str = "hercules-cuse";

const UPT: [u8; 2] = [0x01, 0x02];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// two facilities of the three instructions; a program interruption
/// leads to a disabled wait at X'2000'. Main storage has 64K bytes.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(CFC_UPT));
    cpu.facilities.insert(facility(CUSE_FACILITY));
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

/// CFC with its second-operand address: B2 and D2.
fn cfc(b2: u8, d2: u16) -> [u8; 4] {
    [0xB2, 0x1A, b2 << 4 | (d2 >> 8) as u8, d2 as u8]
}

/// CUSE with R1 and R2.
fn cuse(r1: u8, r2: u8) -> [u8; 4] {
    [0xB2, 0x57, 0x00, r1 << 4 | r2]
}

fn words(mem: &MainStorage, address: u64) -> (u32, u32) {
    (
        mem.read_u32(address).unwrap(),
        mem.read_u32(address + 4).unwrap(),
    )
}

fn put(mem: &MainStorage, address: u64, words: &[u32]) {
    for (i, w) in words.iter().enumerate() {
        mem.write(address + 4 * i as u64, &w.to_be_bytes()).unwrap();
    }
}

fn fill(mem: &MainStorage, address: u64, length: usize, byte: u8) {
    mem.write(address, &vec![byte; length]).unwrap();
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

/// The program old PSW.
fn old_psw(mem: &MainStorage) -> Psw {
    let mut b = [0u8; 8];
    mem.read(40, &mut b).unwrap();
    Psw::from_bytes(b)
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
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
}

/// Page 11 made valid, and the CPU back at the instruction that the
/// program old PSW designates.
fn page_in_and_resume(cpu: &mut Cpu, mem: &MainStorage) -> Step {
    mem.write(0xE100 + 2 * 11, &(11u16 << 3).to_be_bytes())
        .unwrap();
    cpu.psw = old_psw(mem);
    cpu.step(mem)
}

/// A tree at X'3000': the nodes at X'3008', X'3010' and X'3020' are on
/// the path from the index X'40'. The pair in general registers 0 and 1
/// is `key` and X'77'.
fn tree(cpu: &mut Cpu, mem: &MainStorage, key: u32, nodes: [(u32, u32); 3]) {
    for (at, node) in [0x3008, 0x3010, 0x3020].into_iter().zip(nodes) {
        put(mem, at, &[node.0, node.1]);
    }
    cpu.gpr[0] = key;
    cpu.gpr[1] = 0x77;
    cpu.gpr[2] = 0x2222_2222;
    cpu.gpr[3] = 0x3333_3333;
    cpu.gpr[4] = 0xFF00_3000;
    cpu.gpr[5] = 0x40;
}

#[test]
fn update_tree() {
    // The nodes 5 (lower), 9 (higher: exchanged with the pair) and 3
    // (lower) on the path: the root is reached, condition code 1, and
    // the pair is what was highest. Bits 0-7 of the base are ignored.
    let (cpu, mem, step) = exec(&UPT, |cpu, mem| {
        tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (9, 0x99, 0));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x2222_2222, 0x3333_3333));
    assert_eq!(cpu.gpr[4], 0xFF00_3000);
    assert_eq!((cpu.psw.cc, cpu.psw.address), (1, 0x1002));
    assert_eq!(words(&mem, 0x3010), (7, 0x77));
    assert_eq!(words(&mem, 0x3020), (5, 0x55));
    assert_eq!(words(&mem, 0x3008), (3, 0x33));
    // A node whose first word equals general register 0: its two words
    // in general registers 2 and 3, its index in 5, condition code 0.
    let (cpu, mem, step) = exec(&UPT, |cpu, mem| {
        tree(cpu, mem, 7, [(3, 0x33), (7, 0xAB), (5, 0x55)]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[0], cpu.gpr[1]), (7, 0x77));
    assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[5]), (7, 0xAB, 0x10));
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(words(&mem, 0x3010), (7, 0xAB));
    // General register 0 negative: condition code 3 with the index
    // shifted, before a node is examined; the comparison is logical, so
    // a node of X'80000001' is higher than 7 and ends the next unit so.
    let (cpu, _, step) = exec(&UPT, |cpu, mem| {
        tree(cpu, mem, 0x8000_0007, [(3, 0x33), (9, 0x99), (5, 0x55)]);
        cpu.gpr[4] = 0x00FF_0000;
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 0x20, 3));
    let (cpu, mem, step) = exec(&UPT, |cpu, mem| {
        tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (0x8000_0001, 0x55)]);
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 0x10, 3));
    assert_eq!((cpu.gpr[0], cpu.gpr[1]), (0x8000_0001, 0x55));
    assert_eq!(words(&mem, 0x3020), (7, 0x77));
    assert_eq!(words(&mem, 0x3010), (9, 0x99));
    // An index of zero, and one that the shift makes zero: condition
    // code 1 without a node, wherever the base points and whatever the
    // sign of general register 0.
    for index in [0, 8] {
        for key in [7, 0x8000_0007] {
            let (cpu, _, step) = exec(&UPT, |cpu, mem| {
                tree(cpu, mem, key, [(3, 0x33), (9, 0x99), (5, 0x55)]);
                cpu.gpr[4] = 0x00FF_0000;
                cpu.gpr[5] = index;
            });
            assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 0, 1));
            assert_eq!(cpu.gpr[0], key);
        }
    }
}

#[test]
fn what_update_tree_specifies() {
    // The base and the index are multiples of 8.
    for (base, index) in [
        (0x3004, 0x40),
        (0x3000, 0x44),
        (0x3001, 0x40),
        (0x3000, 0x42),
    ] {
        let (cpu, mem, step) = exec(&UPT, |cpu, mem| {
            tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
            cpu.gpr[4] = base;
            cpu.gpr[5] = index;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(interruption(&mem), 2 << 16 | 0x0006);
        assert_eq!((cpu.gpr[0], cpu.gpr[5]), (7, index));
        assert_eq!(words(&mem, 0x3010), (9, 0x99));
    }
}

#[test]
fn update_tree_resumes_after_an_exception_that_nullifies() {
    // The tree at X'5FD0': the node of index X'40' is at X'6010', that
    // of X'20' at X'5FF0', in the invalid page. The first unit of
    // operation exchanges; the second is nullified: the old PSW
    // designates the instruction, and general register 5 the node of
    // the unit that was completed.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        translation(cpu, mem);
        put(mem, 0x6010, &[9, 0x99]);
        put(mem, 0x5FF0, &[12, 0xCC]);
        put(mem, 0x5FE0, &[10, 0xAA]);
        put(mem, 0x5FD8, &[5, 0x55]);
        cpu.gpr[0] = 7;
        cpu.gpr[1] = 0x77;
        cpu.gpr[4] = 0x5FD0;
        cpu.gpr[5] = 0x80;
    };
    let (mut cpu, mem, step) = exec(&UPT, setup);
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(interruption(&mem), 2 << 16 | 0x0011);
    assert_eq!(old_psw(&mem).address, 0x1000);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (9, 0x99, 0x40));
    assert_eq!(words(&mem, 0x6010), (7, 0x77));
    // With the page there, the instruction goes on from that node: 12
    // is higher than 9 and exchanged, 10 is lower than 12, 5 too.
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (12, 0xCC, 0));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (1, 0x1002));
    assert_eq!(words(&mem, 0x5FF0), (9, 0x99));
    assert_eq!(words(&mem, 0x5FE0), (10, 0xAA));
}

#[test]
fn update_tree_with_a_node_that_cannot_be_stored() {
    // The PSW key 1; the node at X'3020' is in a block of that key, the
    // one at X'3810' in a block of key 2, which may be fetched, not
    // stored. The first unit exchanges; the second is terminated by the
    // protection exception: general register 5 has its index, the pair
    // is not exchanged, and the old PSW designates the next instruction.
    let (cpu, mem, step) = exec(&UPT, |cpu, mem| {
        for block in [0x1000u64, 0x3000] {
            mem.set_key(block, StorageKey::from_byte(0x10)).unwrap();
        }
        mem.set_key(0x3800, StorageKey::from_byte(0x20)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
        // The base X'37F0': the index X'40' is the node at X'3830',
        // X'20' the one at X'3810', X'10' the one at X'3800'.
        put(mem, 0x3830, &[5, 0x55]);
        put(mem, 0x3810, &[9, 0x99]);
        cpu.gpr[0] = 7;
        cpu.gpr[1] = 0x77;
        cpu.gpr[4] = 0x37F0;
        cpu.gpr[5] = 0x80;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(interruption(&mem), 2 << 16 | 0x0004);
    assert_eq!(old_psw(&mem).address, 0x1002);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (7, 0x77, 0x20));
    assert_eq!(words(&mem, 0x3810), (9, 0x99));
    // A node that is lower is not stored, so the block's key does not
    // matter.
    let (cpu, _, step) = exec(&UPT, |cpu, mem| {
        mem.set_key(0x1000, StorageKey::from_byte(0x10)).unwrap();
        mem.set_key(0x3800, StorageKey::from_byte(0x20)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
        put(mem, 0x3830, &[5, 0x55]);
        put(mem, 0x3810, &[6, 0x66]);
        cpu.gpr[0] = 7;
        cpu.gpr[4] = 0x37F0;
        cpu.gpr[5] = 0x80;
    });
    assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, 0, 1));
}

/// Two operands of four halfwords at X'3000' and X'3100', with the
/// index zero.
fn operands(cpu: &mut Cpu, mem: &MainStorage, first: [u16; 4], third: [u16; 4]) {
    for (at, operand) in [(0x3000, first), (0x3100, third)] {
        let bytes: Vec<u8> = operand.iter().flat_map(|h| h.to_be_bytes()).collect();
        mem.write(at, &bytes).unwrap();
    }
    cpu.gpr[1] = 0xFF00_3000;
    cpu.gpr[2] = 0;
    cpu.gpr[3] = 0xAA00_3100;
}

const TEXT: [u16; 4] = [0x1122, 0x3344, 0x5566, 0x7788];
const LOW: [u16; 4] = [0x1122, 0x3344, 0x5566, 0x7780];

#[test]
fn compare_and_form_codeword() {
    // Equal up to the index limit 6: general register 3 with bit 0 one
    // in general register 2, condition code 0.
    let (cpu, _, step) = exec(&cfc(0, 6), |cpu, mem| operands(cpu, mem, TEXT, TEXT));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.psw.cc), (0xAA00_3100, 0));
    assert_eq!((cpu.gpr[1], cpu.gpr[3]), (0xFF00_3000, 0xAA00_3100));
    assert_eq!(cpu.psw.address, 0x1004);
    // The first operand low at the index 6, with the operand-control
    // bit zero: the codeword has the index after it and the complement
    // of the third operand's halfword; condition code 1.
    let (cpu, _, step) = exec(&cfc(0, 6), |cpu, mem| operands(cpu, mem, LOW, TEXT));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x0008_8877, 1));
    assert_eq!((cpu.gpr[1], cpu.gpr[3]), (0xFF00_3000, 0xAA00_3100));
    // The first operand high: the complement of its halfword, and the
    // bases interchanged; condition code 2.
    let (cpu, _, step) = exec(&cfc(0, 6), |cpu, mem| operands(cpu, mem, TEXT, LOW));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x0008_8877, 2));
    assert_eq!((cpu.gpr[1], cpu.gpr[3]), (0xAA00_3100, 0xFF00_3000));
    // The operand-control bit one, bit 31 of the address: the lower
    // halfword itself, and the bases interchanged when the first
    // operand is low.
    let (cpu, _, step) = exec(&cfc(0, 7), |cpu, mem| operands(cpu, mem, LOW, TEXT));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x0008_7780, 2));
    assert_eq!((cpu.gpr[1], cpu.gpr[3]), (0xAA00_3100, 0xFF00_3000));
    let (cpu, _, step) = exec(&cfc(0, 7), |cpu, mem| operands(cpu, mem, TEXT, LOW));
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x0008_7780, 1));
    assert_eq!((cpu.gpr[1], cpu.gpr[3]), (0xFF00_3000, 0xAA00_3100));
    // The limit is bits 17-30 of the address, from a base register too:
    // X'FFFF8005' is the limit 4 with the bit one, and what is unequal
    // at the index 6 is not compared.
    let (cpu, _, step) = exec(&cfc(9, 4), |cpu, mem| {
        operands(cpu, mem, LOW, TEXT);
        cpu.gpr[9] = 0xFFFF_8001;
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0xAA00_3100, 0)
    );
    let (cpu, _, step) = exec(&cfc(9, 4), |cpu, mem| {
        operands(cpu, mem, LOW, TEXT);
        cpu.gpr[9] = 2;
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x0008_8877, 1)
    );
    // A displacement of twelve bits: with the limit X'106' the fifth
    // halfwords are compared, which are unequal.
    let (cpu, _, step) = exec(&cfc(0, 0x106), |cpu, mem| {
        operands(cpu, mem, TEXT, TEXT);
        mem.write(0x3008, &[0x99, 0x01]).unwrap();
        mem.write(0x3108, &[0x99, 0x02]).unwrap();
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x000A_66FD, 1)
    );
    // An index above the limit: no operand is accessed, wherever the
    // bases point. What is on the left of the index in general register
    // 2 is not the index.
    let (cpu, _, step) = exec(&cfc(0, 6), |cpu, mem| {
        operands(cpu, mem, LOW, TEXT);
        cpu.gpr[1] = 0x00FF_0000;
        cpu.gpr[3] = 0x00FE_0000;
        cpu.gpr[2] = 0x0001_0008;
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x80FE_0000, 0)
    );
    let (cpu, _, step) = exec(&cfc(0, 6), |cpu, mem| {
        operands(cpu, mem, LOW, TEXT);
        cpu.gpr[2] = 0xABCD_0004;
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x0008_8877, 1)
    );
}

#[test]
fn what_compare_and_form_codeword_specifies() {
    // General registers 1, 2 and 3 are even.
    for odd in [1, 2, 3] {
        let (cpu, mem, step) = exec(&cfc(0, 6), |cpu, mem| {
            operands(cpu, mem, LOW, TEXT);
            cpu.gpr[odd] |= 1;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification), "{odd}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
        assert_eq!(cpu.gpr[2] & !1, 0);
    }
}

#[test]
fn compare_and_form_codeword_resumes_after_an_exception_that_nullifies() {
    // The first operand from X'57FC': its third halfword is in the
    // invalid page. Two units of operation are completed, and general
    // register 2 says so; the old PSW designates the instruction.
    let (mut cpu, mem, step) = exec(&cfc(0, 6), |cpu, mem| {
        translation(cpu, mem);
        mem.write(0x57FC, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x80])
            .unwrap();
        mem.write(0x3100, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88])
            .unwrap();
        cpu.gpr[1] = 0x57FC;
        cpu.gpr[2] = 0;
        cpu.gpr[3] = 0x3100;
        cpu.psw.cc = 3;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0011);
    assert_eq!(old_psw(&mem).address, 0x1000);
    assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]), (0x57FC, 4, 0x3100));
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x0008_8877, 1)
    );
    // The operand beyond main storage, with DAT off: the same for the
    // registers, and the old PSW designates the next instruction.
    let (cpu, mem, step) = exec(&cfc(0, 6), |cpu, mem| {
        mem.write(0xFFFC, &[0x11, 0x22, 0x33, 0x44]).unwrap();
        mem.write(0x3100, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66])
            .unwrap();
        cpu.gpr[1] = 0xFFFC;
        cpu.gpr[2] = 0;
        cpu.gpr[3] = 0x3100;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(old_psw(&mem).address, 0x1004);
    assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]), (0xFFFC, 4, 0x3100));
}

/// The operands of CUSE in general registers 2-3 and 4-5: at X'3000'
/// and X'3100', with ones on the left of the addresses; the substring
/// length and the padding byte X'40' in bits 24-31 of general registers
/// 0 and 1, with ones on their left.
fn substring(cpu: &mut Cpu, mem: &MainStorage, n: u8, first: &[u8], second: &[u8]) {
    mem.write(0x3000, first).unwrap();
    mem.write(0x3100, second).unwrap();
    cpu.gpr[0] = 0xFFFF_FF00 | u32::from(n);
    cpu.gpr[1] = 0xFFFF_FF40;
    cpu.gpr[2] = 0xFF00_3000;
    cpu.gpr[3] = first.len() as u32;
    cpu.gpr[4] = 0xAA00_3100;
    cpu.gpr[5] = second.len() as u32;
}

fn pairs(cpu: &Cpu) -> [u32; 4] {
    [cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]]
}

#[test]
fn compare_until_substring_equal() {
    // Equal substrings of three bytes at offset 3: the registers at
    // them, the addresses with zeros in bits 0-7; condition code 0.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 3, b"AxBCDE", b"XxYCDE");
        cpu.psw.cc = 2;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(pairs(&cpu), [0x3003, 3, 0x3103, 3]);
    assert_eq!((cpu.psw.cc, cpu.psw.address), (0, 0x1004));
    assert_eq!((cpu.gpr[0], cpu.gpr[1]), (0xFFFF_FF03, 0xFFFF_FF40));
    // The operands end with equal bytes, fewer than the substring
    // length: condition code 1, the registers at those bytes.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 4, b"AxBCDE", b"XxYCDE");
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x3003, 3, 0x3103, 3], 1));
    // They end with unequal bytes: condition code 2, the registers at
    // the operands' ends.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 3, b"AxBCDE", b"XxYCDf");
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x3006, 0, 0x3106, 0], 2));
    // The shorter operand is extended with the padding byte of general
    // register 1: "CD@@" is found in "XYCD"; and where the equal bytes
    // begin in the padding, the shorter operand is left at its end.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 4, b"ABCD@@", b"XYCD");
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x3002, 4, 0x3102, 2], 0));
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 2, b"WXYZ", b"ABCD@@@");
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x3004, 0, 0x3104, 3], 0));
    // A substring length of zero: condition code 0 without an access,
    // wherever the operands are; the addresses have zeros in bits 0-7
    // all the same. And both lengths zero: condition code 2.
    for (n, lengths, cc) in [(0, 8, 0), (3, 0, 2), (0, 0, 0)] {
        let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
            substring(cpu, mem, n, b"", b"");
            cpu.gpr[2] = 0xFFFF_0000;
            cpu.gpr[4] = 0xAAFE_0000;
            (cpu.gpr[3], cpu.gpr[5]) = (lengths, lengths);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(pairs(&cpu), [0x00FF_0000, lengths, 0x00FE_0000, lengths]);
        assert_eq!(cpu.psw.cc, cc);
    }
}

#[test]
fn a_negative_length_of_a_substring_comparison_is_zero_and_remains() {
    // The first operand's length is negative: it is all padding, it is
    // not accessed, and its length register remains. "@@" is found in
    // the second operand.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 2, b"", b"AB@@CD");
        cpu.gpr[2] = 0xFFFF_0000;
        cpu.gpr[3] = 0x8000_0006;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(pairs(&cpu), [0x00FF_0000, 0x8000_0006, 0x3102, 4]);
    assert_eq!(cpu.psw.cc, 0);
    // Both negative: as both zero, condition code 2.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        substring(cpu, mem, 2, b"", b"");
        (cpu.gpr[3], cpu.gpr[5]) = (0xFFFF_FFFF, 0x8000_0000);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(pairs(&cpu), [0x3000, 0xFFFF_FFFF, 0x3100, 0x8000_0000]);
    assert_eq!(cpu.psw.cc, 2);
}

#[test]
fn a_substring_comparison_of_an_operand_with_itself_accesses_nothing() {
    // R1 the same as R2: condition code 0 when the operand is as long
    // as the substring, 1 when it is shorter, 2 when its length is
    // zero. The operand is beyond main storage.
    for (n, length, cc) in [
        (4, 4, 0),
        (4, 0x100, 0),
        (4, 3, 1),
        (4, 0, 2),
        (0, 5, 0),
        (0, 0, 0),
    ] {
        let (cpu, _, step) = exec(&cuse(2, 2), |cpu, mem| {
            substring(cpu, mem, n, b"", b"");
            cpu.gpr[2] = 0xFFFF_0000;
            cpu.gpr[3] = length;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x00FF_0000, length));
        assert_eq!(cpu.psw.cc, cc, "{n} {length}");
    }
}

#[test]
fn what_compare_until_substring_equal_specifies() {
    // R1 and R2 are even.
    for (r1, r2) in [(3, 4), (2, 5), (3, 3)] {
        let (cpu, mem, step) = exec(&cuse(r1, r2), |cpu, mem| {
            substring(cpu, mem, 3, b"AxBCDE", b"XxYCDE");
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!(interruption(&mem), 4 << 16 | 0x0006);
        assert_eq!(pairs(&cpu), [0xFF00_3000, 6, 0xAA00_3100, 6]);
    }
    // Bits 16-23 of the instruction are ignored.
    let (cpu, _, step) = exec(&[0xB2, 0x57, 0xFF, 0x24], |cpu, mem| {
        substring(cpu, mem, 3, b"AxBCDE", b"XxYCDE");
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
}

#[test]
fn a_substring_comparison_goes_on_through_any_length() {
    // Operands of X'12000' bytes in a main storage of 256K bytes: equal
    // bytes that begin X'FFFE' bytes in, and others X'11000' bytes in,
    // are found in one execution.
    for (n, at) in [(4u8, 0xFFFEu32), (5, 0x1_1000)] {
        let mem = MainStorage::new(256 * 1024);
        let (mut cpu, _) = machine();
        mem.write(0x1000, &cuse(2, 4)).unwrap();
        fill(&mem, 0x1_0000, 0x1_2000, 0x11);
        fill(&mem, 0x2_4000, 0x1_2000, 0x22);
        fill(&mem, 0x2_4000 + 0xFFFE, 4, 0x11);
        fill(&mem, 0x2_4000 + 0x1_1000, 5, 0x11);
        cpu.gpr[0] = u32::from(n);
        (cpu.gpr[2], cpu.gpr[3]) = (0x1_0000, 0x1_2000);
        (cpu.gpr[4], cpu.gpr[5]) = (0x2_4000, 0x1_2000);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(
            pairs(&cpu),
            [0x1_0000 + at, 0x1_2000 - at, 0x2_4000 + at, 0x1_2000 - at]
        );
    }
}

#[test]
fn an_access_exception_after_a_long_way_counts_all_of_it() {
    // Main storage of 256K bytes and four segments of 64K bytes, each
    // page at its own address but the one at X'20000' invalid. The
    // first operand from X'10000' comes to it X'10000' bytes on: that
    // is no byte of the first 4K bytes, and the registers are after
    // the unequal bytes compared.
    let mem = MainStorage::new(256 * 1024);
    let (mut cpu, _) = machine();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x1000, &cuse(2, 4)).unwrap();
    let mut segments = Vec::new();
    for segment in 0..16u32 {
        let entry = if segment < 4 {
            0xF000_0000 | (0x3_8100 + 0x40 * segment)
        } else {
            1
        };
        segments.extend(entry.to_be_bytes());
    }
    mem.write(0x3_8000, &segments).unwrap();
    let mut pages = Vec::new();
    for page in 0..128u16 {
        let entry = if page == 64 { 0x0004 } else { page << 3 };
        pages.extend(entry.to_be_bytes());
    }
    mem.write(0x3_8100, &pages).unwrap();
    cpu.cr[0] = 0x0040_0000;
    cpu.cr[1] = 0x3_8000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    fill(&mem, 0x1_0000, 0x1_0000, 0x11);
    fill(&mem, 0x2_1000, 0x1_0200, 0x22);
    cpu.gpr[0] = 4;
    (cpu.gpr[2], cpu.gpr[3]) = (0x1_0000, 0x1_0200);
    (cpu.gpr[4], cpu.gpr[5]) = (0x2_1000, 0x1_0200);
    assert_eq!(
        cpu.step(&mem),
        Step::ProgramInterruption(P::PageTranslation)
    );
    assert_eq!(old_psw(&mem).address, 0x1000);
    assert_eq!(pairs(&cpu), [0x2_0000, 0x200, 0x3_1000, 0x200]);
}

#[test]
fn a_substring_comparison_ends_after_all_that_24_bits_address() {
    // Main storage of 16M bytes in which no two bytes in sequence are
    // equal, and operands of 24M bytes one byte apart, which wrap round
    // it: the execution ends with condition code 3 after X'1000000'
    // bytes, the registers at the next ones, and the next execution
    // comes to the operands' ends.
    let mem = MainStorage::new(1 << 24);
    let pattern: Vec<u8> = (0..1u32 << 24).map(|a| a as u8).collect();
    mem.write(0, &pattern).unwrap();
    let (mut cpu, _) = machine();
    mem.write(0x1000, &cuse(2, 4)).unwrap();
    cpu.gpr[0] = 2;
    (cpu.gpr[2], cpu.gpr[3]) = (0x2_0000, 0x0180_0000);
    (cpu.gpr[4], cpu.gpr[5]) = (0x2_0001, 0x0180_0000);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.cc, 3);
    assert_eq!(pairs(&cpu), [0x2_0000, 0x0080_0000, 0x2_0001, 0x0080_0000]);
    cpu.psw.address = 0x1000;
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.psw.cc, 2);
    assert_eq!(pairs(&cpu), [0x82_0000, 0, 0x82_0001, 0]);
}

/// Operands of X'11' and X'22' bytes for CUSE with the substring length
/// 4: the first at `a1`, the second at X'8000', both `length` long.
fn unequal(cpu: &mut Cpu, mem: &MainStorage, a1: u32, length: u32) {
    let within = (length as usize).min(0x1_0000 - a1 as usize);
    fill(mem, u64::from(a1), within, 0x11);
    fill(mem, 0x8000, length as usize, 0x22);
    cpu.gpr[0] = 4;
    cpu.gpr[1] = 0x40;
    cpu.gpr[2] = 0xFF00_0000 | a1;
    cpu.gpr[3] = length;
    cpu.gpr[4] = 0xAA00_8000;
    cpu.gpr[5] = length;
}

#[test]
fn an_access_exception_among_the_first_4k_bytes_of_a_substring_comparison() {
    // The first operand from X'5700': X'100' bytes before the invalid
    // page. The exception is recognized as if no byte were compared:
    // the registers are placed with the addresses and lengths as they
    // were, and the old PSW designates the instruction.
    let (mut cpu, mem, step) = exec(&cuse(2, 4), |cpu, mem| {
        translation(cpu, mem);
        unequal(cpu, mem, 0x5700, 0x200);
        cpu.psw.cc = 1;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0011);
    assert_eq!(old_psw(&mem).address, 0x1000);
    assert_eq!(pairs(&cpu), [0x5700, 0x200, 0x8000, 0x200]);
    // With the page there, the instruction is executed from its start.
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x5900, 0, 0x8200, 0], 2));
    // The byte X'FFF' is the last for which that is so.
    let (cpu, _, step) = exec(&cuse(2, 4), |cpu, mem| {
        translation(cpu, mem);
        unequal(cpu, mem, 0x4801, 0x1800);
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(pairs(&cpu), [0x4801, 0x1800, 0x8000, 0x1800]);
}

#[test]
fn an_access_exception_further_on_leaves_the_unequal_bytes_compared() {
    // The first operand from X'4800': X'1000' bytes before the invalid
    // page. An access exception is not recognized for a location more
    // than 4K bytes beyond the last byte processed (SA22-7201-08,
    // p. 7-53), so the bytes before it are compared: the registers are
    // after them, and the old PSW designates the instruction, which
    // resumes there.
    let (mut cpu, mem, step) = exec(&cuse(2, 4), |cpu, mem| {
        translation(cpu, mem);
        unequal(cpu, mem, 0x4800, 0x1800);
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(old_psw(&mem).address, 0x1000);
    assert_eq!(pairs(&cpu), [0x5800, 0x800, 0x9000, 0x800]);
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(step, Step::Executed);
    assert_eq!((pairs(&cpu), cpu.psw.cc), ([0x6000, 0, 0x9800, 0], 2));
    // Equal bytes before the failing one, fewer than the substring
    // length, are not among the unequal ones: the instruction resumes
    // at them.
    let (mut cpu, mem, step) = exec(&cuse(2, 4), |cpu, mem| {
        translation(cpu, mem);
        unequal(cpu, mem, 0x4800, 0x1800);
        fill(mem, 0x8FFD, 4, 0x11);
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(pairs(&cpu), [0x57FD, 0x803, 0x8FFD, 0x803]);
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (pairs(&cpu), cpu.psw.cc),
        ([0x57FD, 0x803, 0x8FFD, 0x803], 0)
    );
}

#[test]
fn an_exception_that_terminates_a_substring_comparison_leaves_nothing_compared() {
    // The first operand runs beyond main storage X'2000' bytes on, with
    // DAT off: the addressing exception terminates the operation, what
    // the registers have then is unpredictable (GA22-7000-10, p. 5-9),
    // and as on Hercules they tell of no byte compared. The old PSW
    // designates the next instruction.
    let (cpu, mem, step) = exec(&cuse(2, 4), |cpu, mem| {
        unequal(cpu, mem, 0xE000, 0x3000);
        cpu.psw.cc = 1;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0005);
    assert_eq!(old_psw(&mem).address, 0x1004);
    assert_eq!(pairs(&cpu), [0xE000, 0x3000, 0x8000, 0x3000]);
    // A protection exception likewise: the PSW key 1, and the second
    // operand's third block of 2K bytes fetch-protected with key 2.
    let (cpu, mem, step) = exec(&cuse(2, 4), |cpu, mem| {
        unequal(cpu, mem, 0x4000, 0x1800);
        for block in [0x1000u64, 0x4000, 0x4800, 0x5000, 0x8000, 0x8800] {
            mem.set_key(block, StorageKey::from_byte(0x10)).unwrap();
        }
        mem.set_key(0x9000, StorageKey::from_byte(0x28)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(old_psw(&mem).address, 0x1004);
    assert_eq!(pairs(&cpu), [0x4000, 0x1800, 0x8000, 0x1800]);
}

#[test]
fn the_first_operand_of_a_substring_comparison_is_accessed_first() {
    // One operand is beyond main storage, the other in a block that the
    // PSW key 1 may not fetch: the exception is the first operand's.
    for (a1, a2, exception) in [
        (0x1_0000, 0x6000, P::Addressing),
        (0x6000, 0x1_0000, P::Protection),
    ] {
        let (_, _, step) = exec(&cuse(2, 4), |cpu, mem| {
            mem.set_key(0x1000, StorageKey::from_byte(0x10)).unwrap();
            mem.set_key(0x6000, StorageKey::from_byte(0x28)).unwrap();
            cpu.psw = Psw::from_bytes([0x00, 0x18, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[0] = 2;
            (cpu.gpr[2], cpu.gpr[3]) = (a1, 0x10);
            (cpu.gpr[4], cpu.gpr[5]) = (a2, 0x10);
        });
        assert_eq!(step, Step::ProgramInterruption(exception));
    }
}

#[test]
fn by_execute_they_resume_at_execute() {
    // EX 0,X'800' of each: executed as alone, the next instruction is
    // the one after EXECUTE.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &UPT).unwrap();
        tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
    });
    assert_eq!((step, cpu.gpr[0], cpu.psw.cc), (Step::Executed, 9, 1));
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &cfc(0, 6)).unwrap();
        operands(cpu, mem, LOW, TEXT);
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x0008_8877, 1)
    );
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &cuse(2, 4)).unwrap();
        substring(cpu, mem, 3, b"AxBCDE", b"XxYCDE");
    });
    assert_eq!(
        (step, pairs(&cpu)),
        (Step::Executed, [0x3003, 3, 0x3103, 3])
    );
    // An exception that nullifies a unit of operation: the old PSW
    // designates EXECUTE, and the instruction resumes through it.
    let (mut cpu, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        translation(cpu, mem);
        mem.write(0x800, &cfc(0, 6)).unwrap();
        mem.write(0x57FC, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x80])
            .unwrap();
        mem.write(0x3100, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88])
            .unwrap();
        cpu.gpr[1] = 0x57FC;
        cpu.gpr[2] = 0;
        cpu.gpr[3] = 0x3100;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0011);
    assert_eq!((old_psw(&mem).address, cpu.gpr[2]), (0x1000, 4));
    let step = page_in_and_resume(&mut cpu, &mem);
    assert_eq!(
        (step, cpu.gpr[2], cpu.psw.cc),
        (Step::Executed, 0x0008_8877, 1)
    );
    assert_eq!(cpu.psw.address, 0x1004);
}

#[test]
fn what_they_store_and_place_are_per_events() {
    let per = |text: Vec<u8>, cr9: u32, area: (u32, u32)| {
        exec(&text, |cpu, mem| {
            if text[1] == 0x02 {
                tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
            } else if text[1] == 0x1A {
                operands(cpu, mem, TEXT, LOW);
            } else {
                substring(cpu, mem, 3, b"AxBCDE", b"XxYCDE");
            }
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    // Storage alteration (CR9 bit 2) for the node that UPT exchanges;
    // the instruction is completed.
    let (cpu, mem, step) = per(UPT.to_vec(), 0x2000_0000, (0x3017, 0x3017));
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
    assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
    assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
    assert_eq!((cpu.gpr[0], cpu.gpr[5]), (9, 0));
    // Not for a node that is not exchanged, nor for CFC and CUSE, which
    // store nothing.
    let (_, _, step) = per(UPT.to_vec(), 0x2000_0000, (0x3020, 0x3027));
    assert_eq!(step, Step::Executed);
    for text in [cfc(0, 6).to_vec(), cuse(2, 4).to_vec()] {
        let (_, _, step) = per(text.clone(), 0x2000_0000, (0, 0x00FF_FFFF));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // General-register alteration (CR9 bit 3) for each register that
    // gets another value: the pair and the index of UPT; the codeword
    // and the bases that CFC interchanges; the pairs of CUSE.
    for (text, registers, others) in [
        (UPT.to_vec(), vec![0, 1, 5], 0x1000_32FF),
        (cfc(0, 6).to_vec(), vec![1, 2, 3], 0x1000_8FFF),
        (cuse(2, 4).to_vec(), vec![2, 3, 4, 5], 0x1000_C3FF),
    ] {
        for register in registers {
            let (_, mem, step) = per(text.clone(), 0x1000_0000 | 0x8000 >> register, (0, 0));
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Per),
                "{text:02X?} {register}"
            );
            assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
        }
        let (_, _, step) = per(text.clone(), others, (0, 0));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

fn all() -> Vec<(Vec<u8>, &'static str)> {
    vec![
        (UPT.to_vec(), CFC_UPT),
        (cfc(0, 6).to_vec(), CFC_UPT),
        (cuse(2, 4).to_vec(), CUSE_FACILITY),
    ]
}

#[test]
fn all_of_them_in_the_problem_state() {
    for (text, _) in all() {
        let (_, _, step) = exec(&text, |cpu, mem| {
            tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
            (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x3000, 0, 0x3100);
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
                tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
                cpu.facilities = S370_STANDARD_FACILITIES;
                if other {
                    let other = if id == CFC_UPT {
                        CUSE_FACILITY
                    } else {
                        CFC_UPT
                    };
                    cpu.facilities.insert(facility(other));
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(old_psw(&mem).address, 0x1000 + length);
            assert_eq!((cpu.gpr[0], cpu.gpr[5]), (7, 0x40));
            assert_eq!(words(&mem, 0x3010), (9, 0x99));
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
    // What X'01' has besides, and X'B21B' and X'B256', is not in the
    // catalogue: an operation exception, and nothing for the operator.
    for text in [
        vec![0x01, 0x00],
        vec![0x01, 0x01],
        vec![0x01, 0x03],
        vec![0x01, 0xFF],
        vec![0xB2, 0x1B, 0x00, 0x06],
        vec![0xB2, 0x56, 0x00, 0x24],
    ] {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            tree(cpu, mem, 7, [(3, 0x33), (9, 0x99), (5, 0x55)]);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            interruption(&mem),
            (text.len() as u32) << 16 | 0x0001,
            "{text:02X?}"
        );
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
