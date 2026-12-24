//! Instructions beyond S/370 that Hercules offers in S/370 mode (D101):
//! the thirteen of ESA/390's immediate-and-relative-instruction facility
//! (SA22-7832-12, chapters 5 and 7), INSERT PROGRAM MASK and DIVIDE,
//! extended, of 370-XA (SA22-7085-1, pp. 7-27 and 9-9), and the mode
//! instructions TAM, SAM24, SAM31 (SA22-7832-12, pp. 7-377, 7-399), BSM
//! and BASSM (SA22-7085-1, pp. 7-11, 7-12), on an S/370's registers of
//! 32 bits and addresses of 24.
//!
//! What each instruction means is tested in `ferrite_arch::general`; here
//! are the decoding, the operands, the condition code, the exceptions,
//! EXECUTE, PER and the facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step, facilities,
};
use ferrite_mem::MainStorage;

const RELATIVE: &str = "immediate-and-relative";
const IPM_DXR: &str = "hercules-ipm-dxr";
const N3: &str = "n3-instructions";
const BSM_BASSM: &str = "hercules-bsm-bassm";

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with both
/// facilities; a program interruption leads to a disabled wait at
/// X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in [RELATIVE, IPM_DXR, N3, BSM_BASSM] {
        cpu.facilities.insert(facility(id));
    }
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

/// An instruction of X'A7': R1 or the mask, the extension, I2.
fn ri(r1: u8, ext: u8, i2: i16) -> [u8; 4] {
    let i = i2.to_be_bytes();
    [0xA7, r1 << 4 | ext, i[0], i[1]]
}

/// The address after one step of `text`, with the registers 1 to 3 set.
fn address_after(text: &[u8], r: [u32; 3]) -> (u32, [u32; 3]) {
    let (cpu, _, step) = exec(text, |cpu, _| {
        cpu.gpr[1] = r[0];
        cpu.gpr[2] = r[1];
        cpu.gpr[3] = r[2];
    });
    assert_eq!(step, Step::Executed);
    (cpu.psw.address, [cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]])
}

#[test]
fn load_add_compare_and_multiply_halfword_immediate() {
    // LHI: the immediate with its sign; the condition code stays.
    for (i2, value) in [(0x1234, 0x0000_1234), (-2, 0xFFFF_FFFE), (0, 0)] {
        let (cpu, _, step) = exec(&ri(5, 0x8, i2), |cpu, _| {
            cpu.gpr[5] = 0xDEAD_BEEF;
            cpu.psw.cc = 2;
        });
        assert_eq!((step, cpu.gpr[5], cpu.psw.cc), (Step::Executed, value, 2));
        assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1004, 2));
    }
    // AHI: condition codes 0, 1 and 2.
    for (before, i2, after, cc) in [
        (5, -5, 0, 0),
        (5, -6, 0xFFFF_FFFF, 1),
        (0xFFFF_FFFF, 3, 2, 2),
        (0x7FFF_0000, 0x7FFF, 0x7FFF_7FFF, 2),
        (0x8000_8000, -0x8000, 0x8000_0000, 1),
    ] {
        let (cpu, _, step) = exec(&ri(7, 0xA, i2), |cpu, _| cpu.gpr[7] = before);
        assert_eq!((step, cpu.gpr[7], cpu.psw.cc), (Step::Executed, after, cc));
    }
    // An overflow: condition code 3 and the sum that the carry left,
    // without the mask no interruption.
    let (cpu, _, step) = exec(&ri(7, 0xA, 1), |cpu, _| cpu.gpr[7] = 0x7FFF_FFFF);
    assert_eq!(
        (step, cpu.gpr[7], cpu.psw.cc),
        (Step::Executed, 0x8000_0000, 3)
    );
    // With the fixed-point-overflow mask the interruption, the operation
    // completed: the sum is stored, the old PSW has the condition code 3
    // and the address of the next instruction.
    let (cpu, mem, step) = exec(&ri(7, 0xA, -1), |cpu, _| {
        cpu.gpr[7] = 0x8000_0000;
        cpu.psw.program_mask = Psw::FIXED_POINT_OVERFLOW;
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
    assert_eq!(cpu.gpr[7], 0x7FFF_FFFF);
    assert_eq!(mem.read_u64(40).unwrap(), 0x0008_3800_0000_1004);
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0008);
    // CHI: signed, and the register stays.
    for (r, i2, cc) in [
        (4, 4, 0),
        (3, 4, 1),
        (5, 4, 2),
        (0xFFFF_FFFF, -1, 0),
        (0xFFFF_FFFF, 0, 1),
        (0, -1, 2),
        (0x8000_0000, 0x7FFF, 1),
    ] {
        let (cpu, _, step) = exec(&ri(15, 0xE, i2), |cpu, _| {
            cpu.gpr[15] = r;
            cpu.psw.cc = 3;
        });
        assert_eq!((step, cpu.gpr[15], cpu.psw.cc), (Step::Executed, r, cc));
    }
    // MHI: the rightmost 32 bits of the product, no overflow, and the
    // condition code stays, also with the overflow mask.
    for (r, i2, product) in [
        (6, 7, 42),
        (6, -7, 0xFFFF_FFD6),
        (0xFFFF_FFFA, -7, 42),
        (0x4000_0000, 4, 0),
        (0x7FFF_FFFF, 2, 0xFFFF_FFFE),
        (0x1234_5678, 0, 0),
    ] {
        let (cpu, _, step) = exec(&ri(0, 0xC, i2), |cpu, _| {
            cpu.gpr[0] = r;
            cpu.psw.cc = 1;
            cpu.psw.program_mask = Psw::FIXED_POINT_OVERFLOW;
        });
        assert_eq!((step, cpu.gpr[0], cpu.psw.cc), (Step::Executed, product, 1));
    }
}

#[test]
fn test_under_mask_high_and_low() {
    // TMH tests bits 0-15, TML bits 16-31; the register stays.
    for (ext, r, mask, cc) in [
        (0x0, 0xF0F0_0000, 0xF0F0u16, 3),
        (0x0, 0x0000_FFFF, 0xFFFF, 0),
        (0x0, 0x8000_FFFF, 0xC000, 2),
        (0x0, 0x4000_FFFF, 0xC000, 1),
        (0x0, 0xFFFF_FFFF, 0x0000, 0),
        (0x1, 0x0000_F0F0, 0xF0F0, 3),
        (0x1, 0xFFFF_0000, 0xFFFF, 0),
        (0x1, 0xFFFF_8000, 0xC000, 2),
        (0x1, 0xFFFF_4000, 0xC000, 1),
        (0x1, 0xFFFF_0001, 0x0011, 1),
        (0x1, 0xFFFF_0010, 0x0011, 2),
    ] {
        let (cpu, _, step) = exec(&ri(9, ext, mask as i16), |cpu, _| cpu.gpr[9] = r);
        assert_eq!(
            (step, cpu.gpr[9], cpu.psw.cc),
            (Step::Executed, r, cc),
            "A79{ext:X} {r:08X} {mask:04X}"
        );
    }
}

#[test]
fn branch_relative_on_condition() {
    // The mask's bits 8, 4, 2 and 1 select the condition codes 0 to 3.
    for cc in 0..4u8 {
        for mask in 0..16u8 {
            let (cpu, _, step) = exec(&ri(mask, 0x4, 0x10), |cpu, _| cpu.psw.cc = cc);
            let taken = mask & (8 >> cc) != 0;
            assert_eq!(step, Step::Executed);
            assert_eq!(
                cpu.psw.address,
                if taken { 0x1020 } else { 0x1004 },
                "cc {cc} mask {mask}"
            );
            assert_eq!(cpu.psw.cc, cc);
        }
    }
    // Backwards, to itself, and the farthest in both directions; the
    // address has 24 bits and is not used to access storage: beyond the
    // 64K of this machine there is no exception.
    for (i2, target) in [
        (-2, 0x0FFC),
        (0, 0x1000),
        (i16::MAX, 0x1_0FFE),
        (i16::MIN, 0x00FF_1000),
        (-0x0801, 0x00FF_FFFE),
    ] {
        let (cpu, _, step) = exec(&ri(15, 0x4, i2), |_, _| {});
        assert_eq!((step, cpu.psw.address), (Step::Executed, target), "{i2}");
    }
}

#[test]
fn branch_relative_and_save() {
    // The link information as BAS's: the next instruction's address with
    // zeros in bits 0-7, whatever the condition code and program mask.
    let (cpu, _, step) = exec(&ri(14, 0x5, 0x100), |cpu, _| {
        cpu.gpr[14] = 0xFFFF_FFFF;
        cpu.psw.cc = 3;
        cpu.psw.program_mask = 0xF;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x0000_1004, 0x1200));
    assert_eq!(cpu.psw.cc, 3);
    // R1 = 0 saves as well, and the branch is taken (unlike BASR's R2).
    let (cpu, _, _) = exec(&ri(0, 0x5, -8), |cpu, _| cpu.gpr[0] = 0xFFFF_FFFF);
    assert_eq!((cpu.gpr[0], cpu.psw.address), (0x0000_1004, 0x0FF0));
}

#[test]
fn branch_relative_on_count() {
    for (count, after, taken) in [
        (2, 1, true),
        (1, 0, false),
        (0, 0xFFFF_FFFF, true),
        (0x8000_0000, 0x7FFF_FFFF, true),
    ] {
        let (cpu, _, step) = exec(&ri(1, 0x6, -4), |cpu, _| {
            cpu.gpr[1] = count;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.gpr[1], after);
        assert_eq!(cpu.psw.address, if taken { 0x0FF8 } else { 0x1004 });
        assert_eq!(cpu.psw.cc, 2);
    }
}

#[test]
fn branch_relative_on_index() {
    let brxh = |r1: u8, r3: u8| [0x84, r1 << 4 | r3, 0x00, 0x08];
    let brxle = |r1: u8, r3: u8| [0x85, r1 << 4 | r3, 0x00, 0x08];
    let (taken, not) = (0x1010, 0x1004);
    // R3 even: the increment in R3, the compare value in R3 + 1.
    assert_eq!(
        address_after(&brxh(1, 2), [5, 3, 7]),
        (taken, [8, 3, 7]),
        "8 > 7"
    );
    assert_eq!(address_after(&brxle(1, 2), [5, 3, 7]), (not, [8, 3, 7]));
    assert_eq!(address_after(&brxh(1, 2), [5, 3, 8]), (not, [8, 3, 8]));
    assert_eq!(address_after(&brxle(1, 2), [5, 3, 8]), (taken, [8, 3, 8]));
    // Signed: an increment of -1, a compare value of -1.
    let m1 = 0xFFFF_FFFF;
    assert_eq!(address_after(&brxh(1, 2), [0, m1, m1]), (not, [m1, m1, m1]));
    assert_eq!(
        address_after(&brxh(1, 2), [1, m1, m1]),
        (taken, [0, m1, m1])
    );
    assert_eq!(
        address_after(&brxle(1, 2), [0, m1, 0x7FFF_FFFF]),
        (taken, [m1, m1, 0x7FFF_FFFF])
    );
    // An overflow of the sum is ignored.
    assert_eq!(
        address_after(&brxh(1, 2), [0x7FFF_FFFF, 1, 0]),
        (not, [0x8000_0000, 1, 0])
    );
    // R3 odd: one register is the increment and the compare value.
    assert_eq!(address_after(&brxh(1, 3), [1, 0, 2]), (taken, [3, 0, 2]));
    assert_eq!(address_after(&brxle(1, 3), [1, 0, 2]), (not, [3, 0, 2]));
    assert_eq!(address_after(&brxle(1, 3), [0, 0, 2]), (taken, [2, 0, 2]));
    // R1 is the compare value's register: the sum is compared with the
    // value from before it was stored.
    assert_eq!(address_after(&brxh(3, 2), [0, 1, 10]), (taken, [0, 1, 11]));
    assert_eq!(address_after(&brxle(3, 2), [0, 1, 10]), (not, [0, 1, 11]));
    // R1 is the increment's register.
    assert_eq!(address_after(&brxh(2, 2), [0, 4, 7]), (taken, [0, 8, 7]));
    assert_eq!(address_after(&brxle(2, 2), [0, 4, 8]), (taken, [0, 8, 8]));
    // Backwards.
    let back = [0x85, 0x12, 0xFF, 0xFC];
    assert_eq!(address_after(&back, [0, 1, 5]), (0x0FF8, [1, 1, 5]));
}

#[test]
fn multiply_single() {
    // MS 3,X'7FD'(1,2): a word on no boundary, across two 2K blocks.
    let ms = [0x71, 0x31, 0x27, 0xFD];
    let (cpu, _, step) = exec(&ms, |cpu, mem| {
        cpu.gpr[1] = 0x1000;
        cpu.gpr[2] = 0x2000;
        cpu.gpr[3] = 0xFFFF_FFFD;
        cpu.psw.cc = 2;
        cpu.psw.program_mask = Psw::FIXED_POINT_OVERFLOW;
        mem.write(0x37FD, &0x0001_0003u32.to_be_bytes()).unwrap();
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[3], cpu.psw.cc), (0xFFFC_FFF7, 2));
    // The operand outside storage: an addressing exception, the register
    // unchanged.
    let (cpu, mem, step) = exec(&[0x71, 0x30, 0x20, 0x00], |cpu, _| {
        cpu.gpr[2] = 0x0001_0000;
        cpu.gpr[3] = 7;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(cpu.gpr[3], 7);
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0005);
    // MSR 4,5; and a register by itself.
    let msr = |r1: u8, r2: u8| [0xB2, 0x52, 0xFF, r1 << 4 | r2];
    let (cpu, _, step) = exec(&msr(4, 5), |cpu, _| {
        cpu.gpr[4] = 0x0001_0001;
        cpu.gpr[5] = 0xFFFF_FFFF;
        cpu.psw.cc = 1;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0xFFFE_FFFF, 0xFFFF_FFFF, 1)
    );
    let (cpu, _, _) = exec(&msr(6, 6), |cpu, _| cpu.gpr[6] = 0x0001_0000);
    assert_eq!(cpu.gpr[6], 0);
    let (cpu, _, _) = exec(&msr(6, 6), |cpu, _| cpu.gpr[6] = 0xFFFF_FFF9);
    assert_eq!(cpu.gpr[6], 49);
}

#[test]
fn insert_program_mask() {
    // Bits 16-23 and 28-31 of the instruction are ignored.
    for text in [[0xB2, 0x22, 0x00, 0x30], [0xB2, 0x22, 0xFF, 0x3F]] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.gpr[3] = 0xFF12_3456;
            cpu.gpr[15] = 0x1111_1111;
            cpu.psw.cc = 2;
            cpu.psw.program_mask = 0x5;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[3], cpu.gpr[15]), (0x2512_3456, 0x1111_1111));
        assert_eq!((cpu.psw.cc, cpu.psw.program_mask), (2, 0x5));
    }
    // In the BC mode the same two fields of the PSW.
    let (cpu, _, step) = exec(&[0xB2, 0x22, 0x00, 0x00], |cpu, _| {
        cpu.psw = Psw::from_bytes([0x00, 0x00, 0, 0, 0x3F, 0, 0x10, 0x00]);
        cpu.gpr[0] = 0x00AB_CDEF;
    });
    assert_eq!((step, cpu.gpr[0]), (Step::Executed, 0x3FAB_CDEF));
    let (cpu, _, _) = exec(&[0xB2, 0x22, 0x00, 0x00], |cpu, _| {
        cpu.gpr[0] = 0xFFFF_FFFF;
    });
    assert_eq!(cpu.gpr[0], 0x00FF_FFFF);
}

/// DXR R1,R2 with the two extended operands; returns the program
/// interruption if any, the first operand's pair after and the condition
/// code.
fn dxr(r1: u8, r2: u8, a: (u64, u64), b: (u64, u64), mask: u8) -> (Option<P>, (u64, u64), u8) {
    let (cpu, mem, step) = exec(&[0xB2, 0x2D, 0x00, r1 << 4 | r2], |cpu, _| {
        let (i, k) = (usize::from(r1 & 4) / 2, usize::from(r2 & 4) / 2);
        // The second first, so that R1 = R2 leaves the first operand.
        cpu.fpr[k] = b.0;
        cpu.fpr[k + 1] = b.1;
        cpu.fpr[i] = a.0;
        cpu.fpr[i + 1] = a.1;
        cpu.psw.cc = 2;
        cpu.psw.program_mask = mask;
    });
    let i = usize::from(r1 & 4) / 2;
    // After an interruption the condition code is the old PSW's.
    let (exception, cc) = match step {
        Step::Executed => (None, cpu.psw.cc),
        Step::ProgramInterruption(e) => (Some(e), (mem.read_u8(42).unwrap() >> 4) & 3),
        other => panic!("{other:?}"),
    };
    (exception, (cpu.fpr[i], cpu.fpr[i + 1]), cc)
}

#[test]
fn divide_extended() {
    let ok = None;
    let one = (0x4110_0000_0000_0000, 0x3300_0000_0000_0000);
    let two = (0x4120_0000_0000_0000, 0x3300_0000_0000_0000);
    let three = (0x4130_0000_0000_0000, 0);
    // 1 / 2 = 0.5: the low-order part has the sign and a characteristic
    // 14 less. The condition code stays.
    assert_eq!(
        dxr(0, 4, one, two, 0),
        (ok, (0x4080_0000_0000_0000, 0x3200_0000_0000_0000), 2)
    );
    assert_eq!(
        dxr(4, 0, one, two, 0),
        (ok, (0x4080_0000_0000_0000, 0x3200_0000_0000_0000), 2)
    );
    // 1 / 3: all 28 digits of the quotient, truncated.
    assert_eq!(
        dxr(0, 4, one, three, 0),
        (ok, (0x4055_5555_5555_5555, 0x3255_5555_5555_5555), 2)
    );
    // 2 / 3, rounded down as well.
    assert_eq!(
        dxr(0, 4, two, three, 0),
        (ok, (0x40AA_AAAA_AAAA_AAAA, 0x32AA_AAAA_AAAA_AAAA), 2)
    );
    // -6 / 2 = -3: a quotient digit left of the fraction, the sign by the
    // rules of algebra, in both parts.
    let minus_six = (0xC160_0000_0000_0000, 0);
    assert_eq!(
        dxr(0, 4, minus_six, two, 0),
        (ok, (0xC130_0000_0000_0000, 0xB300_0000_0000_0000), 2)
    );
    assert_eq!(
        dxr(0, 4, minus_six, (0xC120_0000_0000_0000, 0), 0),
        (ok, (0x4130_0000_0000_0000, 0x3300_0000_0000_0000), 2)
    );
    // The low-order digits take part; the sign and the characteristic of
    // an operand's low-order part do not.
    let fine = (0x4110_0000_0000_0000, 0xFF00_0000_0000_0001);
    assert_eq!(
        dxr(
            0,
            4,
            fine,
            (0x4110_0000_0000_0000, 0x8000_0000_0000_0000),
            0
        ),
        (ok, (0x4110_0000_0000_0000, 0x3300_0000_0000_0001), 2)
    );
    // (1 + 16^-27) / (1 - 16^-28): 1 + 16^-27 + 16^-28 and a rest, cut.
    assert_eq!(
        dxr(
            0,
            4,
            fine,
            (0x40FF_FFFF_FFFF_FFFF, 0x00FF_FFFF_FFFF_FFFF),
            0
        ),
        (ok, (0x4110_0000_0000_0000, 0x3300_0000_0000_0001), 2)
    );
    // Operands that are not normalized are normalized first: 1 as
    // 16^2 * 0.01, 2 with its one digit in the last of the 28.
    assert_eq!(
        dxr(
            0,
            4,
            (0x4201_0000_0000_0000, 0),
            (0x5C00_0000_0000_0000, 0x0000_0000_0000_0002),
            0
        ),
        (ok, (0x4080_0000_0000_0000, 0x3200_0000_0000_0000), 2)
    );
    // A register divided by itself.
    assert_eq!(
        dxr(4, 4, three, three, 0),
        (ok, (0x4110_0000_0000_0000, 0x3300_0000_0000_0000), 2)
    );
    // A zero dividend fraction: a true zero in both parts, with the plus
    // sign.
    assert_eq!(
        dxr(0, 4, (0xC500_0000_0000_0000, 0xB700_0000_0000_0000), two, 0),
        (ok, (0, 0), 2)
    );
    // A zero divisor fraction, also for zero by zero: the floating-point-
    // divide exception, the operation suppressed.
    let zero = (0x4500_0000_0000_0000, 0x7F00_0000_0000_0000);
    let divide = Some(P::FloatingPointDivide);
    assert_eq!(dxr(0, 4, one, zero, 0), (divide, one, 2));
    assert_eq!(dxr(0, 4, zero, zero, 0), (divide, zero, 2));
    // Exponent overflow, always an interruption: the characteristic 128
    // less than the correct one; so the low-order one, when it too is
    // above 127 (191 and 177 here), and not when it is not (130, 116).
    let large = (0x7F10_0000_0000_0000, 0);
    let overflow = Some(P::ExponentOverflow);
    assert_eq!(
        dxr(0, 4, large, (0x0110_0000_0000_0000, 0), 0),
        (overflow, (0x3F10_0000_0000_0000, 0x3100_0000_0000_0000), 2)
    );
    assert_eq!(
        dxr(0, 4, large, (0x3E10_0000_0000_0000, 0), 0),
        (overflow, (0x0210_0000_0000_0000, 0x7400_0000_0000_0000), 2)
    );
    // The largest characteristic that fits.
    assert_eq!(
        dxr(0, 4, large, (0x4110_0000_0000_0000, 0), 0),
        (ok, (0x7F10_0000_0000_0000, 0x7100_0000_0000_0000), 2)
    );
    // Exponent underflow: with the mask the characteristic 128 more and
    // the interruption, without it a true zero and none.
    let small = (0x0110_0000_0000_0000, 0);
    let by = (0x7F20_0000_0000_0000, 0);
    assert_eq!(
        dxr(0, 4, small, by, Psw::EXPONENT_UNDERFLOW),
        (
            Some(P::ExponentUnderflow),
            (0x4280_0000_0000_0000, 0x3400_0000_0000_0000),
            2
        )
    );
    assert_eq!(dxr(0, 4, small, by, 0), (ok, (0, 0), 2));
    // The smallest characteristic, zero: no underflow.
    assert_eq!(
        dxr(
            0,
            4,
            small,
            (0x4120_0000_0000_0000, 0),
            Psw::EXPONENT_UNDERFLOW
        ),
        (ok, (0x0080_0000_0000_0000, 0x7200_0000_0000_0000), 2)
    );
    // Only the low-order characteristic below zero is no underflow: it
    // wraps (6 - 14 + 128).
    assert_eq!(
        dxr(
            0,
            4,
            (0x0510_0000_0000_0000, 0),
            (0x4010_0000_0000_0000, 0),
            Psw::EXPONENT_UNDERFLOW
        ),
        (ok, (0x0610_0000_0000_0000, 0x7800_0000_0000_0000), 2)
    );
    // R1 and R2 must be 0 or 4: a specification exception before the
    // divisor is looked at.
    let specification = Step::ProgramInterruption(P::Specification);
    for (r1, r2) in [(2, 4), (0, 6), (1, 4), (4, 8), (6, 2), (0, 5)] {
        let (cpu, mem, step) = exec(&[0xB2, 0x2D, 0x00, r1 << 4 | r2], |cpu, _| {
            cpu.fpr = [one.0, one.1, 0, 0];
        });
        assert_eq!(step, specification, "DXR {r1},{r2}");
        assert_eq!(cpu.fpr, [one.0, one.1, 0, 0]);
        // ILC 2: the instruction has four bytes.
        assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0006);
    }
}

#[test]
fn test_and_set_addressing_mode() {
    // TAM: the 24-bit mode, condition code 0, whatever it was.
    for cc in 0..4 {
        let (cpu, _, step) = exec(&[0x01, 0x0B], |cpu, _| cpu.psw.cc = cc);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
        assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1002, 1));
    }
    // SAM24 and SAM31 change nothing: the condition code stays, and
    // after SAM31 the mode is still the 24-bit one for TAM, for an
    // address (LA 1,0(,2)) and for BALR's link.
    for sam in [0x0C, 0x0D] {
        let text = [0x01, sam, 0x01, 0x0B, 0x41, 0x10, 0x20, 0x00, 0x05, 0x30];
        let (mut cpu, mem) = machine();
        mem.write(0x1000, &text).unwrap();
        cpu.psw.cc = 3;
        cpu.gpr[2] = 0x7FFF_FFFF;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.psw.address), (3, 0x1002));
        assert_eq!(cpu.psw, {
            let mut p = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x02]);
            p.ilc = 1;
            p
        });
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.gpr[1], 0x00FF_FFFF);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.gpr[3], 0x4000_100A);
    }
    // The other operation codes of X'01' are none of this machine's,
    // SAM64 among them; UPDATE TREE (X'0102') is another facility's,
    // which the operator learns.
    for second in [0x00, 0x01, 0x02, 0x07, 0x0A, 0x0E, 0x0F, 0xFF] {
        let (cpu, mem, step) = exec(&[0x01, second], |_, _| {});
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Operation),
            "01{second:02X}"
        );
        assert_eq!(mem.read_u32(140).unwrap(), 0x0002_0001);
        let noted = cpu.not_installed.map(|n| n.facility.id);
        assert_eq!(noted, (second == 0x02).then_some("hercules-cfc-upt"));
    }
}

#[test]
fn branch_and_set_mode() {
    let bsm = |r1: u8, r2: u8| [0x0B, r1 << 4 | r2];
    // The branch address is bits 8-31 of R2, whatever bit 0 asks for;
    // R1 gets the mode's bit, a zero, in bit 0 and keeps the rest.
    for (r6, r14, after) in [
        (0xFFFF_FFFF, 0x8000_2000, 0x7FFF_FFFF),
        (0x8000_0001, 0x0000_2000, 0x0000_0001),
        (0x0012_3456, 0xFF00_2000, 0x0012_3456),
    ] {
        let (cpu, _, step) = exec(&bsm(6, 14), |cpu, _| {
            cpu.gpr[6] = r6;
            cpu.gpr[14] = r14;
            cpu.psw.cc = 2;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.psw.address, cpu.gpr[6], cpu.gpr[14]),
            (0x2000, after, r14)
        );
        assert_eq!(cpu.psw.cc, 2);
    }
    // R1 = 0: register 0 stays. R2 = 0: no branch.
    let (cpu, _, _) = exec(&bsm(0, 14), |cpu, _| {
        cpu.gpr[0] = 0xFFFF_FFFF;
        cpu.gpr[14] = 0x2000;
    });
    assert_eq!((cpu.psw.address, cpu.gpr[0]), (0x2000, 0xFFFF_FFFF));
    let (cpu, _, _) = exec(&bsm(6, 0), |cpu, _| {
        cpu.gpr[0] = 0x2000;
        cpu.gpr[6] = 0xFFFF_FFFF;
    });
    assert_eq!((cpu.psw.address, cpu.gpr[6]), (0x1002, 0x7FFF_FFFF));
    let (cpu, _, _) = exec(&bsm(0, 0), |cpu, _| cpu.gpr[0] = 0xFFFF_2000);
    assert_eq!((cpu.psw.address, cpu.gpr[0]), (0x1002, 0xFFFF_2000));
    // One register for both: the address from before the bit went in.
    let (cpu, _, _) = exec(&bsm(14, 14), |cpu, _| cpu.gpr[14] = 0x8000_2000);
    assert_eq!((cpu.psw.address, cpu.gpr[14]), (0x2000, 0x0000_2000));
    // The address is not used to access storage by the branch.
    let (cpu, _, step) = exec(&bsm(0, 14), |cpu, _| cpu.gpr[14] = 0x00F0_0001);
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x00F0_0001));
}

#[test]
fn branch_and_save_and_set_mode() {
    let bassm = |r1: u8, r2: u8| [0x0C, r1 << 4 | r2];
    // The link information: the next instruction's address with a zero
    // for the mode and zeros in bits 1-7, not BALR's form, in the BC
    // mode as well.
    for psw in [
        [0x00, 0x08, 0x3F, 0, 0, 0, 0x10, 0x00],
        [0x00, 0x00, 0, 0, 0x3F, 0, 0x10, 0x00],
    ] {
        let (cpu, _, step) = exec(&bassm(14, 15), |cpu, _| {
            cpu.psw = Psw::from_bytes(psw);
            cpu.gpr[14] = 0xFFFF_FFFF;
            cpu.gpr[15] = 0x8000_2000;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[14], cpu.psw.address), (0x0000_1002, 0x2000));
        assert_eq!((cpu.psw.cc, cpu.psw.program_mask), (3, 0xF));
    }
    // R2 = 0: the link is stored, no branch. R1 = 0: register 0 gets it.
    let (cpu, _, _) = exec(&bassm(14, 0), |cpu, _| cpu.gpr[0] = 0x2000);
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x1002, 0x1002));
    let (cpu, _, _) = exec(&bassm(0, 15), |cpu, _| cpu.gpr[15] = 0x2000);
    assert_eq!((cpu.gpr[0], cpu.psw.address), (0x1002, 0x2000));
    // One register for both: the branch goes to its old contents.
    let (cpu, _, _) = exec(&bassm(14, 14), |cpu, _| cpu.gpr[14] = 0x8000_2000);
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x1002, 0x2000));
}

#[test]
fn the_mode_instructions_by_execute_and_with_per() {
    // EXECUTE: BASSM's link is the address after EXECUTE; R1 of EXECUTE
    // changes the registers of BSM, and of X'01' the operation code:
    // X'0100' with X'0B' is TAM, TAM with X'04' is X'010F', none.
    let ex = |r1: u8| [0x44, r1 << 4, 0x08, 0x00];
    let (cpu, _, _) = exec(&ex(0), |cpu, mem| {
        cpu.gpr[15] = 0x2000;
        mem.write(0x800, &[0x0C, 0xEF]).unwrap();
    });
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x1004, 0x2000));
    let (cpu, _, _) = exec(&ex(1), |cpu, mem| {
        cpu.gpr[1] = 0x0E;
        cpu.gpr[14] = 0x2000;
        mem.write(0x800, &[0x0B, 0x00]).unwrap();
    });
    assert_eq!(cpu.psw.address, 0x2000);
    let (cpu, _, step) = exec(&ex(1), |cpu, mem| {
        cpu.gpr[1] = 0x0B;
        cpu.psw.cc = 3;
        mem.write(0x800, &[0x01, 0x00]).unwrap();
    });
    assert_eq!(
        (step, cpu.psw.cc, cpu.psw.address),
        (Step::Executed, 0, 0x1004)
    );
    let (_, mem, step) = exec(&ex(1), |cpu, mem| {
        cpu.gpr[1] = 0x04;
        mem.write(0x800, &[0x01, 0x0B]).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0001);
    // PER: a branch of BSM or BASSM is the successful-branching event
    // (SA22-7085-1, p. 4-14); without a branch there is none.
    let per = |text: [u8; 2], cr9: u32, r6: u32| {
        exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
            cpu.gpr[6] = r6;
            cpu.gpr[15] = 0x2000;
        })
    };
    for text in [[0x0B, 0x0F], [0x0C, 0xEF]] {
        let (_, mem, step) = per(text, 0x8000_0000, 0);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x8);
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        assert_eq!(mem.read_u32(44).unwrap(), 0x2000);
    }
    for text in [[0x0B, 0x60], [0x0C, 0xE0], [0x01, 0x0B], [0x01, 0x0D]] {
        let (_, _, step) = per(text, 0x8000_0000, 0);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // General-register alteration: BSM's bit in R1, also when the value
    // stays, and BASSM's link; not BSM with R1 = 0 (GA22-7000-10,
    // p. 4-20). Registers 0, 6 and 14 are designated.
    for (text, r6) in [
        ([0x0B, 0x60], 0xFFFF_FFFF),
        ([0x0B, 0x60], 0x0000_0001),
        ([0x0C, 0xE0], 0),
        ([0x0C, 0x00], 0),
    ] {
        let (_, mem, step) = per(text, 0x1000_8202, r6);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
    }
    for text in [[0x0B, 0x00], [0x0B, 0x0F], [0x01, 0x0B], [0x01, 0x0C]] {
        let (_, _, step) = per(text, 0x1000_8202, 0);
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn execute_of_a_relative_branch_counts_from_the_target() {
    // EX 0,X'800' with BRC 15,*+16 there: the branch address is the
    // target's address plus the offset, not EXECUTE's.
    let ex = |r1: u8| [0x44, r1 << 4, 0x08, 0x00];
    let (cpu, _, step) = exec(&ex(0), |_, mem| {
        mem.write(0x800, &ri(15, 0x4, 8)).unwrap();
    });
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x810));
    // Not taken: the instruction after EXECUTE.
    let (cpu, _, _) = exec(&ex(0), |_, mem| {
        mem.write(0x800, &ri(0, 0x4, 8)).unwrap();
    });
    assert_eq!(cpu.psw.address, 0x1004);
    // EXECUTE ORs bits 24-31 of R1 into the mask.
    let (cpu, _, _) = exec(&ex(5), |cpu, mem| {
        cpu.gpr[5] = 0xFFFF_FF80;
        mem.write(0x800, &ri(0, 0x4, -4)).unwrap();
    });
    assert_eq!(cpu.psw.address, 0x7F8);
    // BRAS: the link is the address after EXECUTE.
    let (cpu, _, _) = exec(&ex(0), |_, mem| {
        mem.write(0x800, &ri(14, 0x5, 0x20)).unwrap();
    });
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x1004, 0x840));
    // BRCT and BRXLE.
    let (cpu, _, _) = exec(&ex(0), |cpu, mem| {
        cpu.gpr[1] = 2;
        mem.write(0x800, &ri(1, 0x6, 2)).unwrap();
    });
    assert_eq!((cpu.gpr[1], cpu.psw.address), (1, 0x804));
    let (cpu, _, _) = exec(&ex(0), |cpu, mem| {
        cpu.gpr[2] = 1;
        cpu.gpr[3] = 1;
        mem.write(0x800, &[0x85, 0x12, 0x00, 0x03]).unwrap();
    });
    assert_eq!((cpu.gpr[1], cpu.psw.address), (1, 0x806));
}

#[test]
fn a_relative_branch_taken_is_a_per_event() {
    // PER for successful branching (CR9 bit 0) in the EC mode.
    let per = |text: [u8; 4]| {
        exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x8000_0000;
            cpu.gpr[1] = 2;
            cpu.gpr[2] = 1;
            cpu.gpr[3] = 9;
        })
    };
    for text in [
        ri(15, 0x4, 8),
        ri(14, 0x5, 8),
        ri(1, 0x6, 8),
        [0x84, 0x13, 0x00, 0x08],
        [0x85, 0x12, 0x00, 0x08],
    ] {
        let (_, mem, step) = per(text);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x8);
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        // The old PSW has the branch address.
        assert_eq!(mem.read_u32(44).unwrap(), 0x1010);
    }
    // Not taken: no event.
    for text in [ri(0, 0x4, 8), [0x84, 0x12, 0x00, 0x08]] {
        let (cpu, _, step) = per(text);
        assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1004));
    }
}

#[test]
fn a_register_they_alter_is_a_per_event() {
    // PER for general-register alteration (CR9 bit 3) of registers 1 and
    // 14: the event whenever a new value is placed in a designated
    // register, whatever the instruction (GA22-7000-10, p. 4-20). The
    // oracle reports it for IPM only (H50).
    let per = |text: [u8; 4], setup: fn(&mut Cpu)| {
        exec(&text, |cpu, mem| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x1000_4002;
            cpu.gpr[1] = 2;
            cpu.gpr[2] = 1;
            cpu.gpr[3] = 9;
            mem.write(0x800, &[0, 0, 0, 3]).unwrap();
            setup(cpu);
        })
    };
    for text in [
        ri(1, 0x8, 5),            // LHI
        ri(1, 0xA, 0),            // AHI, the same value again
        ri(1, 0xC, 3),            // MHI
        ri(14, 0x5, 8),           // BRAS
        ri(1, 0x6, 8),            // BRCT
        [0x84, 0x12, 0x00, 0x08], // BRXH
        [0x85, 0x12, 0x00, 0x08], // BRXLE
        [0x71, 0x10, 0x08, 0x00], // MS
        [0xB2, 0x52, 0x00, 0x12], // MSR
        [0xB2, 0x22, 0x00, 0x10], // IPM
    ] {
        let (_, mem, step) = per(text, |_| {});
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
    }
    // Another register, or none altered: no event.
    for text in [
        ri(2, 0x8, 5),            // LHI 2
        ri(1, 0xE, 5),            // CHI
        ri(1, 0x0, 5),            // TMH
        ri(1, 0x1, 5),            // TML
        ri(15, 0x4, 8),           // BRC
        [0x84, 0x32, 0x00, 0x08], // BRXH 3
    ] {
        let (_, _, step) = per(text, |_| {});
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
    // AHI that overflows with the mask on completes: the event comes
    // with the fixed-point-overflow interruption (p. 4-22).
    let (cpu, mem, step) = per(ri(1, 0xA, 1), |cpu| {
        cpu.gpr[1] = 0x7FFF_FFFF;
        cpu.psw.program_mask = Psw::FIXED_POINT_OVERFLOW;
    });
    assert_eq!(step, Step::ProgramInterruption(P::FixedPointOverflow));
    assert_eq!(cpu.gpr[1], 0x8000_0000);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0088);
    assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1);
    // MS whose operand cannot be fetched is suppressed: nothing altered,
    // no event.
    let (cpu, mem, step) = per([0x71, 0x10, 0x30, 0x00], |cpu| cpu.gpr[3] = 0x0001_0000);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[1], mem.read_u16(142).unwrap()), (2, 0x0005));
}

#[test]
fn all_of_them_in_the_problem_state() {
    for text in [
        ri(1, 0x0, 1),
        ri(1, 0x1, 1),
        ri(15, 0x4, 2),
        ri(1, 0x5, 2),
        ri(1, 0x6, 2),
        ri(1, 0x8, 1),
        ri(1, 0xA, 1),
        ri(1, 0xC, 1),
        ri(1, 0xE, 1),
        [0x84, 0x12, 0x00, 0x02],
        [0x85, 0x12, 0x00, 0x02],
        [0x71, 0x10, 0x08, 0x00],
        [0xB2, 0x52, 0x00, 0x12],
        [0xB2, 0x22, 0x00, 0x10],
        [0xB2, 0x2D, 0x00, 0x04],
        [0x01, 0x0B, 0x07, 0x00],
        [0x01, 0x0C, 0x07, 0x00],
        [0x01, 0x0D, 0x07, 0x00],
        [0x0B, 0x60, 0x07, 0x00],
        [0x0C, 0xE0, 0x07, 0x00],
    ] {
        let (_, _, step) = exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.fpr = [0x4110_0000_0000_0000; 4];
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_its_facility_each_is_an_operation_exception() {
    let four = |id: &'static str, text: [u8; 4]| (id, text.to_vec());
    let two = |id: &'static str, text: [u8; 2]| (id, text.to_vec());
    let all = [
        four(RELATIVE, ri(1, 0x0, 1)),
        four(RELATIVE, ri(1, 0x1, 1)),
        four(RELATIVE, ri(15, 0x4, 2)),
        four(RELATIVE, ri(1, 0x5, 2)),
        four(RELATIVE, ri(1, 0x6, 2)),
        four(RELATIVE, ri(1, 0x8, 1)),
        four(RELATIVE, ri(1, 0xA, 1)),
        four(RELATIVE, ri(1, 0xC, 1)),
        four(RELATIVE, ri(1, 0xE, 1)),
        four(RELATIVE, [0x84, 0x12, 0x00, 0x02]),
        four(RELATIVE, [0x85, 0x12, 0x00, 0x02]),
        four(RELATIVE, [0x71, 0x10, 0x08, 0x00]),
        four(RELATIVE, [0xB2, 0x52, 0x00, 0x12]),
        four(IPM_DXR, [0xB2, 0x22, 0x00, 0x10]),
        four(IPM_DXR, [0xB2, 0x2D, 0x00, 0x04]),
        two(N3, [0x01, 0x0B]),
        two(N3, [0x01, 0x0C]),
        two(N3, [0x01, 0x0D]),
        two(BSM_BASSM, [0x0B, 0x12]),
        two(BSM_BASSM, [0x0C, 0x12]),
    ];
    assert_eq!(all.len(), 20);
    for (id, text) in all {
        // On an S/370 with the standard facilities, and with all the
        // facilities beyond S/370 but the instruction's own.
        for others in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if others {
                    for other in [RELATIVE, IPM_DXR, N3, BSM_BASSM] {
                        if other != id {
                            cpu.facilities.insert(facility(other));
                        }
                    }
                }
                cpu.psw.cc = 3;
                cpu.gpr[1] = 0x1234_5678;
                cpu.gpr[2] = 0x2000;
                cpu.gpr[3] = 1;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(mem.read_u32(140).unwrap(), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!(cpu.gpr[1], 0x1234_5678);
            // The operator learns which facility has the instruction
            // (FE0213I): for X'84' and X'85' the one that can be
            // installed, not the direct control.
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (id, 0x1000));
            assert_eq!(noted.text, text);
        }
    }
}

#[test]
fn the_unassigned_extensions_of_a7_are_operation_exceptions() {
    for ext in [0x2, 0x3, 0x7, 0x9, 0xB, 0xD, 0xF] {
        let (cpu, _, step) = exec(&ri(1, ext, 1), |cpu, _| cpu.gpr[1] = 5);
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "A71{ext:X}");
        assert_eq!(cpu.gpr[1], 5);
        // No facility has them: nothing for the operator.
        assert!(cpu.not_installed.is_none());
    }
}

#[test]
fn hercules_one_name_installs_what_is_built() {
    let names = |list: &[(&'static str, &'static str)]| list.to_vec();
    let i = facilities(&["hercules-370-extension".into()]).unwrap();
    assert!(i.set.contains(facility("hercules-370-extension")));
    assert!(i.set.contains(facility(RELATIVE)));
    // IPM and DXR are no part of Hercules' option: it has them without.
    assert!(!i.set.contains(facility(IPM_DXR)));
    assert!(i.set.contains(facility(N3)) && i.set.contains(facility(BSM_BASSM)));
    assert_eq!(
        names(&i.with),
        [
            (RELATIVE, "hercules-370-extension"),
            (N3, "hercules-370-extension"),
            ("long-displacement", "hercules-370-extension"),
            (BSM_BASSM, "hercules-370-extension"),
            ("hercules-cfc-upt", "hercules-370-extension"),
            ("hercules-cuse", "hercules-370-extension"),
            ("hercules-halfword-immediates", "hercules-370-extension"),
            ("extended-immediate", "hercules-370-extension"),
            ("general-instructions-extension", "hercules-370-extension"),
            ("execute-extensions", "hercules-370-extension"),
            ("distinct-operands", "hercules-370-extension"),
            ("load-store-on-condition-1", "hercules-370-extension"),
            ("interlocked-access-1", "hercules-370-extension"),
            ("compare-and-swap-and-store", "hercules-370-extension"),
            ("compare-and-move-extended", "hercules-370-extension"),
            ("string-instruction", "hercules-370-extension"),
            ("checksum", "hercules-370-extension"),
            ("extended-translation-1", "hercules-370-extension"),
            ("extended-translation-2", "hercules-370-extension"),
            ("etf2-enhancement", "hercules-370-extension"),
            ("extended-translation-3", "hercules-370-extension"),
            ("parsing-enhancement", "hercules-370-extension"),
            ("square-root", "hercules-370-extension"),
            ("basic-floating-point-extensions", "hercules-370-extension"),
            ("fps-sign-handling", "hercules-370-extension"),
            ("hfp-multiply-add-subtract", "hercules-370-extension"),
            ("hfp-unnormalized-extensions", "hercules-370-extension"),
            ("hfp-extensions", "hercules-370-extension"),
            ("binary-floating-point", "hercules-370-extension"),
            ("ieee-exception-simulation", "hercules-370-extension"),
            ("floating-point-extension", "hercules-370-extension"),
            ("message-security-assist", "hercules-370-extension"),
            ("msa-dea", "hercules-370-extension"),
            ("msa-extension-1", "hercules-370-extension"),
            ("msa-extension-2", "hercules-370-extension"),
            ("msa-extension-3", "hercules-370-extension"),
            ("msa-extension-4", "hercules-370-extension"),
            ("msa-extension-5", "hercules-370-extension"),
            ("msa-extension-7", "hercules-370-extension"),
            ("compression", "hercules-370-extension"),
        ]
    );
    // Every member is built now: none is named as missing.
    assert!(i.missing.is_empty());
    // Each by its own name.
    let i = facilities(&[RELATIVE.into(), IPM_DXR.into()]).unwrap();
    assert!(i.set.contains(facility(RELATIVE)) && i.set.contains(facility(IPM_DXR)));
    assert!(!i.set.contains(facility("hercules-370-extension")));
    assert!(i.with.is_empty() && i.missing.is_empty());
    // A facility not built cannot be installed by its own name.
    let e = facilities(&["suspend-and-resume".into()]).unwrap_err();
    assert!(e.contains("not modelled yet"), "{e}");
    // Extended-translation facility 3 and the parsing-enhancement
    // facility require no other.
    for id in ["extended-translation-3", "parsing-enhancement"] {
        let i = facilities(&[id.into()]).unwrap();
        assert!(i.set.contains(facility(id)), "{id}");
        assert!(i.with.is_empty() && i.missing.is_empty(), "{id}");
    }
    // The enhancement of facility 2's translates brings the facility.
    let i = facilities(&["etf2-enhancement".into()]).unwrap();
    assert!(i.set.contains(facility("extended-translation-2")));
    assert_eq!(
        names(&i.with),
        [("extended-translation-2", "etf2-enhancement")]
    );
    // No standard facility: an S/370 as before has none of them.
    for id in [RELATIVE, IPM_DXR, N3, BSM_BASSM, "hercules-370-extension"] {
        assert!(!S370_STANDARD_FACILITIES.contains(facility(id)), "{id}");
    }
}
