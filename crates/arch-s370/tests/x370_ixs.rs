//! z/Architecture's IEEE-exception simulation on an S/370: LOAD FPC AND
//! SIGNAL (LFAS) and SET FPC AND SIGNAL (SFASR), as SA22-7832-12
//! defines them (pp. 9-32 and 9-48).
//!
//! What they make of the floating-point-control register is tested in
//! `ferrite_arch::bfp`; here are the decoding, the source, the
//! interruption with its code, the control bit, the exceptions, EXECUTE
//! and the facility.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const FACILITY: &str = "ieee-exception-simulation";
/// What the facility requires, and what that requires.
const REQUIRED: [&str; 2] = ["binary-floating-point", "basic-floating-point-extensions"];

/// The AFP-register-control bit, bit 13 of control register 0.
const AFP: u32 = 0x0004_0000;

/// Where LFAS's operand is: X'20'(3).
const OPERAND: u64 = 0x3020;
const LFAS: [u8; 4] = [0xB2, 0xBD, 0x30, 0x20];
const SFASR_5: [u8; 4] = [0xB3, 0x85, 0x00, 0x50];

/// What general register `r` holds before.
fn general(r: usize) -> u32 {
    if r == 3 {
        0x3000
    } else {
        0xA5A5_0000 | r as u32
    }
}

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000' with the
/// facility and what it requires, with the control bit one, the
/// floating-point-control register zero and the condition code 3; a
/// program interruption leads to a disabled wait at X'2000'. Locations
/// 144-147 have X'EE'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(144, &[0xEE; 4]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(FACILITY));
    for id in REQUIRED {
        cpu.facilities.insert(facility(id));
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[0] |= AFP;
    for r in 0..16 {
        cpu.gpr[r] = general(r);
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

/// LFAS X'20'(3) and SFASR 5 with `source`, the register holding
/// `before`, after `setup`: each one's CPU, storage and end.
fn both(
    before: u32,
    source: u32,
    setup: impl Fn(&mut Cpu) + Copy,
) -> [(Cpu, MainStorage, Step); 2] {
    [
        exec(&LFAS, |c, m| {
            c.fpc = before;
            m.write(OPERAND, &source.to_be_bytes()).unwrap();
            setup(c);
        }),
        exec(&SFASR_5, |c, _| {
            c.fpc = before;
            c.gpr[5] = source;
            setup(c);
        }),
    ]
}

/// The old program PSW's eight bytes.
fn old_psw(mem: &MainStorage) -> [u8; 8] {
    let mut psw = [0u8; 8];
    mem.read(40, &mut psw).unwrap();
    psw
}

/// The four bytes at 140-143: the length and the interruption code of
/// the EC mode.
fn interruption(mem: &MainStorage) -> u32 {
    mem.read_u32(140).unwrap()
}

#[test]
fn the_source_and_the_flags_without_a_signal() {
    for (before, source, after) in [
        // No signaling flag: the source.
        (0, 0, 0),
        (0, 0xF8F8_FF03, 0xF8F8_FF03),
        (0xF800_AA02, 0x00F8_5501, 0x00F8_5501),
        (0xF800_AA02, 0, 0),
        // Flags without their masks in the source: ORed in. The masks
        // that the register had do not count.
        (0x00F8_0000, 0, 0x00F8_0000),
        (0x0080_0000, 0x0040_AA01, 0x00C0_AA01),
        (0xF828_5503, 0x0000_FF02, 0x0028_FF02),
        // A flag of the source's own with its mask; the masks of other
        // flags than the signaling ones.
        (0x0040_0000, 0x8080_0000, 0x80C0_0000),
        (0x0008_0000, 0x3000_0000, 0x3008_0000),
        (0, 0xF8F8_0000, 0xF8F8_0000),
    ] {
        let [lfas, sfasr] = both(before, source, |_| ());
        for (cpu, mem, step) in [&lfas, &sfasr] {
            assert_eq!(*step, Step::Executed, "{before:08X} {source:08X}");
            assert_eq!(cpu.fpc, after, "{before:08X} {source:08X}");
            // The condition code stays; nothing is stored.
            assert_eq!((cpu.psw.cc, cpu.psw.address), (3, 0x1004));
            assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
        }
        // The operands stay: the word in storage, the register.
        assert_eq!(lfas.1.read_u32(OPERAND).unwrap(), source);
        assert_eq!(lfas.0.gpr[5], general(5));
        assert_eq!(sfasr.0.gpr[5], source);
    }
}

#[test]
fn a_signaling_flag_with_its_mask_is_a_data_exception() {
    for (before, source, code, after) in [
        // Each flag: the register has the source's masks and mode, the
        // flags ORed in and the code.
        (0x0080_0000, 0x8000_0000u32, 0x83u8, 0x8080_8300u32),
        (0x0040_0000, 0x4000_5502, 0x43, 0x4040_4302),
        (0x0020_0000, 0x2020_0000, 0x23, 0x2020_2300),
        (0x0010_0000, 0xF800_0000, 0x13, 0xF810_1300),
        (0xF808_0000, 0x0800_0000, 0x0B, 0x0808_0B00),
        // Several: the leftmost.
        (0x00F8_0000, 0xF800_0000, 0x83, 0xF8F8_8300),
        (0x00F8_0000, 0x7800_0000, 0x43, 0x78F8_4300),
        (0x00F8_0000, 0x3800_0000, 0x2B, 0x38F8_2B00),
        (0x00F8_0000, 0x1800_0000, 0x1B, 0x18F8_1B00),
        (0x00F8_0000, 0x0800_0000, 0x0B, 0x08F8_0B00),
        (0x00C8_0000, 0x4800_0000, 0x43, 0x48C8_4300),
        // An overflow and an underflow: with the signaling inexact
        // flag 2B and 1B, whatever its mask; the source's is not it.
        (0x0030_0000, 0x3000_0000, 0x23, 0x3030_2300),
        (0x0028_0000, 0x2000_0000, 0x2B, 0x2028_2B00),
        (0x0020_0000, 0x2800_0000, 0x23, 0x2820_2300),
        (0x0020_0000, 0x2008_0000, 0x23, 0x2028_2300),
        (0x0018_0000, 0x1000_0000, 0x1B, 0x1018_1B00),
        (0x0010_0000, 0x1808_0000, 0x13, 0x1818_1300),
    ] {
        for (cpu, mem, step) in both(before, source, |_| ()) {
            let what = format!("{before:08X} {source:08X}");
            assert_eq!(step, Step::ProgramInterruption(P::Data), "{what}");
            // The code at 147 and in the register's byte 2.
            assert_eq!(mem.read_u32(144).unwrap(), u32::from(code), "{what}");
            assert_eq!(cpu.fpc, after, "{what}");
            // At the instruction's completion: the old PSW has the next
            // instruction's address, the length 4 and the condition
            // code of before.
            assert_eq!(interruption(&mem), 0x0004_0007, "{what}");
            assert_eq!(old_psw(&mem), [0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x04]);
        }
    }
}

#[test]
fn without_the_control_bit_the_code_3_before_everything() {
    let off = |c: &mut Cpu| c.cr[0] &= !AFP;
    // A valid source; a signal due; a source that is not valid.
    for (before, source) in [
        (0, 0x0000_0001),
        (0x0080_5502, 0x8000_0000),
        (0x0000_5502, 0x0000_0080),
    ] {
        for (cpu, mem, step) in both(before, source, off) {
            assert_eq!(step, Step::ProgramInterruption(P::Data));
            assert_eq!(mem.read_u32(144).unwrap(), 3);
            // The register stays, its code's byte too.
            assert_eq!(cpu.fpc, before);
        }
    }
    // An operand that cannot be reached: LFAS 0(4).
    let (cpu, mem, step) = exec(&[0xB2, 0xBD, 0x40, 0x00], |c, _| {
        c.gpr[4] = 0x00FF_FFFC;
        off(c);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!((mem.read_u32(144).unwrap(), cpu.fpc), (3, 0));
}

#[test]
fn a_source_with_a_bit_that_the_register_does_not_assign() {
    for bit in [
        0x0400_0000u32,
        0x0200_0000,
        0x0100_0000,
        0x0004_0000,
        0x0002_0000,
        0x0001_0000,
        0x0000_0080,
        0x0000_0040,
        0x0000_0020,
        0x0000_0010,
        0x0000_0008,
        0x0000_0004,
    ] {
        // Alone, and with a signal due: nothing changes.
        for (before, source) in [(0x0000_5501, bit), (0x0080_5501, 0x8000_0000 | bit)] {
            for (cpu, mem, step) in both(before, source, |_| ()) {
                assert_eq!(
                    step,
                    Step::ProgramInterruption(P::Specification),
                    "{bit:08X}"
                );
                assert_eq!(cpu.fpc, before, "{bit:08X}");
                assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
            }
        }
    }
    // Every assigned bit at once is a source.
    for (cpu, _, step) in both(0, 0xF8F8_FF03, |_| ()) {
        assert_eq!((step, cpu.fpc), (Step::Executed, 0xF8F8_FF03));
    }
}

#[test]
fn the_operand_of_lfas() {
    // On no boundary: LFAS X'21'(3).
    let (cpu, _, step) = exec(&[0xB2, 0xBD, 0x30, 0x21], |c, m| {
        c.fpc = 0x0040_0000;
        m.write(OPERAND + 1, &0xF800_5503u32.to_be_bytes()).unwrap();
        m.write(OPERAND, &[0xFF]).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    assert_eq!(cpu.fpc, 0xF840_4303);
    // A displacement of three digits: LFAS X'FE4'(4).
    let (cpu, _, step) = exec(&[0xB2, 0xBD, 0x4F, 0xE4], |c, m| {
        c.gpr[4] = 0x2040;
        m.write(0x3024, &0x0010_AA02u32.to_be_bytes()).unwrap();
    });
    assert_eq!((step, cpu.fpc), (Step::Executed, 0x0010_AA02));
    // No base register: LFAS X'F20', and bits 16-19 are no index.
    let (cpu, _, step) = exec(&[0xB2, 0xBD, 0x0F, 0x20], |_, m| {
        m.write(0x0F20, &0x8000_0001u32.to_be_bytes()).unwrap()
    });
    assert_eq!((step, cpu.fpc), (Step::Executed, 0x8000_0001));
    // An operand that is not in storage: the access exception, before
    // the signal that the register's flag would be; nothing changes.
    let (cpu, mem, step) = exec(&[0xB2, 0xBD, 0x40, 0x00], |c, _| {
        c.gpr[4] = 0x00FF_FFFC;
        c.fpc = 0x0080_5501;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(cpu.fpc, 0x0080_5501);
    assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
}

#[test]
fn the_register_of_sfasr() {
    // Each general register is R1, in bits 24-27.
    for r in [0usize, 2, 9, 15] {
        let (cpu, _, step) = exec(&[0xB3, 0x85, 0x00, (r << 4) as u8], |c, _| {
            c.fpc = 0x0040_0000;
            c.gpr[r] = 0x8008_5502;
        });
        assert_eq!((step, cpu.fpc), (Step::Executed, 0x8048_5502), "{r}");
        assert_eq!(cpu.gpr[r], 0x8008_5502);
    }
    // Bits 16-23 and 28-31 are no fields: SFASR 5 with ones there.
    for text in [[0xB3, 0x85, 0xFF, 0x50], [0xB3, 0x85, 0x00, 0x5F]] {
        let (cpu, _, step) = exec(&text, |c, _| {
            c.gpr[5] = 0x0000_0002;
            c.gpr[15] = 0x0000_0080;
        });
        assert_eq!((step, cpu.fpc), (Step::Executed, 2), "{text:02X?}");
    }
}

#[test]
fn in_the_bc_mode_no_code_is_stored() {
    let bc = |c: &mut Cpu| c.psw = Psw::from_bytes([0x00, 0x00, 0, 0, 0x30, 0, 0x10, 0x00]);
    // A signal: the interruption, with the code neither at 147 nor in
    // the register, which has the source's.
    for (cpu, mem, step) in both(0x0028_0000, 0x2800_5502, bc) {
        assert_eq!(step, Step::ProgramInterruption(P::Data));
        assert_eq!(mem.read_u32(144).unwrap(), 0xEEEE_EEEE);
        assert_eq!(cpu.fpc, 0x2828_5502);
        // The old PSW: the code 7, the length 4, the condition code 3,
        // the next instruction.
        assert_eq!(old_psw(&mem), [0x00, 0x00, 0x00, 0x07, 0xB0, 0, 0x10, 0x04]);
    }
    // No signal: as in the EC mode.
    for (cpu, _, step) in both(0x0040_0000, 0x0000_5503, bc) {
        assert_eq!((step, cpu.fpc), (Step::Executed, 0x0040_5503));
    }
    // Without the control bit.
    for (cpu, mem, step) in both(0, 1, |c| {
        bc(c);
        c.cr[0] &= !AFP;
    }) {
        assert_eq!(step, Step::ProgramInterruption(P::Data));
        assert_eq!((mem.read_u32(144).unwrap(), cpu.fpc), (0xEEEE_EEEE, 0));
    }
}

#[test]
fn executed_by_execute_and_bound_to_the_facility() {
    // EX 0,X'100'(,3) of SFASR 5 and of LFAS X'20'(3), with a signal.
    for target in [SFASR_5, LFAS] {
        let (cpu, mem, step) = exec(&[0x44, 0x00, 0x31, 0x00], |c, m| {
            m.write(0x3100, &target).unwrap();
            m.write(OPERAND, &0x4000_0001u32.to_be_bytes()).unwrap();
            c.gpr[5] = 0x4000_0001;
            c.gpr[0] = 0;
            c.fpc = 0x0040_0000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data));
        assert_eq!((mem.read_u32(144).unwrap(), cpu.fpc), (0x43, 0x4040_4301));
        assert_eq!(interruption(&mem), 0x0004_0007);
        assert_eq!(old_psw(&mem), [0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x04]);
    }
    // The standard facilities have neither; the facility's name brings
    // the binary floating point and the registers that it requires.
    assert!(!S370_STANDARD_FACILITIES.contains(facility(FACILITY)));
    let installed = facilities(&[FACILITY.into()]).unwrap();
    for id in [FACILITY, REQUIRED[0], REQUIRED[1]] {
        assert!(installed.set.contains(facility(id)), "{id}");
    }
    // The binary floating point alone has neither.
    let alone = facilities(&[REQUIRED[0].into()]).unwrap();
    assert!(!alone.set.contains(facility(FACILITY)));
    for text in [LFAS, SFASR_5] {
        let (mut cpu, mem) = machine();
        cpu.facilities.remove(facility(FACILITY));
        cpu.fpc = 0x0080_0000;
        cpu.gpr[5] = 0x8000_0000;
        mem.write(0x1000, &text).unwrap();
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(P::Operation),
            "{text:02X?}"
        );
        let noted = cpu.not_installed.take().expect("noted");
        assert_eq!(noted.facility.id, FACILITY, "{text:02X?}");
        assert_eq!(cpu.fpc, 0x0080_0000);
    }
}
