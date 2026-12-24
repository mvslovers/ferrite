//! z/Architecture's floating-point-support sign-handling facility on an
//! S/370: LPDFR (X'B370'), LNDFR (X'B371'), CPSDR (X'B372') and LCDFR
//! (X'B373'), as SA22-7832-12 defines them (pp. 9-30 to 9-34).
//!
//! What each makes of its operand is tested in `ferrite_arch::fps`;
//! here are the decoding, the registers, the condition code, the data
//! exception for a register that control register 0 does not allow,
//! EXECUTE and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "fps-sign-handling";
const REGISTERS: &str = "basic-floating-point-extensions";

const LPDFR: u8 = 0x70;
const LNDFR: u8 = 0x71;
const CPSDR: u8 = 0x72;
const LCDFR: u8 = 0x73;

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;
const SIGN: u64 = 1 << 63;

/// What register `r` of the sixteen holds before: a number whose sign
/// is that of the register number's lowest bit.
fn before(r: usize) -> u64 {
    0x4A00_0000_0000_00A0 | (r as u64) << 48 | r as u64 | (r as u64 & 1) << 63
}

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility and the registers it requires, and with the control bit
/// one; a program interruption leads to a disabled wait at X'2000'.
/// Locations 144-147 have X'EE'. Register r has [`before`].
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(144, &[0xEE; 4]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in [FACILITY, REGISTERS] {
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

/// One of the three loads (RRE): R1 and R2 in the fourth byte.
fn rre(op: u8, r1: usize, r2: usize) -> [u8; 4] {
    [0xB3, op, 0x00, (r1 << 4 | r2) as u8]
}

/// CPSDR R1,R3,R2 (RRF-b): R3 in bits 16-19.
fn cpsdr(r1: usize, r3: usize, r2: usize) -> [u8; 4] {
    [0xB3, CPSDR, (r3 << 4) as u8, (r1 << 4 | r2) as u8]
}

/// What a load makes of its operand.
fn loaded(op: u8, second: u64) -> u64 {
    match op {
        LPDFR => second & !SIGN,
        LNDFR => second | SIGN,
        LCDFR => second ^ SIGN,
        _ => unreachable!(),
    }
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

/// Every register but those in `changed` is as it was.
fn others_unchanged(cpu: &Cpu, changed: &[usize], what: &str) {
    for r in 0..16 {
        if !changed.contains(&r) {
            assert_eq!(cpu.fp_reg(r), before(r), "{what}: {r}");
        }
    }
}

const NUMBERS: [u64; 6] = [
    0x4212_3456_789A_BCDE,
    0xC212_3456_789A_BCDE,
    0,
    0x8000_0000_0000_0000,
    0xFFFF_FFFF_FFFF_FFFF,
    0x7FF8_0000_0000_0001,
];

#[test]
fn the_second_operand_is_placed_with_its_sign_set_or_inverted() {
    for op in [LPDFR, LNDFR, LCDFR] {
        for n in NUMBERS {
            let (cpu, _, step) = exec(&rre(op, 4, 2), |cpu, _| cpu.set_fp_reg(2, n));
            assert_eq!(step, Step::Executed, "{op:02X}");
            assert_eq!(cpu.fp_reg(4), loaded(op, n), "{op:02X} of {n:016X}");
            assert_eq!(cpu.fp_reg(2), n);
            others_unchanged(&cpu, &[2, 4], "a load");
            assert_eq!(cpu.psw.address, 0x1004);
        }
    }
    // As the oracle has them.
    let (cpu, _, _) = exec(&rre(LPDFR, 2, 0), |cpu, _| cpu.set_fp_reg(0, NUMBERS[4]));
    assert_eq!(cpu.fp_reg(2), 0x7FFF_FFFF_FFFF_FFFF);
    let (cpu, _, _) = exec(&rre(LNDFR, 2, 0), |cpu, _| cpu.set_fp_reg(0, 0));
    assert_eq!(cpu.fp_reg(2), 0x8000_0000_0000_0000);
    let (cpu, _, _) = exec(&rre(LCDFR, 2, 0), |cpu, _| cpu.set_fp_reg(0, NUMBERS[5]));
    assert_eq!(cpu.fp_reg(2), 0xFFF8_0000_0000_0001);
}

#[test]
fn copy_sign_takes_the_sign_of_the_third_operand() {
    for second in NUMBERS {
        for third in NUMBERS {
            let (cpu, _, step) = exec(&cpsdr(4, 6, 2), |cpu, _| {
                cpu.set_fp_reg(2, second);
                cpu.set_fp_reg(6, third);
            });
            assert_eq!(step, Step::Executed);
            assert_eq!(
                cpu.fp_reg(4),
                (second & !SIGN) | (third & SIGN),
                "{second:016X} {third:016X}"
            );
            assert_eq!((cpu.fp_reg(2), cpu.fp_reg(6)), (second, third));
            others_unchanged(&cpu, &[2, 4, 6], "CPSDR");
        }
    }
    // The fields are R1, R3 and R2, each its own: with a number in
    // one register and other signs in the two others.
    let (cpu, _, _) = exec(&cpsdr(0, 2, 4), |cpu, _| {
        cpu.set_fp_reg(4, 0x4111_0000_0000_0000);
        cpu.set_fp_reg(2, 0x8000_0000_0000_0000);
    });
    assert_eq!(cpu.fp_reg(0), 0xC111_0000_0000_0000);
    let (cpu, _, _) = exec(&cpsdr(0, 4, 2), |cpu, _| {
        cpu.set_fp_reg(4, 0x4111_0000_0000_0000);
        cpu.set_fp_reg(2, 0x8000_0000_0000_0000);
    });
    assert_eq!(cpu.fp_reg(0), 0);
}

#[test]
fn a_register_is_its_own_operand() {
    for op in [LPDFR, LNDFR, LCDFR] {
        let (cpu, _, step) = exec(&rre(op, 6, 6), |cpu, _| cpu.set_fp_reg(6, NUMBERS[1]));
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.fp_reg(6), loaded(op, NUMBERS[1]), "{op:02X}");
        others_unchanged(&cpu, &[6], "a load");
    }
    // CPSDR with all three the same, and with R1 the third operand.
    let (cpu, _, _) = exec(&cpsdr(0, 0, 0), |cpu, _| cpu.set_fp_reg(0, NUMBERS[1]));
    assert_eq!(cpu.fp_reg(0), NUMBERS[1]);
    let (cpu, _, _) = exec(&cpsdr(2, 2, 0), |cpu, _| {
        cpu.set_fp_reg(0, NUMBERS[0]);
        cpu.set_fp_reg(2, NUMBERS[1]);
    });
    assert_eq!(cpu.fp_reg(2), NUMBERS[1]);
}

#[test]
fn the_condition_code_stays() {
    for cc in 0..4u8 {
        for text in [
            rre(LPDFR, 0, 2),
            rre(LNDFR, 0, 2),
            rre(LCDFR, 0, 2),
            cpsdr(0, 4, 2),
        ] {
            for n in [0, NUMBERS[0], NUMBERS[1]] {
                let (cpu, _, step) = exec(&text, |cpu, _| {
                    cpu.psw.cc = cc;
                    cpu.set_fp_reg(2, n);
                });
                assert_eq!(step, Step::Executed);
                assert_eq!(cpu.psw.cc, cc, "{text:02X?}");
            }
        }
    }
}

#[test]
fn the_bits_that_are_no_field_are_ignored() {
    // The third byte of the loads; bits 20-23 of CPSDR.
    for op in [LPDFR, LNDFR, LCDFR] {
        for third in [0xFF, 0x90, 0x09] {
            let mut text = rre(op, 4, 2);
            text[2] = third;
            // Without the control bit: bits 16-19 name no register.
            let (cpu, _, step) = exec(&text, |cpu, _| cpu.cr[0] &= !AFP);
            assert_eq!(step, Step::Executed, "{op:02X} {third:02X}");
            assert_eq!(cpu.fp_reg(4), loaded(op, before(2)), "{op:02X} {third:02X}");
        }
    }
    let mut text = cpsdr(4, 6, 2);
    text[2] |= 0x0F;
    let (cpu, _, step) = exec(&text, |cpu, _| cpu.cr[0] &= !AFP);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), before(2) & !SIGN | before(6) & SIGN);
    text[2] = 0x69;
    let (cpu, _, step) = exec(&text, |cpu, _| cpu.cr[0] &= !AFP);
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), before(2) & !SIGN | before(6) & SIGN);
}

#[test]
fn every_register_of_the_sixteen_is_an_operand() {
    for r1 in 0..16 {
        for r2 in 0..16 {
            for op in [LPDFR, LNDFR, LCDFR] {
                let (cpu, _, step) = exec(&rre(op, r1, r2), |_, _| ());
                assert_eq!(step, Step::Executed, "{op:02X} {r1},{r2}");
                assert_eq!(cpu.fp_reg(r1), loaded(op, before(r2)), "{op:02X} {r1},{r2}");
                others_unchanged(&cpu, &[r1], "a load");
            }
            for r3 in [0, 1, 6, 9, 15, (r1 + 5) % 16] {
                let (cpu, _, step) = exec(&cpsdr(r1, r3, r2), |_, _| ());
                assert_eq!(step, Step::Executed, "CPSDR {r1},{r3},{r2}");
                assert_eq!(
                    cpu.fp_reg(r1),
                    before(r2) & !SIGN | before(r3) & SIGN,
                    "CPSDR {r1},{r3},{r2}"
                );
                others_unchanged(&cpu, &[r1], "CPSDR");
            }
        }
    }
}

#[test]
fn without_the_control_bit_an_additional_register_is_a_data_exception_with_the_code_1() {
    let clear = |cpu: &mut Cpu, _: &MainStorage| cpu.cr[0] &= !AFP;
    // In any field, one is enough.
    let mut texts = Vec::new();
    for op in [LPDFR, LNDFR, LCDFR] {
        for (r1, r2) in [(1, 0), (0, 9), (15, 3), (2, 7), (8, 4)] {
            texts.push(rre(op, r1, r2));
        }
    }
    for (r1, r3, r2) in [(1, 0, 2), (0, 8, 2), (0, 2, 13), (5, 9, 14), (0, 3, 0)] {
        texts.push(cpsdr(r1, r3, r2));
    }
    for text in texts {
        let (cpu, mem, step) = exec(&text, clear);
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{text:02X?}");
        assert_eq!(interruption(&mem), 4 << 16 | 0x0007, "{text:02X?}");
        assert_eq!(dxc(&mem), 0x0000_0001, "{text:02X?}");
        assert_eq!(cpu.psw.address, 0x2000);
        others_unchanged(&cpu, &[], "a data exception");
        // With the bit it is executed.
        let (_, mem, step) = exec(&text, |_, _| ());
        assert_eq!(step, Step::Executed, "{text:02X?}");
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    // S/370's four need no bit.
    for text in [
        rre(LPDFR, 0, 2),
        rre(LNDFR, 4, 6),
        rre(LCDFR, 6, 0),
        cpsdr(2, 4, 6),
    ] {
        let (_, _, step) = exec(&text, clear);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // The BC mode has nothing at 144-147 (as on the oracle).
    let (_, mem, step) = exec(&rre(LCDFR, 1, 0), |cpu, mem| {
        cpu.cr[0] &= !AFP;
        cpu.psw = Psw::from_bytes([0x00, 0x00, 0x00, 0, 0, 0, 0x10, 0x00]);
        mem.write(104, &[0x00, 0x02, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    assert_eq!(mem.read_u32(40).unwrap() & 0xFFFF, 0x0007);
}

#[test]
fn by_execute_and_in_the_problem_state() {
    // EX 0,0(,3) of LCDFR 9,2 and of CPSDR 4,6,2.
    let ex = [0x44, 0x00, 0x30, 0x00];
    let (cpu, _, step) = exec(&ex, |_, mem| mem.write(0x3000, &rre(LCDFR, 9, 2)).unwrap());
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(9), before(2) ^ SIGN);
    assert_eq!(cpu.psw.address, 0x1004);
    let (cpu, _, step) = exec(&ex, |_, mem| mem.write(0x3000, &cpsdr(4, 7, 2)).unwrap());
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(4), before(2) & !SIGN | before(7) & SIGN);
    // The data exception has EXECUTE's length.
    let (_, mem, step) = exec(&ex, |cpu, mem| {
        cpu.cr[0] &= !AFP;
        mem.write(0x3000, &rre(LPDFR, 9, 2)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(interruption(&mem), 4 << 16 | 0x0007);
    assert_eq!(dxc(&mem), 1);
    // The four are no privilege.
    let problem = |cpu: &mut Cpu| cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0]);
    for text in [
        rre(LPDFR, 4, 13),
        rre(LNDFR, 4, 13),
        rre(LCDFR, 4, 13),
        cpsdr(4, 6, 13),
    ] {
        let (_, _, step) = exec(&text, |cpu, _| problem(cpu));
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in [
        rre(LPDFR, 4, 2),
        rre(LNDFR, 4, 2),
        cpsdr(4, 6, 2),
        rre(LCDFR, 4, 2),
    ] {
        // On an S/370 with the standard facilities, and with the
        // registers and the other floating point beyond S/370.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for id in [REGISTERS, "square-root", "hercules-ipm-dxr"] {
                        cpu.facilities.insert(facility(id));
                    }
                }
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            assert_eq!(interruption(&mem), 4 << 16 | 0x0001);
            others_unchanged(&cpu, &[], "an operation exception");
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (FACILITY, 0x1000));
            assert_eq!(noted.text[..4], text[..]);
        }
    }
}

#[test]
fn the_facility_requires_the_registers_and_the_extension_has_it() {
    let own = S370_FACILITIES.iter().find(|f| f.id == FACILITY).unwrap();
    assert!(!Cpu::new().facilities.contains(own.index));
    assert_eq!(own.requires, [REGISTERS]);
    // By its own name it brings the registers with it.
    let installed = facilities(&[FACILITY.into()]).unwrap();
    assert!(installed.set.contains(own.index));
    assert!(installed.set.contains(facility(REGISTERS)));
    assert_eq!(installed.with.to_vec(), [(REGISTERS, FACILITY)]);
    // Hercules' extension has the facility.
    let umbrella = S370_FACILITIES
        .iter()
        .find(|f| f.id == "hercules-370-extension")
        .unwrap();
    assert!(umbrella.members.contains(&FACILITY));
    // A CPU that was given the facility without the registers has
    // S/370's four, and another is a specification exception.
    for text in [rre(LPDFR, 1, 0), rre(LCDFR, 0, 8), cpsdr(0, 3, 2)] {
        let (_, mem, step) = exec(&text, |cpu, _| cpu.facilities.remove(facility(REGISTERS)));
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{text:02X?}"
        );
        assert_eq!(dxc(&mem), 0xEEEE_EEEE);
    }
    let (cpu, _, step) = exec(&cpsdr(0, 2, 4), |cpu, _| {
        cpu.facilities.remove(facility(REGISTERS))
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(cpu.fp_reg(0), before(4) & !SIGN | before(2) & SIGN);
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // X'B374' to X'B376' are LOAD ZERO of ESA/390's floating-point-
    // support extensions, which Hercules has not in this mode; X'B36F'
    // and X'B377' to X'B37E' belong to facilities that are not built or
    // are not assigned.
    for second in [0x6F, 0x74, 0x75, 0x76, 0x78, 0x7E] {
        let (cpu, _, step) = exec(&[0xB3, second, 0x00, 0x42], |_, _| ());
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "B3{second:02X}"
        );
        others_unchanged(&cpu, &[], "an operation exception");
    }
}
