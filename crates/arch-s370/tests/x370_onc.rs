//! z/Architecture's load/store-on-condition facility 1 on an S/370:
//! LOCR (X'B9F2'), LOC (X'EBF2') and STOC (X'EBF3'), each as
//! SA22-7832-12 defines it for registers of 32 bits. A mask selects
//! condition codes as BRANCH ON CONDITION's does; the load or the
//! store is performed when the condition code is one of them, and the
//! condition code stays.
//!
//! What the mask means is tested in `ferrite_arch::general`; here are
//! the decoding, every mask with every condition code, the
//! displacement with and without the long-displacement facility, what
//! the manual leaves to the model when the condition is not met (as on
//! the oracle: LOC fetches its operand all the same, STOC does not
//! touch its), EXECUTE, PER and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::{MainStorage, StorageKey};

const FACILITY: &str = "load-store-on-condition-1";
const LONG: &str = "long-displacement";

const LOC: u8 = 0xF2;
const STOC: u8 = 0xF3;

/// What X'3123' holds, and what register 1 holds.
const STORED: u32 = 0xAABB_CCDD;
const REGISTER: u32 = 0x1111_1111;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility; a program interruption leads to a disabled wait at
/// X'2000'. Register 1 has [`REGISTER`], register 2 X'22222222',
/// register 3 X'3000', and X'3123' has [`STORED`].
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x3123, &STORED.to_be_bytes()).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[1] = REGISTER;
    cpu.gpr[2] = 0x2222_2222;
    cpu.gpr[3] = 0x3000;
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

/// LOCR (RRF-c): the mask in bits 16-19, R1 and R2 in the fourth byte.
fn locr(r1: u8, r2: u8, m3: u8) -> [u8; 4] {
    [0xB9, 0xF2, m3 << 4, r1 << 4 | r2]
}

/// LOC or STOC (RSY-b): R1, the mask, the base, the displacement's low
/// 12 bits and its high 8.
fn rsy(op: u8, r1: u8, m3: u8, b2: u8, dl: u16, dh: u8) -> [u8; 6] {
    [
        0xEB,
        r1 << 4 | m3,
        b2 << 4 | (dl >> 8) as u8,
        dl as u8,
        dh,
        op,
    ]
}

fn word(mem: &MainStorage, at: u64) -> u32 {
    mem.read_u32(at).unwrap()
}

/// The program interruption's instruction length in bytes and its
/// code, as locations 140-143 have them in the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

#[test]
fn every_mask_with_every_condition_code() {
    for cc in 0..4u8 {
        for m3 in 0..16u8 {
            // The mask's bits 8, 4, 2 and 1 are for the codes 0 to 3.
            let met = m3 & [8, 4, 2, 1][usize::from(cc)] != 0;
            let at = |cpu: &mut Cpu, _: &MainStorage| cpu.psw.cc = cc;
            let (cpu, _, step) = exec(&locr(1, 2, m3), at);
            assert_eq!(step, Step::Executed);
            let expect = if met { 0x2222_2222 } else { REGISTER };
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (expect, 0x2222_2222), "{m3} {cc}");
            assert_eq!((cpu.psw.cc, cpu.psw.address), (cc, 0x1004));

            let (cpu, mem, step) = exec(&rsy(LOC, 1, m3, 3, 0x123, 0), at);
            assert_eq!(step, Step::Executed);
            let expect = if met { STORED } else { REGISTER };
            assert_eq!((cpu.gpr[1], word(&mem, 0x3123)), (expect, STORED));
            assert_eq!((cpu.psw.cc, cpu.psw.address), (cc, 0x1006), "{m3} {cc}");

            let (cpu, mem, step) = exec(&rsy(STOC, 1, m3, 3, 0x123, 0), at);
            assert_eq!(step, Step::Executed);
            let expect = if met { REGISTER } else { STORED };
            assert_eq!((cpu.gpr[1], word(&mem, 0x3123)), (REGISTER, expect));
            assert_eq!((cpu.psw.cc, cpu.psw.address), (cc, 0x1006), "{m3} {cc}");
        }
    }
}

#[test]
fn the_fields_of_the_three() {
    // Bits 20-23 of LOCR are ignored.
    let mut text = locr(1, 2, 8);
    text[2] |= 0x0F;
    let (cpu, _, step) = exec(&text, |_, _| {});
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x2222_2222));
    // Other registers; one register for both operands.
    let (cpu, _, _) = exec(&locr(7, 1, 8), |_, _| {});
    assert_eq!((cpu.gpr[7], cpu.gpr[1]), (REGISTER, REGISTER));
    let (cpu, _, _) = exec(&locr(2, 2, 8), |_, _| {});
    assert_eq!(cpu.gpr[2], 0x2222_2222);
    // LOC and STOC have no index, and register 0 is no base: the bits
    // beside R1 are the mask.
    let (cpu, _, _) = exec(&rsy(LOC, 5, 15, 3, 0x123, 0), |cpu, _| cpu.gpr[15] = 0x40);
    assert_eq!(cpu.gpr[5], STORED);
    let (_, mem, _) = exec(&rsy(STOC, 2, 8, 0, 0x800, 0), |cpu, _| cpu.gpr[0] = 0x4000);
    assert_eq!(word(&mem, 0x800), 0x2222_2222);
    // Four bytes at any address, whole: X'3121' to X'3124', over the
    // first two of the four that X'3123' holds.
    let (_, mem, _) = exec(&rsy(STOC, 1, 8, 3, 0x121, 0), |_, _| {});
    let mut bytes = [0u8; 8];
    mem.read(0x3120, &mut bytes).unwrap();
    assert_eq!(bytes, [0, 0x11, 0x11, 0x11, 0x11, 0xCC, 0xDD, 0]);
}

#[test]
fn the_displacement_goes_by_the_long_displacement_facility() {
    // The high part X'FF' with the low part X'FFC': four bytes below
    // the base with the facility, X'FFC' above it without.
    let texts = [
        rsy(LOC, 1, 8, 3, 0xFFC, 0xFF),
        rsy(STOC, 2, 8, 3, 0xFFC, 0xFF),
    ];
    for long in [true, false] {
        let at: u64 = if long { 0x2FFC } else { 0x3FFC };
        let other: u64 = if long { 0x3FFC } else { 0x2FFC };
        let setup = |cpu: &mut Cpu, mem: &MainStorage| {
            mem.write(at, &[0x01, 0x02, 0x03, 0x04]).unwrap();
            if long {
                cpu.facilities.insert(facility(LONG));
            }
        };
        let (cpu, _, step) = exec(&texts[0], setup);
        assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x0102_0304), "{long}");
        let (_, mem, step) = exec(&texts[1], setup);
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (word(&mem, at), word(&mem, other)),
            (0x2222_2222, 0),
            "{long}"
        );
    }
    // A positive high part: X'01000' more with the facility.
    let (cpu, _, _) = exec(&rsy(LOC, 1, 8, 3, 0x123, 0x01), |cpu, mem| {
        mem.write(0x4123, &[9, 9, 9, 9]).unwrap();
        cpu.facilities.insert(facility(LONG));
    });
    assert_eq!(cpu.gpr[1], 0x0909_0909);
    let (cpu, _, _) = exec(&rsy(LOC, 1, 8, 3, 0x123, 0x01), |_, _| {});
    assert_eq!(cpu.gpr[1], STORED);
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
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
}

/// The PSW key 2 for a block with another key.
fn key_2(cpu: &mut Cpu) {
    cpu.psw = Psw::from_bytes([0x00, 0x28, 0x00, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn load_on_condition_fetches_its_operand_whether_the_condition_is_met_or_not() {
    // The condition code is 0: the mask 8 meets it, the mask 4 does
    // not. "It is model dependent whether an access exception ... is
    // recognized for the second operand" when it is not met
    // (SA22-7832-12, p. 7-284); as on the oracle, it is.
    for m3 in [8u8, 4] {
        // An address beyond the storage.
        let (cpu, mem, step) = exec(&rsy(LOC, 1, m3, 7, 0, 0), |cpu, _| cpu.gpr[7] = 0x00F0_0000);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{m3}");
        assert_eq!((cpu.gpr[1], interruption(&mem)), (REGISTER, 6 << 16 | 5));
        // A block with fetch protection and another key.
        let (cpu, mem, step) = exec(&rsy(LOC, 1, m3, 7, 0, 0), |cpu, mem| {
            cpu.gpr[7] = 0x6000;
            key_2(cpu);
            mem.set_key(0x6000, StorageKey::from_byte(0x18)).unwrap();
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{m3}");
        assert_eq!((cpu.gpr[1], interruption(&mem)), (REGISTER, 6 << 16 | 4));
        // A page that is invalid: nullified, the old PSW has the
        // instruction's address.
        let (cpu, mem, step) = exec(&rsy(LOC, 1, m3, 7, 0, 0), |cpu, mem| {
            cpu.gpr[7] = 0x6000;
            page_6_invalid(cpu, mem);
        });
        assert_eq!(step, Step::ProgramInterruption(P::PageTranslation), "{m3}");
        assert_eq!((cpu.gpr[1], word(&mem, 44)), (REGISTER, 0x1000));
        assert_eq!(word(&mem, 144) & 0x00FF_FFFF, 0x6000);
        // The reference bit of the operand's block.
        let (cpu, mem, step) = exec(&rsy(LOC, 1, m3, 7, 0, 0), |cpu, mem| {
            cpu.gpr[7] = 0x6000;
            mem.set_key(0x6000, StorageKey::from_byte(0x00)).unwrap();
        });
        assert_eq!(step, Step::Executed, "{m3}");
        assert_eq!(mem.key(0x6000).unwrap().to_byte(), 0x04, "{m3}");
        assert_eq!(cpu.gpr[1], if m3 == 8 { 0 } else { REGISTER });
    }
    // LOCR has no storage operand: nothing of this.
    let (_, _, step) = exec(&locr(1, 2, 4), page_6_invalid);
    assert_eq!(step, Step::Executed);
}

#[test]
fn store_on_condition_does_nothing_when_the_condition_is_not_met() {
    // "It is model dependent whether any or all of the following occur
    // for the second operand: (a) an access exception is recognized,
    // (b) the change bit is set, or (c) a PER storage-alteration ...
    // event is recognized" (SA22-7832-12, p. 7-393); as on the oracle,
    // none of them. The condition code is 0, and the mask 4 is not met.
    let not_met = rsy(STOC, 1, 4, 7, 0, 0);
    let met = rsy(STOC, 1, 8, 7, 0, 0);
    // An address beyond the storage.
    let beyond = |cpu: &mut Cpu, _: &MainStorage| cpu.gpr[7] = 0x00F0_0000;
    let (_, _, step) = exec(&not_met, beyond);
    assert_eq!(step, Step::Executed);
    let (_, mem, step) = exec(&met, beyond);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 6 << 16 | 5);
    // A block with another key, without fetch protection.
    let protected = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[7] = 0x6000;
        key_2(cpu);
        mem.set_key(0x6000, StorageKey::from_byte(0x10)).unwrap();
    };
    let (_, mem, step) = exec(&not_met, protected);
    assert_eq!(step, Step::Executed);
    assert_eq!(mem.key(0x6000).unwrap().to_byte(), 0x10);
    let (_, mem, step) = exec(&met, protected);
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!((word(&mem, 0x6000), interruption(&mem)), (0, 6 << 16 | 4));
    // A page that is invalid.
    let invalid = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[7] = 0x6000;
        page_6_invalid(cpu, mem);
    };
    let (cpu, _, step) = exec(&not_met, invalid);
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1006));
    let (_, mem, step) = exec(&met, invalid);
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
    assert_eq!(word(&mem, 44), 0x1000);
    // The reference and change bits of the operand's block.
    let clean = |cpu: &mut Cpu, mem: &MainStorage| {
        cpu.gpr[7] = 0x6000;
        mem.set_key(0x6000, StorageKey::from_byte(0x00)).unwrap();
    };
    let (_, mem, step) = exec(&not_met, clean);
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (mem.key(0x6000).unwrap().to_byte(), word(&mem, 0x6000)),
        (0x00, 0)
    );
    let (_, mem, step) = exec(&met, clean);
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (mem.key(0x6000).unwrap().to_byte(), word(&mem, 0x6000)),
        (0x06, REGISTER)
    );
    // PER's storage-alteration event for X'6000' to X'6FFF'.
    let per = |cpu: &mut Cpu, _: &MainStorage| {
        cpu.gpr[7] = 0x6000;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        cpu.cr[10] = 0x6000;
        cpu.cr[11] = 0x6FFF;
    };
    let (_, _, step) = exec(&not_met, per);
    assert_eq!(step, Step::Executed);
    let (_, mem, step) = exec(&met, per);
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
    assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
    assert_eq!(
        (word(&mem, 0x6000), word(&mem, 152) & 0x00FF_FFFF),
        (REGISTER, 0x1000)
    );
}

#[test]
fn a_register_that_is_loaded_is_a_per_event_and_one_that_is_not_is_none() {
    // PER's general-register-alteration event for register 1.
    let per = |text: &[u8]| {
        exec(text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x00, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x1000_4000;
        })
    };
    for (met, not_met) in [
        (locr(1, 2, 8).to_vec(), locr(1, 2, 4).to_vec()),
        (
            rsy(LOC, 1, 8, 3, 0x123, 0).to_vec(),
            rsy(LOC, 1, 4, 3, 0x123, 0).to_vec(),
        ),
    ] {
        let (cpu, mem, step) = per(&met);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{met:02X?}");
        assert_ne!(cpu.gpr[1], REGISTER);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{met:02X?}");
        // "Otherwise, the first operand remains unchanged" (p. 7-283).
        let (cpu, _, step) = per(&not_met);
        assert_eq!(
            (step, cpu.gpr[1]),
            (Step::Executed, REGISTER),
            "{not_met:02X?}"
        );
    }
    // A register loaded with what it held is replaced all the same.
    let (_, _, step) = per(&locr(1, 1, 8));
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    // STOC places nothing in a register.
    let (_, _, step) = per(&rsy(STOC, 1, 8, 3, 0x123, 0));
    assert_eq!(step, Step::Executed);
}

#[test]
fn by_execute() {
    // EX 6,X'800' ORs register 6 into the second byte: R1 and the mask
    // of LOC and STOC. X'58' makes R1 = 5 and the mask 8.
    let (cpu, _, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(LOC, 0, 0, 3, 0x123, 0)).unwrap();
        cpu.gpr[6] = 0x0000_0058;
    });
    assert_eq!((step, cpu.gpr[5]), (Step::Executed, STORED));
    assert_eq!((cpu.psw.cc, cpu.psw.address), (0, 0x1004));
    // The mask 4 from the register: not met with condition code 0.
    let (_, mem, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(STOC, 1, 0, 3, 0x123, 0)).unwrap();
        cpu.gpr[6] = 0x0000_0004;
    });
    assert_eq!((step, word(&mem, 0x3123)), (Step::Executed, STORED));
    let (_, mem, step) = exec(&[0x44, 0x60, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(STOC, 1, 0, 3, 0x123, 0)).unwrap();
        cpu.gpr[6] = 0x0000_0008;
    });
    assert_eq!((step, word(&mem, 0x3123)), (Step::Executed, REGISTER));
    // LOCR as it is: its second byte is part of the operation code.
    let (cpu, _, step) = exec(&[0x44, 0x00, 0x08, 0x00], |_, mem| {
        mem.write(0x800, &locr(1, 2, 8)).unwrap();
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x2222_2222));
    // An exception of the target has EXECUTE's length.
    let (_, mem, step) = exec(&[0x44, 0x00, 0x08, 0x00], |cpu, mem| {
        mem.write(0x800, &rsy(LOC, 1, 4, 7, 0, 0)).unwrap();
        cpu.gpr[7] = 0x00F0_0000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(interruption(&mem), 4 << 16 | 5);
}

/// The three, each with the mask 8 and R1 = 1.
fn all() -> Vec<Vec<u8>> {
    vec![
        locr(1, 2, 8).to_vec(),
        rsy(LOC, 1, 8, 3, 0x123, 0).to_vec(),
        rsy(STOC, 1, 8, 3, 0x123, 0).to_vec(),
    ]
}

/// Whether one of [`all`] was performed.
fn performed(cpu: &Cpu, mem: &MainStorage) -> bool {
    cpu.gpr[1] != REGISTER || word(mem, 0x3123) != STORED
}

#[test]
fn all_of_them_in_the_problem_state() {
    for text in all() {
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert!(performed(&cpu, &mem), "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // facilities of the instructions beside these.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [LONG, "n3-instructions", "distinct-operands"] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(interruption(&mem), length << 16 | 0x0001);
            assert_eq!(word(&mem, 44), 0x1000 + length);
            assert!(!performed(&cpu, &mem));
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..text.len()], text[..]);
        }
    }
}

#[test]
fn the_facility_alone_has_them_and_the_extension_has_the_facility() {
    // The facility alone, without the long-displacement facility and
    // the facilities of the other instructions of X'B9' and X'EB'.
    for text in all() {
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert!(performed(&cpu, &mem), "{text:02X?}");
    }
    // The instructions beside them stay their facilities': ARK of
    // X'B9', SLLK and RLL of X'EB'.
    for (text, theirs) in [
        (vec![0xB9, 0xF8, 0x30, 0x12], "distinct-operands"),
        (
            vec![0xEB, 0x12, 0x00, 0x04, 0x00, 0xDF],
            "distinct-operands",
        ),
        (vec![0xEB, 0x12, 0x00, 0x04, 0x00, 0x1D], "n3-instructions"),
    ] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.facilities = S370_STANDARD_FACILITIES;
            cpu.facilities.insert(facility(FACILITY));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(cpu.not_installed.expect("noted").facility.id, theirs);
    }
    // It requires no other facility (SA22-7832-12, p. 1-18).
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
    // The facility's forms for registers of 64 bits (LOCGR X'B9E2',
    // LOCG X'EBE2', STOCG X'EBE3'), the instructions of the
    // load/store-on-condition facility 2 (LOCFHR X'B9E0', LOCFH
    // X'EBE0', STOCFH X'EBE1', LOCHI X'EC42', LOCGHI X'EC46', LOCHHI
    // X'EC4E'), which Hercules has not in S/370 mode (measured), and
    // X'B9F3', which is not assigned. Not in the catalogue, an
    // operation exception, and nothing for the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0xE2, 0xE0, 0xF3] {
        texts.push(vec![0xB9, op, 0x80, 0x12]);
    }
    for op in [0xE2, 0xE3, 0xE0, 0xE1] {
        texts.push(rsy(op, 1, 8, 3, 0x123, 0).to_vec());
    }
    for op in [0x42, 0x46, 0x4E] {
        texts.push(vec![0xEC, 0x18, 0x00, 0x05, 0x00, op]);
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, _| {
            for f in S370_FACILITIES {
                if f.id == "hercules-370-extension" {
                    for member in f.members {
                        cpu.facilities.insert(facility(member));
                    }
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(interruption(&mem), (text.len() as u32) << 16 | 0x0001);
        assert!(!performed(&cpu, &mem));
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
