//! z/Architecture's compare-and-swap-and-store facility on an S/370:
//! COMPARE AND SWAP AND STORE (CSST, X'C8x2') with the function code
//! 0, as SA22-7832-12 defines it (pp. 7-145 to 7-148).
//!
//! Here are the decoding, the registers 0 and 1, the parameter list,
//! the condition codes, the exceptions and their order, the key bits,
//! PER, EXECUTE and the facility, and two CPUs on threads of their own
//! that count under the instruction.

use std::sync::Arc;
use std::thread;

use ferrite_arch_s370::{
    Configuration, Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES,
    S370_STANDARD_FACILITIES, Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const FACILITY: &str = "compare-and-swap-and-store";

/// The first operand at X'3000' (register 6), what is beside it, the
/// second operand at X'3100' (register 9) and the parameter list at
/// X'3200' (register 1).
const FIRST: [u8; 8] = [0x00, 0x00, 0x00, 0x05, 0xA1, 0xA2, 0xA3, 0xA4];
const SECOND: [u8; 9] = [0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0x99];
const LIST: [u8; 32] = [
    0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xCB, 0xCC, 0xCD, 0xCE, 0xCF, 0xC0,
    0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8,
];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with
/// condition code 3 and the facility; a program interruption leads to a
/// disabled wait at X'2000'. Register 3 has 5, which the first operand
/// has too.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x3000, &FIRST).unwrap();
    mem.write(0x3100, &SECOND).unwrap();
    mem.write(0x3200, &LIST).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[1] = 0x3200;
    cpu.gpr[3] = 5;
    cpu.gpr[6] = 0x3000;
    cpu.gpr[7] = 0x6000;
    cpu.gpr[9] = 0x3100;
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

/// CSST D1(B1),D2(B2),R3.
fn csst(b1: u8, d1: u16, b2: u8, d2: u16, r3: u8) -> [u8; 6] {
    [
        0xC8,
        r3 << 4 | 0x2,
        b1 << 4 | (d1 >> 8) as u8,
        d1 as u8,
        b2 << 4 | (d2 >> 8) as u8,
        d2 as u8,
    ]
}

/// CSST 0(6),0(9),3: the operands where [`machine`] has them.
const PLAIN: [u8; 6] = [0xC8, 0x32, 0x60, 0x00, 0x90, 0x00];

fn first(mem: &MainStorage) -> u64 {
    mem.read_u64(0x3000).unwrap()
}

fn second(mem: &MainStorage) -> u64 {
    mem.read_u64(0x3100).unwrap()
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

/// Nothing of the operands and of register 3 is changed.
fn untouched(cpu: &Cpu, mem: &MainStorage, r3: u32) {
    assert_eq!(first(mem), 0x0000_0005_A1A2_A3A4);
    assert_eq!(second(mem), 0xF1F2_F3F4_F5F6_F7F8);
    assert_eq!(cpu.gpr[3], r3);
}

#[test]
fn equal_swaps_and_stores_and_unequal_loads() {
    // The store value has two to the power of the store characteristic
    // bytes, from byte 16 of the list.
    for (sc, stored) in [
        (0u32, 0xD1F2_F3F4_F5F6_F7F8u64),
        (1, 0xD1D2_F3F4_F5F6_F7F8),
        (2, 0xD1D2_D3D4_F5F6_F7F8),
        (3, 0xD1D2_D3D4_D5D6_D7D8),
    ] {
        let (cpu, mem, step) = exec(&PLAIN, |cpu, _| cpu.gpr[0] = sc << 8);
        assert_eq!(step, Step::Executed, "{sc}");
        // The replacement value is bytes 0-3 of the list; the word
        // beside the first operand stays.
        assert_eq!(first(&mem), 0xC1C2_C3C4_A1A2_A3A4, "{sc}");
        assert_eq!(second(&mem), stored, "{sc}");
        assert_eq!(mem.read_u8(0x3108).unwrap(), 0x99);
        assert_eq!((cpu.psw.cc, cpu.gpr[3], cpu.psw.address), (0, 5, 0x1006));
        // Not equal: the first operand goes to register 3, and nothing
        // is stored.
        let (cpu, mem, step) = exec(&PLAIN, |cpu, _| {
            cpu.gpr[0] = sc << 8;
            cpu.gpr[3] = 7;
        });
        assert_eq!(step, Step::Executed, "{sc}");
        untouched(&cpu, &mem, 5);
        assert_eq!((cpu.psw.cc, cpu.psw.address), (1, 0x1006));
    }
    // The list is what register 1 says, and is not changed.
    let (_, mem, _) = exec(&PLAIN, |cpu, mem| {
        cpu.gpr[1] = 0x4010;
        mem.write(0x4010, &[0x11, 0x22, 0x33, 0x44]).unwrap();
        mem.write(0x4020, &[0x55]).unwrap();
    });
    assert_eq!(first(&mem) >> 32, 0x1122_3344);
    assert_eq!(second(&mem), 0x55F2_F3F4_F5F6_F7F8);
    let mut list = [0u8; 32];
    mem.read(0x3200, &mut list).unwrap();
    assert_eq!(list, LIST);
}

#[test]
fn the_reserved_bits_of_the_registers_are_ignored() {
    // Bits 0-15 of register 0; bits 0-7 of register 1, and its bits
    // 28-31, in whose place the address has zeros.
    for (r0, r1) in [
        (0xFFFF_0200u32, 0x0000_3200u32),
        (0x0000_0200, 0x0000_320F),
        (0x0000_0200, 0xFF00_3200),
        (0xA5A5_0200, 0x5A00_3207),
    ] {
        let (cpu, mem, step) = exec(&PLAIN, |cpu, _| {
            cpu.gpr[0] = r0;
            cpu.gpr[1] = r1;
        });
        assert_eq!(step, Step::Executed, "{r0:08X} {r1:08X}");
        assert_eq!(first(&mem), 0xC1C2_C3C4_A1A2_A3A4);
        assert_eq!(second(&mem), 0xD1D2_D3D4_F5F6_F7F8);
        assert_eq!((cpu.psw.cc, cpu.gpr[0], cpu.gpr[1]), (0, r0, r1));
    }
}

#[test]
fn what_is_not_assigned_and_what_is_off_its_boundary() {
    let specification = |text: [u8; 6], r0: u32, r3: u32| {
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            cpu.gpr[0] = r0;
            cpu.gpr[3] = r3;
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?} {r0:X}"
        );
        assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 6, 3));
        untouched(&cpu, &mem, r3);
    };
    for r3 in [5u32, 7] {
        // The function code 1 asks for a register of 64 bits; 2 is
        // facility 2's; the others are not assigned.
        for fc in [1u32, 2, 3, 4, 0x80, 0xFF] {
            specification(PLAIN, fc, r3);
            specification(PLAIN, 0x0300 | fc, r3);
        }
        // The store characteristic 4 is facility 2's.
        for sc in [4u32, 5, 0x80, 0xFF] {
            specification(PLAIN, sc << 8, r3);
        }
        // The first operand is a word on its boundary.
        for d in [1u16, 2, 3] {
            specification(csst(6, d, 9, 0, 3), 0, r3);
        }
        // The second operand is on the boundary of its size.
        for (sc, d) in [(1u32, 1u16), (2, 1), (2, 2), (3, 1), (3, 2), (3, 4)] {
            specification(csst(6, 0, 9, d, 3), sc << 8, r3);
        }
    }
    // On the boundary of its size it is good; a byte is anywhere.
    for (sc, d, stored) in [
        (0u32, 1u16, 0xF1D1_F3F4_F5F6_F7F8u64),
        (1, 2, 0xF1F2_D1D2_F5F6_F7F8),
        (2, 4, 0xF1F2_F3F4_D1D2_D3D4),
    ] {
        let (cpu, mem, step) = exec(&csst(6, 0, 9, d, 3), |cpu, _| cpu.gpr[0] = sc << 8);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{sc} {d}");
        assert_eq!(second(&mem), stored, "{sc} {d}");
    }
    // The exception comes before an access exception of an operand.
    let (_, _, step) = exec(&csst(8, 1, 9, 0, 3), |cpu, _| cpu.gpr[8] = 0x00F0_0000);
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    let (_, _, step) = exec(&PLAIN, |cpu, _| {
        cpu.gpr[0] = 1;
        cpu.gpr[1] = 0x00F0_0000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
}

#[test]
fn one_location_and_one_register_for_two_things() {
    // Both operands are one word: the first operand's store comes
    // first, so the store value is what is left.
    let (cpu, mem, step) = exec(&csst(6, 0, 6, 0, 3), |cpu, _| cpu.gpr[0] = 0x0200);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(first(&mem), 0xD1D2_D3D4_A1A2_A3A4);
    // The list is the first operand: all fetches are before the stores.
    let (cpu, mem, step) = exec(&csst(1, 0, 9, 0, 3), |cpu, _| {
        cpu.gpr[0] = 0x0200;
        cpu.gpr[3] = 0xC1C2_C3C4;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(mem.read_u32(0x3200).unwrap(), 0xC1C2_C3C4);
    assert_eq!(second(&mem), 0xD1D2_D3D4_F5F6_F7F8);
    // The list is the second operand: the store value is the list's.
    let (_, mem, _) = exec(&csst(6, 0, 1, 16, 3), |cpu, _| cpu.gpr[0] = 0x0300);
    assert_eq!(mem.read_u64(0x3210).unwrap(), 0xD1D2_D3D4_D5D6_D7D8);
    // R3 is register 0, which has the function code and is compared:
    // not equal, and it is loaded.
    let (cpu, mem, step) = exec(&csst(6, 0, 9, 0, 0), |_, _| {});
    assert_eq!((step, cpu.psw.cc, cpu.gpr[0]), (Step::Executed, 1, 5));
    assert_eq!(second(&mem), 0xF1F2_F3F4_F5F6_F7F8);
    // R3 is the first operand's base, and register 1.
    let (cpu, _, _) = exec(&csst(6, 0, 9, 0, 6), |_, _| {});
    assert_eq!((cpu.psw.cc, cpu.gpr[6]), (1, 5));
    let (cpu, _, _) = exec(&csst(6, 0, 9, 0, 1), |_, _| {});
    assert_eq!((cpu.psw.cc, cpu.gpr[1]), (1, 5));
    // Equal with them: the first operand is what the register has.
    let (cpu, mem, _) = exec(&csst(6, 0, 9, 0, 6), |_, mem| {
        mem.write(0x3000, &0x3000u32.to_be_bytes()).unwrap();
    });
    assert_eq!((cpu.psw.cc, cpu.gpr[6]), (0, 0x3000));
    assert_eq!(first(&mem) >> 32, 0xC1C2_C3C4);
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

/// The PSW key 2, which the block of the operands and the list has
/// too; the block X'6000' gets `key`.
fn key_2(cpu: &mut Cpu, mem: &MainStorage, key: u8) {
    cpu.psw = Psw::from_bytes([0x00, 0x28, 0x30, 0, 0, 0, 0x10, 0x00]);
    mem.set_key(0x3000, StorageKey::from_byte(0x20)).unwrap();
    mem.set_key(0x6000, StorageKey::from_byte(key)).unwrap();
}

/// CSST with the first operand, the second or the list at X'6000'
/// (register 7), where each test puts what stops the access.
fn at_6000(which: &str) -> ([u8; 6], impl Fn(&mut Cpu, &MainStorage)) {
    let text = match which {
        "first" => csst(7, 0, 9, 0, 3),
        "second" => csst(6, 0, 7, 0, 3),
        _ => PLAIN,
    };
    let list = which == "list";
    (text, move |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[0] = 0x0200;
        mem.write(0x6000, &FIRST).unwrap();
        if list {
            mem.write(0x6000, &LIST).unwrap();
            cpu.gpr[1] = 0x6000;
        }
    })
}

#[test]
fn the_accesses_are_checked_whether_equal_or_not() {
    for r3 in [5u32, 7] {
        for which in ["first", "second", "list"] {
            let (text, place) = at_6000(which);
            // Beyond the storage.
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                place(cpu, mem);
                cpu.gpr[3] = r3;
                cpu.gpr[7] = 0x00F0_0000;
                if which == "list" {
                    cpu.gpr[1] = 0x00F0_0000;
                }
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::Addressing),
                "{which} {r3}"
            );
            assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 5, 3));
            untouched(&cpu, &mem, r3);
            // A block with another key: the operands are stored into,
            // the list is fetched.
            for key in [0x10u8, 0x18] {
                let (cpu, mem, step) = exec(&text, |cpu, mem| {
                    place(cpu, mem);
                    cpu.gpr[3] = r3;
                    key_2(cpu, mem, key);
                });
                if which == "list" && key == 0x10 {
                    assert_eq!(step, Step::Executed, "{which} {r3}");
                    assert_eq!(cpu.psw.cc, u8::from(r3 != 5));
                } else {
                    assert_eq!(
                        step,
                        Step::ProgramInterruption(P::Protection),
                        "{which} {r3} {key:02X}"
                    );
                    assert_eq!((interruption(&mem), old_cc(&mem)), (6 << 16 | 4, 3));
                    untouched(&cpu, &mem, r3);
                    assert_eq!(mem.read_u32(0x6000).unwrap() & 0x00FF_FFFF, {
                        if which == "list" { 0xC2C3C4 } else { 5 }
                    });
                }
            }
            // An invalid page: nullified.
            let (cpu, mem, step) = exec(&text, |cpu, mem| {
                place(cpu, mem);
                cpu.gpr[3] = r3;
                page_6_invalid(cpu, mem);
            });
            assert_eq!(
                step,
                Step::ProgramInterruption(P::PageTranslation),
                "{which} {r3}"
            );
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000);
            untouched(&cpu, &mem, r3);
        }
        // All 32 bytes of the list are fetched: its second half in the
        // invalid page.
        let (cpu, mem, step) = exec(&PLAIN, |cpu, mem| {
            cpu.gpr[3] = r3;
            cpu.gpr[1] = 0x5FF0;
            mem.write(0x5FF0, &LIST[..16]).unwrap();
            page_6_invalid(cpu, mem);
        });
        assert_eq!(step, Step::ProgramInterruption(P::PageTranslation), "{r3}");
        untouched(&cpu, &mem, r3);
    }
}

#[test]
fn the_access_exceptions_come_in_an_order() {
    // The first operand's before the second's, and both before the
    // list's, as the oracle has them. Register 8 has an address beyond
    // the storage, the block X'6000' another key.
    let order = |text: [u8; 6], list_beyond: bool| {
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            cpu.gpr[0] = 0x0200;
            cpu.gpr[8] = 0x00F0_0000;
            if list_beyond {
                cpu.gpr[1] = 0x00F0_0000;
            }
            mem.write(0x6000, &FIRST).unwrap();
            key_2(cpu, mem, 0x10);
        });
        untouched(&cpu, &mem, 5);
        step
    };
    let addressing = Step::ProgramInterruption(P::Addressing);
    let protection = Step::ProgramInterruption(P::Protection);
    // The first operand beyond the storage, the second protected.
    assert_eq!(order(csst(8, 0, 7, 0, 3), false), addressing);
    // The first operand protected, the second beyond the storage.
    assert_eq!(order(csst(7, 0, 8, 0, 3), false), protection);
    // An operand protected, the list beyond the storage.
    assert_eq!(order(csst(6, 0, 7, 0, 3), true), protection);
    assert_eq!(order(csst(7, 0, 9, 0, 3), true), protection);
    // The list alone.
    assert_eq!(order(PLAIN, true), addressing);
}

#[test]
fn the_displacements_have_twelve_bits() {
    // Without a base: the first operand at X'FFC', the second at X'FF8'.
    let (cpu, mem, step) = exec(&csst(0, 0xFFC, 0, 0xFF8, 3), |cpu, mem| {
        cpu.gpr[0] = 0x0200;
        mem.write(0xFFC, &[0, 0, 0, 5]).unwrap();
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(mem.read_u64(0xFF8).unwrap(), 0xD1D2_D3D4_C1C2_C3C4);
    untouched(&cpu, &mem, 5);
}

#[test]
fn the_key_bits_say_what_was_stored() {
    // The block X'6000' with the key X'00' before, and after: X'06'
    // with the change bit, X'04' with the reference bit alone.
    let key_after = |which: &str, r3: u32| {
        let (text, place) = at_6000(which);
        let (cpu, mem, step) = exec(&text, |cpu, mem| {
            place(cpu, mem);
            cpu.gpr[3] = r3;
            mem.set_key(0x6000, StorageKey::from_byte(0x00)).unwrap();
        });
        assert_eq!(step, Step::Executed, "{which} {r3}");
        assert_eq!(cpu.psw.cc, u8::from(r3 != 5), "{which} {r3}");
        mem.key(0x6000).unwrap().to_byte()
    };
    // Equal: both operands are stored into, the list is fetched.
    assert_eq!(key_after("first", 5), 0x06);
    assert_eq!(key_after("second", 5), 0x06);
    assert_eq!(key_after("list", 5), 0x04);
    // Not equal: the second operand is not touched ("a change bit is
    // set, only if a store occurs"); the first counts as stored back,
    // as the oracle has it and COMPARE AND SWAP here.
    assert_eq!(key_after("second", 7), 0x00);
    assert_eq!(key_after("first", 7), 0x06);
    assert_eq!(key_after("list", 7), 0x04);
}

#[test]
fn the_stores_and_the_load_are_per_events() {
    // The PER code of the interruption, or none: storage alteration of
    // the area `from` to `to`, general-register alteration of `mask`.
    let per = |r3: u32, cr9: u32, from: u32, to: u32| {
        let (_, mem, step) = exec(&PLAIN, |cpu, _| {
            cpu.gpr[0] = 0x0200;
            cpu.gpr[3] = r3;
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            cpu.cr[10] = from;
            cpu.cr[11] = to;
        });
        match step {
            Step::Executed => None,
            Step::ProgramInterruption(P::Per) => {
                assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
                assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
                assert_eq!(old_cc(&mem), u8::from(r3 != 5));
                Some(mem.read_u16(150).unwrap() >> 12)
            }
            other => panic!("{other:?}"),
        }
    };
    // Equal: both stores are events.
    assert_eq!(per(5, 0x2000_0000, 0x3000, 0x30FF), Some(2));
    assert_eq!(per(5, 0x2000_0000, 0x3100, 0x31FF), Some(2));
    assert_eq!(per(5, 0x2000_0000, 0x3200, 0x32FF), None);
    // Not equal: the first operand counts as stored back; nothing is
    // stored at the second, so it is no event (the oracle reports one,
    // H64).
    assert_eq!(per(7, 0x2000_0000, 0x3000, 0x30FF), Some(2));
    assert_eq!(per(7, 0x2000_0000, 0x3100, 0x31FF), None);
    // Register 3 is altered when it is loaded, and not when equal.
    assert_eq!(per(7, 0x1000_1000, 0, 0), Some(1));
    assert_eq!(per(7, 0x1000_EFFF, 0, 0), None);
    assert_eq!(per(5, 0x1000_1000, 0, 0), None);
}

#[test]
fn by_execute() {
    // EX 4,X'800' ORs register 4 into the second byte: R3 and the bits
    // of the operation code beside it.
    let (cpu, mem, step) = exec(&[0x44, 0x40, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &csst(6, 0, 9, 0, 0)).unwrap();
        cpu.gpr[4] = 0x0000_0050;
        cpu.gpr[5] = 5;
        cpu.gpr[3] = 7;
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.psw.address),
        (Step::Executed, 0, 0x1004)
    );
    assert_eq!(first(&mem), 0xC1C2_C3C4_A1A2_A3A4);
    // An exception of the target has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &PLAIN).unwrap();
        cpu.gpr[0] = 0x0400;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Specification));
    assert_eq!(interruption(&mem), 4 << 16 | 6);
}

#[test]
fn in_the_problem_state() {
    let (cpu, mem, step) = exec(&PLAIN, |cpu, _| {
        cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(first(&mem), 0xC1C2_C3C4_A1A2_A3A4);
}

#[test]
fn without_the_facility_it_is_an_operation_exception() {
    // On an S/370 with the standard facilities, and with the facilities
    // of the instructions beside it.
    for others in [false, true] {
        let (cpu, mem, step) = exec(&PLAIN, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            if others {
                for id in ["interlocked-access-1", "general-instructions-extension"] {
                    cpu.facilities.insert(facility(id));
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation));
        assert_eq!(
            (interruption(&mem), mem.read_u32(44).unwrap()),
            (6 << 16 | 1, 0x1006)
        );
        untouched(&cpu, &mem, 5);
        // The operator learns which facility has the instruction
        // (FE0213I).
        let noted = cpu.not_installed.expect("noted");
        assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
        assert_eq!(noted.text[..6], PLAIN[..]);
    }
}

#[test]
fn the_facility_alone_has_it_and_the_extension_has_the_facility() {
    let (cpu, _, step) = exec(&PLAIN, |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.facilities.insert(facility(FACILITY));
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    // LPD beside it stays its facility's.
    let (cpu, _, step) = exec(&[0xC8, 0x24, 0x60, 0x00, 0x60, 0x04], |cpu, _| {
        cpu.facilities = S370_STANDARD_FACILITIES;
        cpu.facilities.insert(facility(FACILITY));
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(
        cpu.not_installed.expect("noted").facility.id,
        "interlocked-access-1"
    );
    // It requires no other facility (SA22-7832-12, p. 1-8).
    let own = S370_FACILITIES.iter().find(|f| f.id == FACILITY).unwrap();
    assert!(own.requires.is_empty(), "{:?}", own.requires);
    // It says what it has not: the function code 1.
    assert!(own.limits.contains("function code 1"), "{}", own.limits);
    // And Hercules' extension has the facility.
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
}

#[test]
fn the_operation_codes_beside_it_are_operation_exceptions() {
    // X'C8x0' (MVCOS), X'C8x1' (ECTG), X'C8x3', X'C8x5' (LPDG) and
    // X'C8x6' and above: Hercules has none of them in S/370 mode
    // (measured), and they are not in the catalogue.
    for ext in [0x0u8, 0x1, 0x3, 0x5, 0x6, 0x7, 0xF] {
        let mut text = PLAIN;
        text[1] = 0x30 | ext;
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            for f in S370_FACILITIES {
                if f.id == "hercules-370-extension" {
                    for member in f.members {
                        cpu.facilities.insert(facility(member));
                    }
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{ext:X}");
        assert_eq!(interruption(&mem), 6 << 16 | 1);
        untouched(&cpu, &mem, 5);
        assert!(cpu.not_installed.is_none(), "{ext:X}");
    }
}

// ---------------------------------------------------------------------
// Two CPUs
// ---------------------------------------------------------------------

/// The times each CPU counts.
const TIMES: u32 = 100_000;

/// The instructions a CPU may execute before the test fails.
const LIMIT: u64 = 400_000_000;

#[test]
fn two_cpus_count_with_it_and_leave_their_footprints() {
    // Each CPU adds 1 to the word at X'3000' by CSST: the sum goes
    // into its own list as the replacement value and as the store
    // value, which CSST places in the CPU's own footprint when the swap
    // is made. No count is lost, and the footprint of a CPU is the last
    // number that it swapped in.
    let program = [
        0x18, 0x63, //                   LR    6,3            the count
        0x41, 0x00, 0x02, 0x00, //       LA    0,X'200'       SC 2, FC 0
        0x58, 0x30, 0xC0, 0x00, //  +6   L     3,0(,12)
        0x41, 0x53, 0x00, 0x01, //       LA    5,1(3)
        0x50, 0x50, 0x10, 0x00, //       ST    5,0(,1)        replacement
        0x50, 0x50, 0x10, 0x10, //       ST    5,16(,1)       store value
        0xC8, 0x32, 0xC0, 0x00, 0x10, 0x20, // CSST 0(12),32(1),3
        0x47, 0x40, 0xB0, 0x06, //       BC    4,6(,11)       again
        0x46, 0x60, 0xB0, 0x06, //       BCT   6,6(,11)
        0x82, 0x00, 0xB0, 0x40, //       LPSW  X'40'(11)      wait
    ];
    let mem = Arc::new(MainStorage::new(64 * 1024));
    mem.write(0x1000, &program).unwrap();
    mem.write(0x1040, &[0x00, 0x02, 0, 0, 0, 0, 0, 0]).unwrap();
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                cpu.prefix = 0x4000 * u32::from(address + 1);
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                cpu.facilities.insert(facility(FACILITY));
                // The list of this CPU, on a quadword boundary; its
                // footprint is the word at byte 32.
                cpu.gpr[1] = 0x3100 + 0x100 * u32::from(address);
                cpu.gpr[3] = TIMES;
                cpu.gpr[11] = 0x1000;
                cpu.gpr[12] = 0x3000;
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
    assert_eq!(mem.read_u32(0x3000).unwrap(), 2 * TIMES);
    let footprints = [mem.read_u32(0x3120).unwrap(), mem.read_u32(0x3220).unwrap()];
    // The last swap of all was one of the two CPUs'.
    assert_eq!(
        footprints.into_iter().max(),
        Some(2 * TIMES),
        "{footprints:?}"
    );
    assert!(footprints.into_iter().all(|f| f >= TIMES), "{footprints:?}");
}
