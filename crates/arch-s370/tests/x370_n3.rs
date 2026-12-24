//! The rest of N3, the instructions that z/Architecture added to
//! ESA/390, as ESA/390 defines them (SA22-7201-08, chapter 7), on an
//! S/370's registers of 32 bits and addresses of 24: ALC, ALCR, SLB,
//! SLBR, ML, MLR, DL, DLR, LRV, LRVH, LRVR, STRV, STRVH, RLL, EPSW,
//! LARL, BRCL and BRASL, and the displacement of 20 bits that
//! z/Architecture's long-displacement facility gives those of X'E3' and
//! X'EB' (SA22-7832-12, p. 5-11).
//!
//! What each instruction means is tested in `ferrite_arch::general`; here
//! are the decoding, the operands, the condition code, the exceptions,
//! EXECUTE, PER and the facilities.

use ferrite_arch_s370::{
    Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES,
    Step,
};
use ferrite_mem::MainStorage;

const N3: &str = "n3-instructions";
const LONG: &str = "long-displacement";

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with N3
/// and the long-displacement facility; a program interruption leads to
/// a disabled wait at X'2000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(N3));
    cpu.facilities.insert(facility(LONG));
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

/// An instruction of X'B9' in the RRE format.
fn rre(op: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB9, op, 0, r1 << 4 | r2]
}

/// An instruction of X'E3': R1, X2, B2, the displacement's low 12 bits
/// and its high 8, the operation code's second byte.
fn rxy(op: u8, r1: u8, x2: u8, b2: u8, dl: u16, dh: u8) -> [u8; 6] {
    [
        0xE3,
        r1 << 4 | x2,
        b2 << 4 | (dl >> 8) as u8,
        dl as u8,
        dh,
        op,
    ]
}

/// An instruction of X'C0': R1 or the mask, the extension, I2.
fn ril(r1: u8, ext: u8, i2: i32) -> [u8; 6] {
    let i = i2.to_be_bytes();
    [0xC0, r1 << 4 | ext, i[0], i[1], i[2], i[3]]
}

const ALCR: u8 = 0x98;
const SLBR: u8 = 0x99;
const MLR: u8 = 0x96;
const DLR: u8 = 0x97;

#[test]
fn add_logical_with_carry_and_subtract_logical_with_borrow() {
    // The carry in is the left bit of the condition code, in the EC mode
    // and in the BC mode: 5 + 7 and 7 - 5 with each condition code.
    for bc in [false, true] {
        for (cc, sum, difference) in [(0, 12, 1), (1, 12, 1), (2, 13, 2), (3, 13, 2)] {
            for (op, a, b, result, cc_after) in [(ALCR, 5, 7, sum, 1), (SLBR, 7, 5, difference, 3)]
            {
                let (cpu, _, step) = exec(&rre(op, 1, 2), |cpu, _| {
                    if bc {
                        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                    }
                    cpu.psw.cc = cc;
                    cpu.gpr[1] = a;
                    cpu.gpr[2] = b;
                });
                assert_eq!(step, Step::Executed);
                assert_eq!(
                    (cpu.gpr[1], cpu.psw.cc),
                    (result, cc_after),
                    "{op:02X} cc {cc}"
                );
                assert_eq!((cpu.gpr[2], cpu.psw.address, cpu.psw.ilc), (b, 0x1004, 2));
            }
        }
    }
    // The four condition codes of each, and a chain of two words:
    // FFFFFFFF + 1 carries into the next word.
    for (op, a, b, cc, result, cc_after) in [
        (ALCR, 0, 0, 0, 0, 0),
        (ALCR, 0xFFFF_FFFF, 0, 2, 0, 2),
        (ALCR, 0xFFFF_FFFF, 0xFFFF_FFFF, 3, 0xFFFF_FFFF, 3),
        (ALCR, 0x8000_0000, 0x8000_0000, 1, 0, 2),
        (SLBR, 0, 0xFFFF_FFFF, 0, 0, 0),
        (SLBR, 5, 7, 2, 0xFFFF_FFFE, 1),
        (SLBR, 5, 5, 3, 0, 2),
        (SLBR, 5, 5, 1, 0xFFFF_FFFF, 1),
    ] {
        let (cpu, _, _) = exec(&rre(op, 4, 9), |cpu, _| {
            cpu.psw.cc = cc;
            cpu.gpr[4] = a;
            cpu.gpr[9] = b;
        });
        assert_eq!(
            (cpu.gpr[4], cpu.psw.cc),
            (result, cc_after),
            "{op:02X} {a:X} {b:X}"
        );
    }
    // One register for both operands.
    let (cpu, _, _) = exec(&rre(ALCR, 3, 3), |cpu, _| {
        cpu.psw.cc = 2;
        cpu.gpr[3] = 0x8000_0001;
    });
    assert_eq!((cpu.gpr[3], cpu.psw.cc), (3, 3));
    // ALC and SLB: a word of storage on any boundary, by base, index and
    // displacement.
    for (op, result, cc_after) in [
        (0x98, 0x1122_3345 + 0x10 + 1, 1),
        (0x99, 0x10u32.wrapping_sub(0x1122_3345), 1),
    ] {
        let (cpu, _, step) = exec(&rxy(op, 1, 2, 3, 0x003, 0), |cpu, mem| {
            mem.write(0x3103, &[0x11, 0x22, 0x33, 0x45]).unwrap();
            cpu.psw.cc = 2;
            cpu.gpr[1] = 0x10;
            cpu.gpr[2] = 0x100;
            cpu.gpr[3] = 0xFF00_3000;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (result, cc_after), "{op:02X}");
        assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1006, 3));
    }
    // The second operand cannot be fetched: an addressing exception, and
    // the register and the condition code stay.
    for op in [0x98, 0x99] {
        let (cpu, mem, step) = exec(&rxy(op, 1, 0, 3, 0, 0), |cpu, _| {
            cpu.psw.cc = 2;
            cpu.gpr[1] = 7;
            cpu.gpr[3] = 0x0001_0000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing));
        assert_eq!((cpu.gpr[1], mem.read_u32(140).unwrap()), (7, 0x0006_0005));
        assert_eq!(mem.read_u64(40).unwrap(), 0x0008_2000_0000_1006);
    }
}

#[test]
fn multiply_logical_and_divide_logical() {
    // MLR: the multiplicand is R1 + 1, what R1 holds is ignored, the
    // product is the pair; the condition code stays.
    let (cpu, _, step) = exec(&rre(MLR, 4, 7), |cpu, _| {
        cpu.psw.cc = 2;
        cpu.gpr[4] = 0xDEAD_BEEF;
        cpu.gpr[5] = 0xFFFF_FFFF;
        cpu.gpr[7] = 0xFFFF_FFFF;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[4], cpu.gpr[5], cpu.psw.cc), (0xFFFF_FFFE, 1, 2));
    // The multiplier in the pair itself: R1 + 1 times R1 + 1.
    let (cpu, _, _) = exec(&rre(MLR, 4, 5), |cpu, _| cpu.gpr[5] = 0x0001_0000);
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (1, 0));
    // ML: the multiplier is a word of storage.
    let (cpu, _, step) = exec(&rxy(0x96, 2, 0, 9, 0x001, 0), |cpu, mem| {
        mem.write(0x3001, &[0x80, 0x00, 0x00, 0x00]).unwrap();
        cpu.gpr[3] = 6;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!((step, cpu.gpr[2], cpu.gpr[3]), (Step::Executed, 3, 0));
    // DLR: the dividend is the pair, the remainder goes to R1 and the
    // quotient to R1 + 1.
    let (cpu, _, step) = exec(&rre(DLR, 4, 7), |cpu, _| {
        cpu.psw.cc = 1;
        cpu.gpr[4] = 0xFFFF_FFFE;
        cpu.gpr[5] = 0xFFFF_FFFF;
        cpu.gpr[7] = 0xFFFF_FFFF;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[4], cpu.gpr[5], cpu.psw.cc),
        (0xFFFF_FFFE, 0xFFFF_FFFF, 1)
    );
    // DL: the divisor is a word of storage.
    let (cpu, _, step) = exec(&rxy(0x97, 2, 0, 9, 0x001, 0), |cpu, mem| {
        mem.write(0x3001, &[0x11, 0x22, 0x33, 0x44]).unwrap();
        cpu.gpr[2] = 0;
        cpu.gpr[3] = 0xFFFF_FFFF;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(
        (step, cpu.gpr[2], cpu.gpr[3]),
        (Step::Executed, 0x1021_3247, 14)
    );
    // A divisor of zero, zero by zero, and a quotient of more than 32
    // bits: a fixed-point-divide exception, and the registers stay.
    for (high, low, divisor) in [
        (0, 5, 0),
        (0, 0, 0),
        (1, 0, 1),
        (0xFFFF_FFFF, 0, 0xFFFF_FFFF),
    ] {
        let (cpu, mem, step) = exec(&rre(DLR, 4, 7), |cpu, _| {
            cpu.gpr[4] = high;
            cpu.gpr[5] = low;
            cpu.gpr[7] = divisor;
        });
        assert_eq!(step, Step::ProgramInterruption(P::FixedPointDivide));
        assert_eq!((cpu.gpr[4], cpu.gpr[5]), (high, low));
        assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0009);
    }
    // An odd R1 is a specification exception, for the storage forms
    // before the second operand is looked at (it cannot be fetched).
    for text in [rre(MLR, 3, 7).to_vec(), rre(DLR, 3, 7).to_vec()] {
        let (cpu, _, step) = exec(&text, |cpu, _| {
            cpu.gpr[3] = 1;
            cpu.gpr[4] = 2;
            cpu.gpr[7] = 3;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Specification));
        assert_eq!((cpu.gpr[3], cpu.gpr[4]), (1, 2));
    }
    for op in [0x96, 0x97] {
        let (_, _, step) = exec(&rxy(op, 3, 0, 9, 0, 0), |cpu, _| cpu.gpr[9] = 0x0001_0000);
        assert_eq!(
            step,
            Step::ProgramInterruption(P::Specification),
            "{op:02X}"
        );
        let (_, _, step) = exec(&rxy(op, 2, 0, 9, 0, 0), |cpu, _| cpu.gpr[9] = 0x0001_0000);
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
    }
}

#[test]
fn load_reversed_and_store_reversed() {
    // LRVR: the four bytes in the other order; the condition code stays.
    let (cpu, _, step) = exec(&[0xB9, 0x1F, 0, 0x12], |cpu, _| {
        cpu.psw.cc = 3;
        cpu.gpr[2] = 0x1122_3344;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.psw.cc),
        (0x4433_2211, 0x1122_3344, 3)
    );
    let (cpu, _, _) = exec(&[0xB9, 0x1F, 0, 0x55], |cpu, _| cpu.gpr[5] = 0x0102_0304);
    assert_eq!(cpu.gpr[5], 0x0403_0201);
    // LRV and LRVH from storage on any boundary; LRVH leaves bits 0-15.
    let data = |mem: &MainStorage| mem.write(0x3001, &[0x11, 0x22, 0x33, 0x44, 0x55]).unwrap();
    let (cpu, _, step) = exec(&rxy(0x1E, 1, 0, 9, 0x001, 0), |cpu, mem| {
        data(mem);
        cpu.gpr[1] = 0xFFFF_FFFF;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x4433_2211));
    let (cpu, _, step) = exec(&rxy(0x1F, 1, 0, 9, 0x001, 0), |cpu, mem| {
        data(mem);
        cpu.gpr[1] = 0xAAAA_BBBB;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0xAAAA_2211));
    // STRV stores four bytes, STRVH the two of bits 16-31; what is
    // beside them stays.
    for (op, stored) in [
        (0x3E, [0xEE, 0xEF, 0xBE, 0xAD, 0xDE, 0xEE]),
        (0x3F, [0xEE, 0xEF, 0xBE, 0xEE, 0xEE, 0xEE]),
    ] {
        let (cpu, mem, step) = exec(&rxy(op, 1, 0, 9, 0x001, 0), |cpu, mem| {
            mem.write(0x3000, &[0xEE; 6]).unwrap();
            cpu.psw.cc = 1;
            cpu.gpr[1] = 0xDEAD_BEEF;
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
        let mut b = [0u8; 6];
        mem.read(0x3000, &mut b).unwrap();
        assert_eq!((b, cpu.gpr[1]), (stored, 0xDEAD_BEEF), "{op:02X}");
    }
    // Where the storage operand cannot be accessed: an addressing
    // exception, a protection exception for a store into a block of
    // another key; nothing is loaded or stored.
    for op in [0x1E, 0x1F, 0x3E, 0x3F] {
        let (cpu, _, step) = exec(&rxy(op, 1, 0, 9, 0, 0), |cpu, _| {
            cpu.gpr[1] = 5;
            cpu.gpr[9] = 0x0001_0000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Addressing), "{op:02X}");
        assert_eq!(cpu.gpr[1], 5);
    }
    for op in [0x3E, 0x3F] {
        let (_, mem, step) = exec(&rxy(op, 1, 0, 9, 0, 0), |cpu, mem| {
            mem.set_key(0x3000, ferrite_mem::StorageKey::from_byte(0x20))
                .unwrap();
            cpu.psw.key = 1;
            cpu.gpr[1] = 0xDEAD_BEEF;
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(mem.read_u32(0x3000).unwrap(), 0);
    }
}

#[test]
fn rotate_left_single_logical() {
    let rll = |r1: u8, r3: u8, b2: u8, dl: u16, dh: u8| {
        [
            0xEB,
            r1 << 4 | r3,
            b2 << 4 | (dl >> 8) as u8,
            dl as u8,
            dh,
            0x1D,
        ]
    };
    // The rightmost six bits of the second-operand address are the
    // amount; nothing is fetched (the address is beyond storage); R3 and
    // the condition code stay.
    for (base, dl, value, result) in [
        (0, 4, 0x8000_0001, 0x0000_0018),
        (0, 0, 0x8000_0001, 0x8000_0001),
        (0, 31, 0x8000_0001, 0xC000_0000),
        (0, 32, 0x8000_0001, 0x8000_0001),
        (0, 63, 0x8000_0001, 0xC000_0000),
        (0, 64, 0x8000_0001, 0x8000_0001),
        (0x00FF_F040, 4, 0x8000_0001, 0x0000_0018),
        (30, 3, 0x0000_0001, 0x0000_0002),
    ] {
        let (cpu, _, step) = exec(&rll(1, 3, 2, dl, 0), |cpu, _| {
            cpu.psw.cc = 2;
            cpu.gpr[1] = 0xFFFF_FFFF;
            cpu.gpr[2] = base;
            cpu.gpr[3] = value;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.gpr[1], cpu.gpr[3], cpu.psw.cc),
            (result, value, 2),
            "{base:X}+{dl}"
        );
        assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1006, 3));
    }
    // One register for both, and no base: the displacement alone. The
    // displacement's high part adds whole multiples of 64.
    let (cpu, _, _) = exec(&rll(5, 5, 0, 8, 0x7F), |cpu, _| cpu.gpr[5] = 0x1234_5678);
    assert_eq!(cpu.gpr[5], 0x3456_7812);
}

#[test]
fn extract_psw() {
    let epsw = |r1: u8, r2: u8| rre(0x8D, r1, r2);
    // The EC mode: bits 0-31 of the PSW as they are; bit 32 is zero, so
    // R2 gets zeros, not the instruction address (p. 7-76).
    let (cpu, _, step) = exec(&epsw(1, 2), |cpu, _| {
        cpu.psw = Psw::from_bytes([0x40, 0x39, 0x2F, 0x00, 0x00, 0x00, 0x10, 0x00]);
        cpu.cr[9] = 0;
        cpu.gpr[1] = 0xFFFF_FFFF;
        cpu.gpr[2] = 0xFFFF_FFFF;
    });
    // Not privileged: executed in the problem state.
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.psw.cc), (0x4039_2F00, 0, 2));
    assert_eq!(cpu.psw.address, 0x1004);
    // The R2 field zero: register 0 is not changed. R1 may be register 0.
    let (cpu, _, _) = exec(&epsw(1, 0), |cpu, _| {
        cpu.psw.cc = 1;
        cpu.gpr[0] = 0xFFFF_FFFF;
    });
    assert_eq!((cpu.gpr[1], cpu.gpr[0]), (0x0008_1000, 0xFFFF_FFFF));
    let (cpu, _, _) = exec(&epsw(0, 2), |cpu, _| cpu.gpr[2] = 0xFFFF_FFFF);
    assert_eq!((cpu.gpr[0], cpu.gpr[2]), (0x0008_0000, 0));
    // One register for both: the second operand is placed after the
    // first ("subsequently").
    let (cpu, _, _) = exec(&epsw(1, 1), |cpu, _| cpu.gpr[1] = 0xFFFF_FFFF);
    assert_eq!(cpu.gpr[1], 0);
    // The BC mode: the system mask, the key with M, W and P, and the
    // interruption code's field; bit 32 is the left bit of the
    // instruction-length code, a one for an instruction of four bytes.
    let bc = |cpu: &mut Cpu| {
        cpu.psw = Psw::from_bytes([0xFE, 0x31, 0x00, 0x00, 0x1F, 0x00, 0x10, 0x00]);
        cpu.gpr[1] = 0xFFFF_FFFF;
        cpu.gpr[2] = 0xFFFF_FFFF;
    };
    let (cpu, _, step) = exec(&epsw(1, 2), |cpu, _| bc(cpu));
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.psw.cc),
        (0xFE31_0000, 0x8000_0000, 1)
    );
    let (cpu, _, _) = exec(&epsw(1, 1), |cpu, _| bc(cpu));
    assert_eq!(cpu.gpr[1], 0x8000_0000);
}

#[test]
fn load_address_and_branch_relative_long() {
    // LARL: the number of halfwords from the instruction's address, in
    // 24 bits with zeros in bits 0-7; no storage is accessed, and the
    // condition code stays.
    for (i2, address) in [
        (0x800, 0x2000),
        (0, 0x1000),
        (-2, 0x0FFC),
        (-0x1000, 0x00FF_F000),
        (0x0080_0000, 0x1000),
        (0x4000_0000, 0x1000),
        (0x007F_7800, 0x00FF_0000),
        (0x007F_F800, 0),
        (i32::MIN, 0x1000),
        (i32::MAX, 0x0FFE),
    ] {
        let (cpu, _, step) = exec(&ril(1, 0x0, i2), |cpu, _| {
            cpu.psw.cc = 2;
            cpu.gpr[1] = 0xFFFF_FFFF;
        });
        assert_eq!(step, Step::Executed, "{i2:X}");
        assert_eq!((cpu.gpr[1], cpu.psw.cc), (address, 2), "{i2:X}");
        assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1006, 3));
    }
    // BRCL: the mask's bits 8, 4, 2 and 1 for the condition codes 0 to 3.
    for cc in 0..4u8 {
        for mask in 0..16u8 {
            let (cpu, _, step) = exec(&ril(mask, 0x4, 0x800), |cpu, _| cpu.psw.cc = cc);
            let taken = mask & (8 >> cc) != 0;
            assert_eq!(step, Step::Executed);
            assert_eq!(
                cpu.psw.address,
                if taken { 0x2000 } else { 0x1006 },
                "{mask} {cc}"
            );
            assert_eq!(cpu.psw.cc, cc);
        }
    }
    // A branch address beyond 24 bits wraps; backwards too.
    let (cpu, _, _) = exec(&ril(15, 0x4, 0x0080_0800), |_, _| {});
    assert_eq!(cpu.psw.address, 0x2000);
    let (cpu, _, _) = exec(&ril(15, 0x4, -0x400), |_, _| {});
    assert_eq!(cpu.psw.address, 0x0800);
    // BRASL: the next instruction's address with zeros in bits 0-7 as the
    // link, whatever the condition code and the program mask are, then
    // the branch; R1 = 0 links in register 0.
    for r1 in [14, 0] {
        let (cpu, _, step) = exec(&ril(r1, 0x5, 0x800), |cpu, _| {
            cpu.psw.cc = 3;
            cpu.psw.program_mask = 0xF;
            cpu.gpr[usize::from(r1)] = 0xFFFF_FFFF;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.gpr[usize::from(r1)], 0x0000_1006);
        assert_eq!((cpu.psw.address, cpu.psw.cc), (0x2000, 3));
    }
    // In the BC mode the link is the same: an address, not BAL's word.
    let (cpu, _, _) = exec(&ril(14, 0x5, 0x800), |cpu, _| {
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0x3F, 0, 0x10, 0x00]);
    });
    assert_eq!((cpu.gpr[14], cpu.psw.address), (0x0000_1006, 0x2000));
}

#[test]
fn by_execute_the_relative_address_counts_from_the_target() {
    // EX 0,0(9) with the target at X'3000': the address is relative to
    // the target (pp. 5-9 and 7-80), BRASL's link is the instruction
    // after EXECUTE.
    let by_ex = |target: [u8; 6]| {
        exec(&[0x44, 0x00, 0x90, 0x00], |cpu, mem| {
            mem.write(0x3000, &target).unwrap();
            cpu.gpr[9] = 0x3000;
            cpu.gpr[1] = 0xFFFF_FFFF;
            cpu.gpr[14] = 0xFFFF_FFFF;
        })
    };
    let (cpu, _, step) = by_ex(ril(1, 0x0, 0x10));
    assert_eq!(
        (step, cpu.gpr[1], cpu.psw.address),
        (Step::Executed, 0x3020, 0x1004)
    );
    let (cpu, _, step) = by_ex(ril(14, 0x5, 0x808));
    assert_eq!(
        (step, cpu.gpr[14], cpu.psw.address),
        (Step::Executed, 0x1004, 0x4010)
    );
    let (cpu, _, step) = by_ex(ril(15, 0x4, 0x808));
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x4010));
    let (cpu, _, step) = by_ex(ril(0, 0x4, 0x808));
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1004));
    // EXECUTE's register is ORed into bits 8-15: the R1 field of LARL
    // and its extension, which makes another operation code of X'C0'.
    let (cpu, _, step) = exec(&[0x44, 0x20, 0x90, 0x00], |cpu, mem| {
        mem.write(0x3000, &ril(1, 0x0, 0x10)).unwrap();
        cpu.gpr[9] = 0x3000;
        cpu.gpr[2] = 0x40;
    });
    assert_eq!((step, cpu.gpr[5], cpu.gpr[1]), (Step::Executed, 0x3020, 0));
    let (_, mem, step) = exec(&[0x44, 0x20, 0x90, 0x00], |cpu, mem| {
        mem.write(0x3000, &ril(1, 0x0, 0x10)).unwrap();
        cpu.gpr[9] = 0x3000;
        cpu.gpr[2] = 0x01;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0001);
}

#[test]
fn the_displacement_of_20_bits_by_the_long_displacement_facility() {
    // LRV 1,X'010'(0,2) with R2 = X'3000' and bits 32-39 of 00, 01, FF:
    // with the facility they are the displacement's high part, signed
    // (SA22-7832-12, p. 5-11); without it they are ignored, as ESA/390
    // has them not assigned (SA22-7201-08, p. 5-5).
    let lrv = |dh: u8, long: bool| {
        exec(&rxy(0x1E, 1, 0, 2, 0x010, dh), |cpu, mem| {
            if !long {
                cpu.facilities.remove(facility(LONG));
            }
            mem.write(0x2010, &[0xA1, 0xA2, 0xA3, 0xA4]).unwrap();
            mem.write(0x3010, &[0x11, 0x22, 0x33, 0x44]).unwrap();
            mem.write(0x4010, &[0xB1, 0xB2, 0xB3, 0xB4]).unwrap();
            cpu.gpr[2] = 0x3000;
        })
    };
    for (dh, with, without) in [
        (0x00, 0x4433_2211, 0x4433_2211),
        (0x01, 0xB4B3_B2B1, 0x4433_2211),
        (0xFF, 0xA4A3_A2A1, 0x4433_2211),
    ] {
        let (cpu, _, step) = lrv(dh, true);
        assert_eq!((step, cpu.gpr[1]), (Step::Executed, with), "{dh:02X}");
        let (cpu, _, step) = lrv(dh, false);
        assert_eq!((step, cpu.gpr[1]), (Step::Executed, without), "{dh:02X}");
    }
    // A displacement that leads below zero wraps in 24 bits: beyond this
    // machine's storage, an addressing exception; without the facility
    // the operand at X'3010' is loaded.
    let (_, mem, step) = lrv(0x80, true);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!(mem.read_u32(140).unwrap(), 0x0006_0005);
    let (cpu, _, step) = lrv(0x80, false);
    assert_eq!((step, cpu.gpr[1]), (Step::Executed, 0x4433_2211));
    // The store, the arithmetic and the index go the same way.
    let (_, mem, step) = exec(&rxy(0x3E, 1, 3, 2, 0x010, 0xFF), |cpu, _| {
        cpu.gpr[1] = 0xDEAD_BEEF;
        cpu.gpr[2] = 0x3000;
        cpu.gpr[3] = 0x100;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(mem.read_u32(0x2110).unwrap(), 0xEFBE_ADDE);
    let (cpu, _, _) = exec(&rxy(0x98, 1, 0, 2, 0x010, 0x01), |cpu, mem| {
        mem.write(0x4010, &[0, 0, 0, 9]).unwrap();
        cpu.gpr[2] = 0x3000;
    });
    assert_eq!(cpu.gpr[1], 9);
}

#[test]
fn a_branch_and_a_register_they_alter_are_per_events() {
    // PER for successful branching (CR9 bit 0) in the EC mode: BRCL and
    // BRASL when they branch.
    let per = |text: [u8; 6], cr9: u32| {
        exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = cr9;
        })
    };
    for text in [ril(15, 0x4, 8), ril(14, 0x5, 8)] {
        let (_, mem, step) = per(text, 0x8000_0000);
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x8);
        assert_eq!(mem.read_u32(152).unwrap() & 0x00FF_FFFF, 0x1000);
        assert_eq!(mem.read_u32(44).unwrap(), 0x1010);
    }
    let (cpu, _, step) = per(ril(0, 0x4, 8), 0x8000_0000);
    assert_eq!((step, cpu.psw.address), (Step::Executed, 0x1006));
    // General-register alteration (CR9 bit 3) for the register that
    // LARL, BRASL, LRVR, EPSW and the arithmetic place a value in, by
    // the general rule of GA22-7000-10, p. 4-20.
    let altered = |text: Vec<u8>, register: u32| {
        let (_, mem, step) = exec(&text, |cpu, _| {
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x1000_0000 | 0x8000 >> register;
            cpu.gpr[5] = 1;
            cpu.gpr[7] = 1;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{text:02X?}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x1, "{text:02X?}");
    };
    altered(ril(1, 0x0, 8).to_vec(), 1);
    altered(ril(14, 0x5, 8).to_vec(), 14);
    altered(vec![0xB9, 0x1F, 0, 0x17], 1);
    altered(rre(0x8D, 1, 2).to_vec(), 1);
    altered(rre(0x8D, 1, 2).to_vec(), 2);
    altered(rre(ALCR, 1, 7).to_vec(), 1);
    altered(rre(SLBR, 1, 7).to_vec(), 1);
    altered(rre(MLR, 4, 7).to_vec(), 4);
    altered(rre(MLR, 4, 7).to_vec(), 5);
    altered(rre(DLR, 4, 7).to_vec(), 5);
    altered(vec![0xEB, 0x15, 0x00, 0x04, 0x00, 0x1D], 1);
    // STRV in the storage area: storage alteration (CR9 bit 2).
    let (_, mem, step) = exec(&rxy(0x3E, 1, 0, 9, 0, 0), |cpu, _| {
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        cpu.cr[10] = 0x3002;
        cpu.cr[11] = 0x3003;
        cpu.gpr[9] = 0x3000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
}

/// One of each of the eighteen.
fn all() -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = [0x1F, 0x8D, MLR, DLR, ALCR, SLBR]
        .iter()
        .map(|&op| rre(op, 4, 7).to_vec())
        .collect();
    for op in [0x1E, 0x1F, 0x3E, 0x3F, 0x96, 0x97, 0x98, 0x99] {
        all.push(rxy(op, 4, 0, 9, 0, 0).to_vec());
    }
    all.push(vec![0xEB, 0x45, 0x00, 0x04, 0x00, 0x1D]);
    for ext in [0x0, 0x4, 0x5] {
        all.push(ril(4, ext, 8).to_vec());
    }
    assert_eq!(all.len(), 18);
    all
}

#[test]
fn all_of_them_in_the_problem_state() {
    // None is privileged.
    for text in all() {
        let (_, _, step) = exec(&text, |cpu, mem| {
            mem.write(0x3000, &[0, 0, 0, 3]).unwrap();
            cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[5] = 8;
            cpu.gpr[7] = 3;
            cpu.gpr[9] = 0x3000;
        });
        assert_eq!(step, Step::Executed, "{text:02X?}");
    }
}

#[test]
fn without_the_facility_each_is_an_operation_exception() {
    for text in all() {
        // On an S/370 with the standard facilities, and with the
        // long-displacement facility alone.
        for long in [false, true] {
            let (cpu, mem, step) = exec(&text, |cpu, _| {
                cpu.facilities = S370_STANDARD_FACILITIES;
                if long {
                    cpu.facilities.insert(facility(LONG));
                }
                cpu.gpr[4] = 0x1234_5678;
                cpu.gpr[5] = 8;
                cpu.gpr[7] = 3;
                cpu.gpr[9] = 0x3000;
            });
            assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
            let length = text.len() as u32;
            assert_eq!(mem.read_u32(140).unwrap(), length << 16 | 0x0001);
            assert_eq!(mem.read_u32(44).unwrap(), 0x1000 + length);
            assert_eq!(cpu.gpr[4], 0x1234_5678);
            // The operator learns which facility has the instruction
            // (FE0213I).
            let noted = cpu.not_installed.expect("noted");
            assert_eq!((noted.facility.id, noted.address), (N3, 0x1000));
            assert_eq!(noted.text, text);
        }
    }
}

#[test]
fn the_operation_codes_beside_them_are_operation_exceptions() {
    // What X'B9', X'C0', X'E3' and X'EB' have besides is not in the
    // catalogue: an operation exception, and nothing for the operator.
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for op in [0x00, 0x1D, 0x8C, 0x8E, 0x9B, 0x9A, 0xFF] {
        texts.push(rre(op, 1, 2).to_vec());
    }
    // (X'C0x7', 9, B, D and F are the extended-immediate facility's.)
    for ext in [0x1, 0x2, 0x3, 0x6, 0x8, 0xA, 0xC, 0xE] {
        texts.push(ril(1, ext, 8).to_vec());
    }
    for op in [0x00, 0x1D, 0x3D, 0x40, 0x9A] {
        texts.push(rxy(op, 1, 0, 9, 0, 0).to_vec());
    }
    for op in [0x00, 0x1C, 0x1E, 0x1F] {
        texts.push(vec![0xEB, 0x12, 0x90, 0x00, 0x00, op]);
    }
    // The second byte of an instruction of X'E3' is no part of its
    // operation code: LRV's is found by the sixth alone.
    texts.push(vec![0xE3, 0x1E, 0x90, 0x00, 0x00, 0x00]);
    for text in texts {
        let (cpu, mem, step) = exec(&text, |cpu, _| cpu.gpr[9] = 0x3000);
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{text:02X?}");
        assert_eq!(
            mem.read_u32(140).unwrap(),
            (text.len() as u32) << 16 | 0x0001
        );
        assert!(cpu.not_installed.is_none(), "{text:02X?}");
    }
}
