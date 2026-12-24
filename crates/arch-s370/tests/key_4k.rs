//! The storage-key 4K-byte block (D189; GA22-7000-10, pp. 3-7, 6-25, 6-30
//! to 6-32, 10-8 to 10-11, 10-36 to 10-38, 10-45, D-5): one key for each 4K
//! block, which Ferrite keeps as the block's two 2K keys alike, and bit 7
//! of control register 0, the storage-key-exception control. ISK, SSK and
//! RRB are special-operation exceptions with the bit zero and act on the 4K
//! block's key with it one; ISKE, SSKE and RRBE do as before. Without the
//! facility the bit is ignored and the keys are of 2K blocks (D115).

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::{MainStorage, StorageKey};

/// CR0 bit 7, the storage-key-exception control.
const BIT_7: u32 = 0x0100_0000;
/// The program interruption codes.
const PRIVILEGED: u16 = 0x02;
const ADDRESSING: u16 = 0x05;
const SPECIFICATION: u16 = 0x06;
const SPECIAL: u16 = 0x13;

/// ISK 4,2; SSK 1,2; RRB 0(2).
const ISK: [u8; 2] = [0x09, 0x42];
const SSK: [u8; 2] = [0x08, 0x12];
const RRB: [u8; 4] = [0xB2, 0x13, 0x20, 0x00];
/// ISKE 4,2; SSKE 1,2; RRBE 0,2.
const ISKE: [u8; 4] = [0xB2, 0x29, 0x00, 0x42];
const SSKE: [u8; 4] = [0xB2, 0x2B, 0x00, 0x12];
const RRBE: [u8; 4] = [0xB2, 0x2A, 0x00, 0x02];

fn storage_key_4k() -> u8 {
    S370_FACILITIES
        .iter()
        .find(|f| f.id == "storage-key-4k-byte-block")
        .unwrap()
        .index
}

/// A CPU with 64K of storage, in the supervisor state with key 0, DAT
/// off and the EC mode; each instruction executed at X'1000' and followed
/// by LPSW X'F00', a disabled wait at X'AAAA'; a program interruption
/// ends in a disabled wait at X'EEEE'.
struct Machine {
    cpu: Cpu,
    mem: MainStorage,
    psw: [u8; 8],
    /// The condition code after the instruction.
    cc: u8,
}

impl Machine {
    fn new(single: bool, cr0: u32) -> Self {
        let mem = MainStorage::new(64 * 1024);
        mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0xEE, 0xEE])
            .unwrap();
        mem.write(0xF00, &[0x00, 0x0A, 0, 0, 0, 0, 0xAA, 0xAA])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.reset(Reset::InitialCpu);
        if single {
            cpu.facilities.insert(storage_key_4k());
        }
        cpu.cr[0] = cr0;
        cpu.state = RunState::Operating;
        Self {
            cpu,
            mem,
            psw: [0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00],
            cc: 0,
        }
    }

    /// Executes `insn`: the program interruption code, 0 for none. A
    /// program interruption must have taken the PSW past the instruction
    /// (suppression or completion).
    fn exec(&mut self, insn: &[u8]) -> u16 {
        let mut program = insn.to_vec();
        program.extend([0x82, 0x00, 0x0F, 0x00]);
        self.mem.write(0x1000, &program).unwrap();
        self.cpu.psw = Psw::from_bytes(self.psw);
        for i in 0..4 {
            let step = self.cpu.step(&self.mem);
            if i == 0 {
                self.cc = self.cpu.psw.cc;
            }
            match step {
                Step::Wait => {
                    if self.cpu.psw.address != 0xEEEE {
                        assert_eq!(self.cpu.psw.address, 0xAAAA);
                        return 0;
                    }
                    let old = self.mem.read_u32(44).unwrap() & 0x00FF_FFFF;
                    assert_eq!(old, 0x1000 + insn.len() as u32, "{insn:02X?}");
                    return self.mem.read_u16(142).unwrap();
                }
                Step::Unimplemented(w) => panic!("{w}"),
                _ => {}
            }
        }
        panic!("no wait")
    }

    /// The two 2K keys of the 4K block of `abs`.
    fn keys(&self, abs: u64) -> [u8; 2] {
        self.mem.keys_4k(abs).unwrap().map(StorageKey::to_byte)
    }

    fn set_keys(&self, abs: u64, keys: [u8; 2]) {
        self.mem
            .set_key(abs & !0xFFF, StorageKey::from_byte(keys[0]))
            .unwrap();
        self.mem
            .set_key(abs & !0xFFF | 0x800, StorageKey::from_byte(keys[1]))
            .unwrap();
    }
}

/// With the facility and bit 7 zero, as after every reset: ISK, SSK and
/// RRB are special-operation exceptions, suppressed, the keys and R4 as
/// they were; on either half of the block.
#[test]
fn with_bit_7_zero_isk_ssk_and_rrb_are_special_operations() {
    for at in [0x4000, 0x4800] {
        for insn in [&ISK[..], &SSK, &RRB] {
            let mut m = Machine::new(true, 0);
            m.set_keys(0x4000, [0x36, 0x52]);
            m.cpu.gpr[1] = 0x70;
            m.cpu.gpr[2] = at;
            m.cpu.gpr[4] = 0xAABB_CCDD;
            assert_eq!(m.exec(insn), SPECIAL, "{insn:02X?} {at:X}");
            assert_eq!(m.keys(0x4000), [0x36, 0x52]);
            assert_eq!(m.cpu.gpr[4], 0xAABB_CCDD);
        }
    }
    // A reset turns bit 7 off again.
    let mut m = Machine::new(true, BIT_7);
    m.cpu.reset(Reset::InitialCpu);
    m.cpu.state = RunState::Operating;
    m.cpu.gpr[2] = 0x4000;
    assert_eq!(m.exec(&ISK), SPECIAL);
}

/// The priority of the exceptions (pp. 6-30 to 6-32): the
/// privileged-operation exception (7.C.3) before the special-operation
/// exception (7.C.5), that before ISK's and SSK's specification exception
/// for R2 bits 28-31 (8.A), and that before the addressing exception of
/// the key's block (8.B).
#[test]
fn the_priority_of_the_exceptions() {
    let all = [&ISK[..], &SSK, &RRB];
    let code = |cr0: u32, problem: bool, r2: u32, insn: &[u8]| {
        let mut m = Machine::new(true, cr0);
        if problem {
            m.psw[1] |= 0x01;
        }
        m.cpu.gpr[2] = r2;
        m.exec(insn)
    };
    for insn in all {
        // The problem state, bit 7 zero or one.
        assert_eq!(code(0, true, 0x4000, insn), PRIVILEGED);
        assert_eq!(code(BIT_7, true, 0x4000, insn), PRIVILEGED);
        // Bit 7 zero: X'13' whatever the address.
        assert_eq!(code(0, false, 0x2_0000, insn), SPECIAL);
        assert_eq!(code(0, false, 0x2_0001, insn), SPECIAL);
        // Bit 7 one: the addressing exception, as without the facility.
        assert_eq!(code(BIT_7, false, 0x2_0000, insn), ADDRESSING);
    }
    for insn in [&ISK, &SSK] {
        assert_eq!(code(0, false, 0x4001, insn), SPECIAL);
        assert_eq!(code(BIT_7, false, 0x4001, insn), SPECIFICATION);
        assert_eq!(code(BIT_7, false, 0x2_0001, insn), SPECIFICATION);
    }
    // RRB has no specification exception (p. 10-37): bits 21-31 ignored.
    assert_eq!(code(BIT_7, false, 0x4801, &RRB), 0);
}

/// With bit 7 one ISK, SSK and RRB act on the key of the 4K block,
/// whichever half the address designates (bit 20 selects no other key).
#[test]
fn with_bit_7_one_they_act_on_the_4k_key() {
    let mut m = Machine::new(true, BIT_7);
    m.set_keys(0x4000, [0x36, 0x52]);
    // SSK on the second half sets both keys, the R and C bits included.
    m.cpu.gpr[1] = 0x51;
    m.cpu.gpr[2] = 0x4800;
    assert_eq!(m.exec(&SSK), 0);
    assert_eq!(m.keys(0x4000), [0x50, 0x50]);
    // A store by the CPU into the second half: ISK on the first gives its
    // R and C bits.
    m.cpu.gpr[2] = 0x4800;
    m.cpu.gpr[5] = 0xC1C2_C3C4;
    // ST 5,0(2)
    assert_eq!(m.exec(&[0x50, 0x50, 0x20, 0x00]), 0);
    assert_eq!(m.keys(0x4000), [0x50, 0x56]);
    m.cpu.gpr[2] = 0x4000;
    m.cpu.gpr[4] = 0xAABB_CCDD;
    assert_eq!(m.exec(&ISK), 0);
    assert_eq!(m.cpu.gpr[4], 0xAABB_CC56);
    // RRB on the first half: cc from the R and C bits of both, both R bits
    // reset, the C bits kept.
    assert_eq!(m.exec(&RRB), 0);
    assert_eq!(m.cc, 3);
    assert_eq!(m.keys(0x4000), [0x50, 0x52]);
    // A channel's fetch from the first half sets its R bit
    // (`MainStorage::mark`, as `ferrite-ccw` does); ISK on the second
    // gives it.
    m.mem.mark(0x4010, false).unwrap();
    m.cpu.gpr[2] = 0x4800;
    assert_eq!(m.exec(&ISK), 0);
    assert_eq!(m.cpu.gpr[4], 0xAABB_CC56);
    assert_eq!(m.exec(&RRB), 0);
    assert_eq!(m.cc, 3);
    assert_eq!(m.keys(0x4000), [0x50, 0x52]);
    assert_eq!(m.exec(&RRB), 0);
    assert_eq!(m.cc, 1);
    // The neighbouring blocks keep their keys.
    assert_eq!(m.keys(0x3000), [0, 0]);
    assert_eq!(m.keys(0x5000), [0, 0]);
    // ISK in the BC mode: the access-control and fetch-protection bits.
    m.psw = [0x00, 0x00, 0, 0, 0, 0, 0x10, 0x00];
    m.set_keys(0x4000, [0x5E, 0x5E]);
    assert_eq!(m.exec(&ISK), 0);
    assert_eq!(m.cpu.gpr[4], 0xAABB_CC58);
}

/// ISKE, SSKE and RRBE do as before, with bit 7 zero as well (p. 3-7):
/// they act on the 4K block.
#[test]
fn the_extensions_act_on_the_4k_block() {
    for (single, cr0) in [(true, 0), (true, BIT_7), (false, 0)] {
        let mut m = Machine::new(single, cr0);
        m.cpu.gpr[1] = 0x3A;
        m.cpu.gpr[2] = 0x4800;
        m.cpu.gpr[4] = 0xAABB_CCDD;
        assert_eq!(m.exec(&SSKE), 0);
        assert_eq!(m.keys(0x4000), [0x3A, 0x3A]);
        m.mem.mark(0x4800, true).unwrap();
        assert_eq!(m.exec(&ISKE), 0);
        assert_eq!(m.cpu.gpr[4], 0xAABB_CC3E);
        assert_eq!(m.exec(&RRBE), 0);
        assert_eq!(m.cc, 3);
        assert_eq!(m.keys(0x4000), [0x3A, 0x3A]);
        assert_eq!(m.exec(&RRBE), 0);
        assert_eq!(m.cc, 1);
    }
}

/// Without the facility bit 7 is ignored: ISK, SSK and RRB act on the key
/// of the 2K block (D115).
#[test]
fn without_the_facility_the_keys_are_of_2k_blocks() {
    for cr0 in [0, BIT_7] {
        let mut m = Machine::new(false, cr0);
        m.set_keys(0x4000, [0x36, 0x52]);
        m.cpu.gpr[1] = 0x70;
        m.cpu.gpr[2] = 0x4800;
        assert_eq!(m.exec(&SSK), 0);
        assert_eq!(m.keys(0x4000), [0x36, 0x70]);
        m.cpu.gpr[2] = 0x4000;
        assert_eq!(m.exec(&ISK), 0);
        assert_eq!(m.cpu.gpr[4] & 0xFF, 0x36);
        assert_eq!(m.exec(&RRB), 0);
        assert_eq!(m.cc, 3);
        assert_eq!(m.keys(0x4000), [0x32, 0x70]);
    }
}

/// TEST PROTECTION and, with DAT on, INSERT VIRTUAL STORAGE KEY find the
/// 4K block's key on either half.
#[test]
fn tprot_and_ivsk_on_either_half() {
    let mut m = Machine::new(true, BIT_7);
    m.cpu.gpr[1] = 0x58;
    m.cpu.gpr[2] = 0x4000;
    assert_eq!(m.exec(&SSK), 0);
    for at in [0x4000u32, 0x4800] {
        // TPROT 0(6),X'30'(0) with key 3: neither fetch nor store; with
        // key 5 both.
        for (key, cc) in [(0x30u8, 2), (0x50, 0)] {
            m.cpu.gpr[6] = at;
            assert_eq!(m.exec(&[0xE5, 0x01, 0x60, 0x00, 0x00, key]), 0);
            assert_eq!(m.cc, cc, "{at:X} {key:X}");
        }
    }
    // DAT on: 4K pages, 64K segments; the segment table at X'2000', the
    // page table at X'3000' mapping pages 0-15 to the same real addresses.
    m.mem.write(0x2000, &0xF000_3000u32.to_be_bytes()).unwrap();
    for p in 0..16u16 {
        m.mem
            .write(0x3000 + 2 * u64::from(p), &(p << 4).to_be_bytes())
            .unwrap();
    }
    m.cpu.cr[0] = BIT_7 | 0x0080_0000;
    m.cpu.cr[1] = 0x0000_2000;
    m.psw = [0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00];
    for at in [0x4000, 0x4FFF] {
        m.cpu.gpr[2] = at;
        m.cpu.gpr[4] = 0xAABB_CCDD;
        // IVSK 4,2
        assert_eq!(m.exec(&[0xB2, 0x23, 0x00, 0x42]), 0);
        assert_eq!(m.cpu.gpr[4], 0xAABB_CC58);
    }
}
