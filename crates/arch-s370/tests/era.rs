//! Extended real addressing (D137): the 4K-byte page-table entry's bits
//! 13 and 14 as bits 6 and 7 of a 26-bit real address (GA22-7000-10, pp.
//! 3-26, 3-31), a translation-specification exception without the
//! facility (p. 6-27); prefixing on bits 1-19 of the real address (p.
//! 3-11); the storage keys above 16 MiB through the
//! storage-key-instruction extensions, ISK's 24-bit operand (pp. 10-9,
//! 10-45); two CPUs on one storage.

use ferrite_arch_s370::{Cpu, FacilitySet, Psw, Reset, RunState, Step};
use ferrite_isa::{S370_FACILITIES, S370_STANDARD_FACILITIES};
use ferrite_mem::MainStorage;

/// 48 MiB of storage with the tables of a 64K-segment, 4K-page space at
/// X'2000' (one segment) and X'3000': virtual pages 0-3 at the same real
/// addresses, page 4 at real X'2005000' (bit 13 on), page 6 at
/// X'1006000' (bit 14 on).
fn storage() -> MainStorage {
    let mem = MainStorage::new(48 << 20);
    mem.write(0x2000, &0xF000_3000u32.to_be_bytes()).unwrap();
    let ptes: [u16; 7] = [0x0000, 0x0010, 0x0020, 0x0030, 0x0054, 0x0058, 0x0062];
    for (i, p) in ptes.iter().enumerate() {
        mem.write(0x3000 + 2 * i as u64, &p.to_be_bytes()).unwrap();
    }
    mem
}

/// A CPU at `prefix` with the space of [`storage`], its program at
/// virtual X'1000' with DAT on and PSW key `key`; a program interruption
/// ends in a disabled wait (its new PSW in the prefix area).
fn cpu(mem: &MainStorage, prefix: u32, key: u8, facilities: FacilitySet) -> Cpu {
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities = facilities;
    cpu.prefix = prefix;
    cpu.cr[0] = 0x0080_0000;
    cpu.cr[1] = 0x0000_2000;
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x04, key << 4 | 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    // Program new PSW: EC mode, disabled wait at X'EEEE'.
    mem.write(
        u64::from(prefix) + 104,
        &[0x00, 0x0A, 0, 0, 0, 0, 0xEE, 0xEE],
    )
    .unwrap();
    // The wait at the end, at virtual (and real) X'1F00'.
    mem.write(0x1F00, &[0x00, 0x0A, 0, 0, 0, 0, 0xAA, 0xAA])
        .unwrap();
    cpu
}

/// Runs `cpu` to its wait; the program interruption code, if any.
fn run(cpu: &mut Cpu, mem: &MainStorage) -> u16 {
    for _ in 0..20 {
        match cpu.step(mem) {
            Step::Wait => {
                return if cpu.psw.address == 0xEEEE {
                    mem.read_u16(u64::from(cpu.prefix) + 142).unwrap()
                } else {
                    0
                };
            }
            Step::Unimplemented(w) => panic!("{w}"),
            _ => {}
        }
    }
    panic!("no wait")
}

fn without(id: &str) -> FacilitySet {
    let mut f = S370_STANDARD_FACILITIES;
    f.remove(S370_FACILITIES.iter().find(|x| x.id == id).unwrap().index);
    f
}

/// ST through page 4 lands at absolute X'2005000', also with the prefix
/// X'5000', whose bits 8-19 X'2005000' shares but not its bits 1-19.
/// Without the facility the entry is a translation-specification
/// exception and nothing is stored.
#[test]
fn a_store_above_16_mib() {
    for (facilities, code) in [
        (S370_STANDARD_FACILITIES, 0),
        (without("extended-real-addressing"), 0x0012),
    ] {
        let mem = storage();
        // ST 1,0(2); LPSW X'F00'(3).
        mem.write(0x1000, &[0x50, 0x10, 0x20, 0x00, 0x82, 0x00, 0x3F, 0x00])
            .unwrap();
        let mut c = cpu(&mem, 0x5000, 0, facilities);
        c.gpr[1] = 0xC1C2_C3C4;
        c.gpr[2] = 0x4000;
        c.gpr[3] = 0x1000;
        assert_eq!(run(&mut c, &mem), code);
        let stored = if code == 0 { 0xC1C2_C3C4 } else { 0 };
        assert_eq!(mem.read_u32(0x0200_5000).unwrap(), stored);
        assert_eq!(mem.read_u32(0x0000_5000).unwrap(), 0);
        assert_eq!(mem.read_u32(0).unwrap(), 0);
    }
}

/// LRA gives the 26-bit address, zeros on the left (pp. 3-3, 10-21);
/// without the facility, a translation-specification exception.
#[test]
fn lra_above_16_mib() {
    for (facilities, code, r4) in [
        (S370_STANDARD_FACILITIES, 0, 0x0100_6000),
        (without("extended-real-addressing"), 0x0012, 0xFFFF_FFFF),
    ] {
        let mem = storage();
        // LRA 4,0(2); LPSW X'F00'(3).
        mem.write(0x1000, &[0xB1, 0x40, 0x20, 0x00, 0x82, 0x00, 0x3F, 0x00])
            .unwrap();
        let mut c = cpu(&mem, 0, 0, facilities);
        c.gpr[2] = 0x6000;
        c.gpr[3] = 0x1000;
        c.gpr[4] = 0xFFFF_FFFF;
        assert_eq!(run(&mut c, &mem), code);
        assert_eq!(c.gpr[4], r4);
    }
}

/// CPU 1 sets the key of the block at X'2005000' with SSKE; CPU 0 sees it
/// with ISKE and is refused a store with another key through page 4. ISK
/// of the same register designates bits 8-20, real X'5000', which CPU 0's
/// prefix makes absolute 0.
#[test]
fn two_cpus_and_the_keys_above_16_mib() {
    let mem = storage();
    // CPU 1, at X'1800': SSKE 1,2; LPSW X'F00'(3).
    mem.write(0x1800, &[0xB2, 0x2B, 0x00, 0x12, 0x82, 0x00, 0x3F, 0x00])
        .unwrap();
    let mut c1 = cpu(&mem, 0x6000, 0, S370_STANDARD_FACILITIES);
    c1.psw.address = 0x1800;
    c1.gpr[1] = 0x50;
    c1.gpr[2] = 0x0200_5000;
    c1.gpr[3] = 0x1000;
    assert_eq!(run(&mut c1, &mem), 0);
    // CPU 0, key 3: ISKE 4,2; ISK 6,2; ST 1,0(5): protection.
    mem.write(
        0x1000,
        &[
            0xB2, 0x29, 0x00, 0x42, 0x09, 0x62, 0x50, 0x10, 0x50, 0x00, 0x82, 0x00, 0x3F, 0x00,
        ],
    )
    .unwrap();
    let mut c0 = cpu(&mem, 0x5000, 3, S370_STANDARD_FACILITIES);
    c0.gpr[1] = 0xC1C2_C3C4;
    c0.gpr[2] = 0x0200_5000;
    c0.gpr[3] = 0x1000;
    c0.gpr[5] = 0x4000;
    assert_eq!(run(&mut c0, &mem), 0x0004);
    assert_eq!(c0.gpr[4] & 0xFE, 0x50);
    assert_eq!(c0.gpr[6] & 0xF8, 0x00);
    assert_eq!(mem.read_u32(0x0200_5000).unwrap(), 0);
}
