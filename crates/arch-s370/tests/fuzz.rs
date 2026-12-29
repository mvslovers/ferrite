//! Instruction fuzzing: random S/370 general, decimal, floating-point and
//! control instructions with random operands, PSWs and storage keys, executed on Ferrite and on the Hercules oracle, comparing the
//! architected state and all changed pages after each instruction.
//!
//! The instructions beyond S/370 that Hercules offers in S/370 mode have a
//! run of their own against an oracle with that option on, at
//! `FERRITE_ORACLE_X370_ADDR` (`tools/oracle/oracle-x370.cnf`).
//!
//! IPM and DXR, which Hercules has without the option, are also compared
//! against the oracle of the other cases, with a quarter of the cases;
//! the run beyond S/370 has half of them.
//!
//! Needs `FERRITE_ORACLE_ADDR`; `FERRITE_FUZZ_CASES` (default 3000) and
//! `FERRITE_FUZZ_SEED` control the run, `FERRITE_FUZZ_EXAMPLES` the number
//! of failures reported per mnemonic, and `FERRITE_FUZZ_ONLY=n` runs case n
//! alone with a dump of its operands. Without an oracle only a smoke run
//! on Ferrite is done (no panics, no unimplemented instructions).

use std::collections::BTreeMap;
use std::time::Duration;

use ferrite_arch_s370::{Cpu, ProgramException, Psw, Step};
use ferrite_isa::{S370_FACILITIES, S370_TABLES, disassemble};
use ferrite_mem::{MainStorage, PAGE, StorageKey};
use ferrite_oracle::{Arch, Client, CpuState, Recorded};

const MAIN_SIZE: u64 = 1024 * 1024;
const CODE: u64 = 0x1000;
const EX_TARGET: u64 = 0x2000;
const DATA: u32 = 0x8000;
const DATA_LEN: usize = 0x2000;
const WAIT_PROGRAM: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0xEE, 0xEE, 0xEE];
const WAIT_SVC: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0x5C, 0x5C, 0x5C];
/// The CPU identification of the oracle (`tools/oracle/oracle.cnf`).
const ORACLE_CPU_ID: u64 = 0xFD00_0001_0586_0000;

/// Opcodes of the general and decimal instructions implemented by Ferrite.
const OPCODES: &[u8] = &[
    0x04, 0x05, 0x06, 0x07, 0x0A, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
    0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
    0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
    0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x8B, 0x8C, 0x8D, 0x8E, 0x8F, 0x90,
    0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0xAF, 0xBA, 0xBB, 0xBD, 0xBE, 0xBF, 0xD1, 0xD2,
    0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xDC, 0xDD, 0xDE, 0xDF, 0xE8, 0xF0, 0xF1, 0xF2, 0xF3, 0xF8, 0xF9,
    0xFA, 0xFB, 0xFC, 0xFD, // floating point
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F,
    0x60, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F, 0x70, 0x78, 0x79, 0x7A, 0x7B, 0x7C,
    0x7D, 0x7E, 0x7F, // control
    0x08, 0x09, 0x80, 0x84, 0x85, 0xAC, 0xAD, 0xAE, 0xB2, 0xB6, 0xB7, 0xD9, 0xDA, 0xDB, 0x9C, 0x9D,
    0x9E, 0x9F, // I/O
];

/// Second bytes of the X'B2xx' control instructions implemented by
/// Ferrite.
const B2_IMPLEMENTED: &[u8] = &[
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0D, 0x10, 0x11, 0x12,
    0x13, 0x18, 0x19, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28,
];

/// Whether an X'B2xx' opcode must not be generated: an S/370 instruction
/// that Ferrite does not implement yet (clocks and timers, DAT, I/O, the
/// rest of DAS), or one that Hercules provides beyond S/370 (see
/// [`hercules_extra`]).
fn b2_excluded(x: u8) -> bool {
    // An instruction of the facilities beyond S/370 is not one of an
    // S/370: generated like any unassigned code, an operation exception
    // on both sides (MSR; IPM and DXR are Hercules' without the option).
    !B2_IMPLEMENTED.contains(&x)
        && (S370_TABLES
            .lookup(0xB2, x)
            .is_some_and(|i| !X370.contains(&i.facility.id))
            || hercules_extra(&[0xB2, x, 0, 0, 0, 0]))
}

/// The facilities of the instructions beyond S/370, installed for the
/// cases of [`generate_x370`].
const X370: &[&str] = &[
    "immediate-and-relative",
    "hercules-ipm-dxr",
    "n3-instructions",
    "long-displacement",
    "hercules-bsm-bassm",
    "hercules-cfc-upt",
    "hercules-cuse",
    "hercules-halfword-immediates",
    "extended-immediate",
    "general-instructions-extension",
    "execute-extensions",
    "distinct-operands",
    "load-store-on-condition-1",
    "interlocked-access-1",
    "compare-and-swap-and-store",
    "string-instruction",
    "compare-and-move-extended",
    "checksum",
    "extended-translation-1",
    "extended-translation-2",
    "etf2-enhancement",
    "extended-translation-3",
    "parsing-enhancement",
    "square-root",
    "basic-floating-point-extensions",
    "fps-sign-handling",
    "hfp-multiply-add-subtract",
    "hfp-unnormalized-extensions",
    "hfp-extensions",
    "binary-floating-point",
    "ieee-exception-simulation",
    "floating-point-extension",
    "message-security-assist",
    "msa-dea",
    "msa-extension-1",
    "msa-extension-2",
    "msa-extension-3",
    "msa-extension-4",
    "msa-extension-5",
    "msa-extension-7",
    "compression",
];

/// The AFP-register-control bit, bit 13 of control register 0
/// (SA22-7201-08, p. 9-3).
const CR0_AFP: u32 = 0x0004_0000;

/// The additional floating-point registers, in the order of
/// `Cpu::afp`.
const AFP_REGISTERS: [u8; 12] = [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Where a case with additional floating-point registers
/// ([`Case::afp`]) has what loads them on the oracle and stores them
/// again, whose state shows S/370's four registers only: twelve LD at
/// the area's begin, twelve STD at X'40', the numbers at X'100' and
/// what is stored at X'200'. The floating-point-control register goes
/// the same way ([`Case::fpc`]): LFPC behind the loads with its word at
/// X'160', and STFPC behind the stores to X'260'. General register 1 is
/// the base of both.
const AFP_AREA: u64 = 0x5000;

/// The instructions of each of [`AFP_AREA`]'s two programs.
const AFP_STEPS: u64 = 13;

/// The loads and the stores of [`AFP_AREA`].
fn afp_code() -> Vec<u8> {
    let mut code = vec![0u8; 0x40];
    for (i, r) in AFP_REGISTERS.iter().enumerate() {
        // LD r,8i(,1) and STD r,X'100'+8i(,1)
        code[4 * i..4 * i + 4].copy_from_slice(&[0x68, r << 4, 0x10, 8 * i as u8]);
        code.extend_from_slice(&[0x60, r << 4, 0x11, 8 * i as u8]);
    }
    // LFPC X'60'(1) and STFPC X'160'(1)
    code[0x30..0x34].copy_from_slice(&[0xB2, 0x9D, 0x10, 0x60]);
    code.extend_from_slice(&[0xB2, 0x9C, 0x11, 0x60]);
    code
}

/// IPM and DXR alone, for the cases of [`generate_ipm_dxr`]: Hercules has
/// the two without its option.
const IPM_DXR: &[&str] = &["hercules-ipm-dxr"];

/// An instruction of [`X370`] without a storage operand: all but MS and
/// those of X'E3'.
fn x370_without_storage(t: &[u8; 6]) -> bool {
    matches!(t[0], 0x84 | 0x85 | 0xA5 | 0xA7 | 0xB9 | 0xC0 | 0xC2)
        || t[0] == 0xB2 && matches!(t[1], 0x22 | 0x2D | 0x52)
        || (t[0], t[5]) == (0xEB, 0x1D)
}

/// Hercules provides instructions in S/370 mode that GA22-7000-10 does not
/// assign: IPM and DXR from 370-XA, and assists (X'B242', X'B2F0',
/// X'E502'-X'E50D'). Ferrite recognises an operation exception. IUCV
/// (X'B2F0') and X'E50A' (Hercules' MVCRL) stay operation exceptions by
/// D138, where Hercules differs (H132, H133).
fn hercules_extra(t: &[u8; 6]) -> bool {
    matches!(
        (t[0], t[1]),
        (0xB2, 0x22 | 0x2D | 0x42 | 0xF0) | (0xE5, 0x02..=0x0D)
    )
}

/// Data blocks of 2K whose storage keys are randomized.
const KEY_BLOCKS: usize = DATA_LEN / 2048;

/// Floating-point instructions.
fn is_float(op: u8) -> bool {
    matches!(op, 0x20..=0x3F | 0x60..=0x7F)
}

/// Whether the R1 and the R2 field of a floating-point instruction
/// designate an extended operand (register 0 or 4).
fn extended_fields(op: u8) -> (bool, bool) {
    match op {
        0x26 | 0x36 | 0x37 => (true, true),
        0x27 | 0x67 => (true, false),
        0x25 => (false, true),
        _ => (false, false),
    }
}

/// A long floating-point number with characteristics and fractions near
/// the interesting limits; its leftmost word is a short number.
fn hfp_value(rng: &mut Rng) -> u64 {
    const FRACTION: u64 = 0x00FF_FFFF_FFFF_FFFF;
    let sign = rng.below(2) << 63;
    let characteristic = match rng.below(8) {
        0 => rng.below(3),
        1 => 125 + rng.below(3),
        2 => 0x40 + rng.below(3),
        _ => rng.below(128),
    };
    let fraction = match rng.below(8) {
        0 => 0,
        // Unnormalized
        1 => (rng.next() & FRACTION) >> (4 * (1 + rng.below(13))),
        2 => FRACTION,
        3 => 0x0010_0000_0000_0000 | (rng.next() & 0xF),
        _ => (rng.next() & FRACTION) | 0x0010_0000_0000_0000,
    };
    sign | characteristic << 56 | fraction
}

/// Opcodes of the decimal instructions with two packed operands.
const DECIMAL_ARITHMETIC: std::ops::RangeInclusive<u8> = 0xF8..=0xFD;

/// MOVE LONG and COMPARE LOGICAL LONG.
fn is_long(op: u8) -> bool {
    matches!(op, 0x0E | 0x0F)
}

/// EDIT and EDIT AND MARK.
fn is_edit(op: u8) -> bool {
    matches!(op, 0xDE | 0xDF)
}

/// splitmix64
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
}

/// One generated test case.
#[derive(Clone)]
struct Case {
    insn: [u8; 6],
    ex_target: [u8; 6],
    gpr: [u32; 16],
    /// Monitor masks for MONITOR CALL.
    cr8: u32,
    /// Floating-point registers 0, 2, 4 and 6.
    fpr: [u64; 4],
    /// CR0 and CR3.
    cr0: u32,
    cr3: u32,
    /// Storage keys of the 2K blocks of the data area.
    keys: [u8; KEY_BLOCKS],
    /// Translation tables, if the case runs with DAT on.
    dat: Option<DatSetup>,
    /// Clock comparator; the oracle keeps bits 0-55.
    clock_comparator: u64,
    /// PER controls: CR9, CR10 and CR11.
    per: [u32; 3],
    data: Vec<u8>,
    psw: [u8; 8],
    /// Facilities installed on Ferrite besides the standard ones, by id
    /// ([`X370`], or none).
    facilities: &'static [&'static str],
    /// The additional floating-point registers 1, 3, 5, 7 and 8 to 15
    /// before the case, loaded on the oracle by instructions and
    /// compared after it by their stores ([`AFP_AREA`]). Without them
    /// the registers are zero on both, as a reset with clear leaves
    /// them, and what the case does to them is not compared.
    afp: Option<[u64; 12]>,
    /// The floating-point-control register before the case, of a case
    /// with [`Case::afp`]: loaded and compared as those registers are.
    fpc: u32,
}

fn interesting_value(rng: &mut Rng) -> u32 {
    const SPECIAL: [u32; 10] = [
        0,
        1,
        2,
        0xFFFF_FFFF,
        0x7FFF_FFFF,
        0x8000_0000,
        0x0000_FFFF,
        0xFFFF_0000,
        31,
        63,
    ];
    match rng.below(4) {
        0 => SPECIAL[rng.below(SPECIAL.len() as u64) as usize],
        1 => rng.below(256) as u32,
        _ => rng.next() as u32,
    }
}

fn random_instruction(rng: &mut Rng, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    insn[0] = OPCODES[rng.below(OPCODES.len() as u64) as usize];
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    // Base and index fields mostly designate registers that point into the
    // data area, displacements stay small.
    let len = ferrite_isa::length(insn[0]);
    if len >= 4 {
        if rng.below(4) != 0 {
            insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
            insn[3] = rng.byte();
        }
        if matches!(insn[0], 0x40..=0x5F) && rng.below(3) != 0 {
            insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
        }
    }
    if len == 6 && rng.below(4) != 0 {
        insn[4] = (reg(rng) << 4) | (rng.byte() & 0x01);
        insn[5] = rng.byte();
    }
    insn
}

fn generate(rng: &mut Rng) -> Case {
    let mut gpr = [0u32; 16];
    for g in gpr.iter_mut() {
        *g = interesting_value(rng);
    }
    // Registers 10-13 point into the data area.
    let base_regs = [10u8, 11, 12, 13];
    for &r in &base_regs {
        gpr[r as usize] = DATA + rng.below(DATA_LEN as u64 / 2) as u32;
    }
    let insn = random_instruction(rng, &base_regs);
    let mut ex_target = random_instruction(rng, &base_regs);
    // EX of EX is covered rarely enough by chance; MVCL and CLCL as EX
    // targets would run with random operand registers.
    if ex_target[0] == 0x44 || is_long(ex_target[0]) {
        ex_target[0] = 0x18;
    }
    // EX: point the second operand at the target area (X'2000' in R9).
    let mut insn = insn;
    if insn[0] == 0x44 && rng.below(4) != 0 {
        insn[1] &= 0xF0;
        insn[2] = 0x90;
        insn[3] = 0x00;
        gpr[9] = EX_TARGET as u32;
    }
    let mut data = vec![0u8; DATA_LEN];
    for b in data.iter_mut() {
        *b = match rng.below(4) {
            0 => rng.below(10) as u8 * 0x11,        // decimal-looking digits
            1 => 0x0C | (rng.below(10) as u8) << 4, // packed sign byte
            _ => rng.byte(),
        };
    }
    if is_long(insn[0]) {
        long_operands(rng, &mut insn, &mut gpr);
    }
    // MC: mostly a valid monitor class.
    if insn[0] == 0xAF && rng.below(8) != 0 {
        insn[1] &= 0x0F;
    }
    decimal_operands(rng, &mut insn, &gpr, &mut data);
    let mut fpr = [0u64; 4];
    for f in fpr.iter_mut() {
        *f = hfp_value(rng);
    }
    float_operands(rng, &mut insn, &gpr, &mut data);
    let cr8 = if rng.below(2) == 0 {
        rng.next() as u32 & 0xFFFF
    } else {
        0
    };
    if insn[0] == 0xB2 && (rng.below(8) != 0 || b2_excluded(insn[1])) {
        insn[1] = B2_IMPLEMENTED[rng.below(B2_IMPLEMENTED.len() as u64) as usize];
    }
    // CR0: SSM suppression, low-address protection, extraction authority
    // and secondary-space control; no external-interruption subclasses.
    let cr0 = if rng.below(2) == 0 {
        rng.next() as u32 & 0x5C00_0000
    } else {
        0
    };
    let cr3 = if rng.below(2) == 0 {
        rng.next() as u32
    } else {
        0
    };
    let mut keys = [0u8; KEY_BLOCKS];
    if rng.below(2) == 0 {
        for k in keys.iter_mut() {
            *k = rng.byte() & 0xFE;
        }
    }
    // Mostly a BC-mode PSW in the supervisor state with key 0; sometimes
    // EC mode, the problem state or another key.
    let (cc, program_mask) = (rng.byte() & 0x3, rng.byte() & 0xF);
    let key = if rng.below(8) == 0 {
        rng.byte() & 0xF0
    } else {
        0
    };
    let problem = u8::from(rng.below(4) == 0);
    let dat = (rng.below(3) == 0).then(|| dat_setup(rng));
    let psw = if let Some(d) = &dat {
        // EC mode with DAT on; the secondary-space mode only when both
        // spaces are the same, since instructions may then be fetched from
        // either.
        let secondary = if d.cr7 == d.cr1 && rng.below(4) == 0 {
            0x80
        } else {
            0
        };
        [
            0x04,
            key | 0x08 | problem,
            secondary | (cc << 4) | program_mask,
            0x00,
            0x00,
            0x00,
            0x10,
            0x00,
        ]
    } else if rng.below(4) == 0 {
        [
            0x00,
            key | 0x08 | problem,
            (cc << 4) | program_mask,
            0x00,
            0x00,
            0x00,
            0x10,
            0x00,
        ]
    } else {
        [
            0x00,
            key | problem,
            0x00,
            0x00,
            (cc << 4) | program_mask,
            0x00,
            0x10,
            0x00,
        ]
    };
    // SIGP: mostly an assigned order to this CPU.
    if insn[0] == 0xAE && rng.below(2) == 0 {
        gpr[usize::from(insn[1] & 0xF)] &= 0xFFFF_0000;
        insn[2] = 0x00;
        insn[3] = 1 + rng.below(12) as u8;
    }
    // PER: in the EC mode, half of the cases with the PER mask and random
    // controls; the storage area covers the instruction, the EX target,
    // data, wraps around, or is random.
    let mut psw = psw;
    let per = if psw[1] & 0x08 != 0 && rng.below(2) == 0 {
        psw[0] |= 0x40;
        let cr9 = (u32::from(rng.byte() & 0xF) << 28)
            | if rng.below(2) == 0 {
                0xFFFF
            } else {
                rng.next() as u32 & 0xFFFF
            };
        let data = DATA + rng.below(DATA_LEN as u64) as u32;
        let (start, end) = match rng.below(6) {
            0 => (CODE as u32, CODE as u32 + rng.below(8) as u32),
            1 => (EX_TARGET as u32, EX_TARGET as u32),
            2 => (data, data + rng.below(64) as u32),
            3 => (0x00FF_F000, CODE as u32 + 1),
            4 => (0, 0x00FF_FFFF),
            _ => (rng.next() as u32 & 0xFF_FFFF, rng.next() as u32 & 0xFF_FFFF),
        };
        [cr9, start, end]
    } else {
        [0; 3]
    };
    let clock_comparator = rng.next() & !0xFF;
    Case {
        insn,
        ex_target,
        gpr,
        cr8,
        fpr,
        cr0,
        cr3,
        keys,
        dat,
        clock_comparator,
        per,
        data,
        psw,
        facilities: &[],
        afp: None,
        fpc: 0,
    }
}

/// One of the twenty instructions beyond S/370, with immediates near
/// the limits; of X'A7' sometimes an extension and of X'01' sometimes
/// a second byte that is not assigned.
fn x370_instruction(rng: &mut Rng, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    let i2: u16 = match rng.below(6) {
        0 => [0, 1, 2, 0xFFFF, 0xFFFE, 0x7FFF, 0x8000, 0x8001][rng.below(8) as usize],
        1 => rng.below(256) as u16,
        2 => (rng.below(256) as u16).wrapping_neg(),
        _ => rng.next() as u16,
    };
    match rng.below(20) {
        0..=8 => {
            const EXTENSIONS: [u8; 9] = [0x0, 0x1, 0x4, 0x5, 0x6, 0x8, 0xA, 0xC, 0xE];
            insn[0] = 0xA7;
            if rng.below(16) != 0 {
                insn[1] = (insn[1] & 0xF0) | EXTENSIONS[rng.below(9) as usize];
            }
            insn[2..4].copy_from_slice(&i2.to_be_bytes());
        }
        9 | 10 => {
            insn[0] = 0x84 + rng.below(2) as u8;
            insn[2..4].copy_from_slice(&i2.to_be_bytes());
        }
        // MS: mostly an operand in the data area.
        11 | 12 => {
            insn[0] = 0x71;
            if rng.below(4) != 0 {
                insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
                insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
                insn[3] = rng.byte();
            }
        }
        13 => insn[..2].copy_from_slice(&[0xB2, 0x52]),
        14 => insn[..2].copy_from_slice(&[0xB2, 0x22]),
        // TAM, SAM24, SAM31, and sometimes another code of X'01'.
        16 => {
            insn[0] = 0x01;
            if rng.below(8) != 0 {
                insn[1] = 0x0B + rng.below(3) as u8;
            } else if insn[1] == 0x02 {
                // UPDATE TREE, which stores where its registers point,
                // has its generator ([`generate_x370_interruptible`]).
                insn[1] = 0x0E;
            }
        }
        // BSM and BASSM with any registers.
        17 | 18 => insn[0] = 0x0B,
        19 => insn[0] = 0x0C,
        // DXR: mostly the register pairs 0 and 4.
        _ => {
            insn[..2].copy_from_slice(&[0xB2, 0x2D]);
            if rng.below(8) != 0 {
                insn[3] &= 0x44;
            }
        }
    }
    insn
}

/// One of the eighteen N3 instructions: those of X'B9' with any
/// registers (MLR and DLR mostly with an even R1, EPSW half the time
/// without a second operand); those of X'E3' mostly with an operand in
/// the data area, and one in four with bits 32-39 not zero, the high
/// part of the displacement; RLL; and the relative ones of X'C0' with
/// offsets of every size.
fn n3_instruction(rng: &mut Rng, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    match rng.below(18) {
        k @ 0..=5 => {
            const CODES: [u8; 6] = [0x1F, 0x8D, 0x96, 0x97, 0x98, 0x99];
            insn[..2].copy_from_slice(&[0xB9, CODES[k as usize]]);
            if matches!(insn[1], 0x96 | 0x97) && rng.below(8) != 0 {
                insn[3] &= 0xEF;
            }
            if insn[1] == 0x8D && rng.below(2) == 0 {
                insn[3] &= 0xF0;
            }
        }
        k @ 6..=13 => {
            const CODES: [u8; 8] = [0x1E, 0x1F, 0x3E, 0x3F, 0x96, 0x97, 0x98, 0x99];
            insn[0] = 0xE3;
            insn[5] = CODES[k as usize - 6];
            if matches!(insn[5], 0x96 | 0x97) && rng.below(8) != 0 {
                insn[1] &= 0xEF;
            }
            if rng.below(4) != 0 {
                insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
                insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
            }
            insn[4] = match rng.below(8) {
                0 => 0x01,
                1 => 0xFF,
                2 => rng.byte(),
                _ => 0,
            };
        }
        14 => {
            insn[0] = 0xEB;
            insn[5] = 0x1D;
        }
        k => {
            insn[0] = 0xC0;
            insn[1] = (insn[1] & 0xF0) | [0x0, 0x4, 0x5][k as usize - 15];
            let i2: u32 = match rng.below(4) {
                0 => rng.below(0x1000) as u32,
                1 => (rng.below(0x1000) as u32).wrapping_neg(),
                _ => rng.next() as u32,
            };
            insn[2..6].copy_from_slice(&i2.to_be_bytes());
        }
    }
    insn
}

/// The second bytes of the operation codes X'E3xx' of the nineteen
/// instructions of the long-displacement facility that Hercules has in
/// S/370 mode: LY, STY, AY, SY, ALY, SLY, CY, CLY, NY, OY, XY, MSY, LHY,
/// AHY, SHY, CHY, CVBY, CVDY and LB.
const LONG_DISPLACEMENT: [u8; 19] = [
    0x58, 0x50, 0x5A, 0x5B, 0x5E, 0x5F, 0x59, 0x55, 0x54, 0x56, 0x57, 0x51, 0x78, 0x7A, 0x7B, 0x79,
    0x06, 0x26, 0x76,
];

/// The last four bits of the operation codes X'A5x' of the eight
/// halfword immediates: IILH, IILL, NILH, NILL, OILH, OILL, LLILH and
/// LLILL.
const HALFWORD_IMMEDIATES: [u8; 8] = [0x2, 0x3, 0x6, 0x7, 0xA, 0xB, 0xE, 0xF];

/// One of 27 instructions beyond S/370: a halfword immediate of X'A5',
/// often with zeros or ones, or an instruction of the
/// long-displacement facility with a storage operand in the data area
/// of `case`, with the displacement's high part mostly zero, sometimes
/// one, all ones or any; CVBY mostly with a packed number at its
/// operand.
fn z_instruction(rng: &mut Rng, case: &mut Case, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    if rng.below(4) == 0 {
        insn[0] = 0xA5;
        insn[1] = (insn[1] & 0xF0) | HALFWORD_IMMEDIATES[rng.below(8) as usize];
        match rng.below(4) {
            0 => insn[2..4].copy_from_slice(&[0, 0]),
            1 => insn[2..4].copy_from_slice(&[0xFF, 0xFF]),
            _ => {}
        }
        return insn;
    }
    insn[0] = 0xE3;
    insn[5] = LONG_DISPLACEMENT[rng.below(19) as usize];
    if rng.below(4) != 0 {
        insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
        insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
    }
    insn[4] = match rng.below(8) {
        0 => 0x01,
        1 => 0xFF,
        2 => rng.byte(),
        _ => 0,
    };
    if insn[5] == 0x06 && rng.below(4) != 0 {
        let (address, _) = operand_windows(&insn, &case.gpr)[0];
        // Mostly a number that fits a register, sometimes more digits.
        let digits = if rng.below(4) == 0 { 15 } else { 9 };
        let number = packed_digits(rng, 8, digits);
        place(&mut case.data, address, &number);
    }
    insn
}

/// A case of [`generate`] with one of [`z_instruction`]'s 27
/// instructions in the place of its instruction, one in eight by
/// EXECUTE, and with the facilities beyond S/370 installed. EXECUTE ORs
/// a byte of R1 into the target's second byte: for X'A5' that may make
/// another of the eight, or a code that is none, on both machines.
fn generate_x370_z(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = z_instruction(rng, &mut case, &[10, 11, 12, 13]);
    if rng.below(8) == 0 {
        let r1 = rng.below(16) as u8;
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// One of the seventeen instructions of the extended-immediate
/// facility. An immediate operand of 32 bits is any, zero, all ones,
/// the sign alone, or made from what R1 holds, so that sums and
/// differences of zero, equal comparands and results without a bit come
/// often; a storage operand is in the data area of `case`, with the
/// displacement's high part mostly zero.
fn extimm_instruction(rng: &mut Rng, case: &Case, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    match rng.below(17) {
        n @ 0..=9 => {
            const RIL: [(u8, u8); 10] = [
                (0xC2, 0x9),
                (0xC2, 0xB),
                (0xC2, 0x5),
                (0xC2, 0xD),
                (0xC2, 0xF),
                (0xC0, 0x9),
                (0xC0, 0xB),
                (0xC0, 0xD),
                (0xC0, 0x7),
                (0xC0, 0xF),
            ];
            let (first, ext) = RIL[n as usize];
            insn[0] = first;
            insn[1] = (insn[1] & 0xF0) | ext;
            let own = case.gpr[usize::from(insn[1] >> 4)];
            let i2 = match rng.below(8) {
                0 => Some(0),
                1 => Some(0xFFFF_FFFF),
                2 => Some(0x8000_0000),
                3 => Some(own),
                4 => Some(own.wrapping_neg()),
                5 => Some(!own),
                _ => None,
            };
            if let Some(i2) = i2 {
                insn[2..6].copy_from_slice(&i2.to_be_bytes());
            }
        }
        n @ 10..=13 => {
            insn[0] = 0xB9;
            insn[1] = [0x26, 0x27, 0x94, 0x95][n as usize - 10];
        }
        n => {
            insn[0] = 0xE3;
            insn[5] = [0x12, 0x94, 0x95][n as usize - 14];
            if rng.below(4) != 0 {
                insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
                insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
            }
            insn[4] = match rng.below(8) {
                0 => 0x01,
                1 => 0xFF,
                2 => rng.byte(),
                _ => 0,
            };
        }
    }
    insn
}

/// A case of [`generate`] with one of the seventeen instructions of the
/// extended-immediate facility in the place of its instruction, one in
/// eight by EXECUTE, and with the facilities beyond S/370 installed.
/// EXECUTE ORs a byte of R1 into the target's second byte: for X'C2' and
/// X'C0' that may make another of the ten, or a code that is none on
/// both machines; not for X'B9', where it would make another operation
/// code, among them ones of Hercules' option that Ferrite does not have
/// yet.
fn generate_x370_extimm(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = extimm_instruction(rng, &case, &[10, 11, 12, 13]);
    if rng.below(8) == 0 {
        let r1 = if insn[0] == 0xB9 {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// The second bytes of the operation codes X'B9xx' of the seven
/// instructions of the distinct-operands facility with three registers:
/// ARK, SRK, ALRK, SLRK, NRK, ORK and XRK.
const DISTINCT_RRF: [u8; 7] = [0xF8, 0xF9, 0xFA, 0xFB, 0xF4, 0xF6, 0xF7];

/// One of the thirteen instructions of the distinct-operands facility.
/// The registers are any, also one for two or all three operands. So
/// that sums and differences of zero, carries, borrows and overflows
/// come often, the third operand's register sometimes gets a value made
/// from the second operand's, and the immediate operand of 16 bits is
/// often zero, all ones, the sign alone or made from what R3 holds. A
/// shift has mostly up to 70 positions, with and without a base
/// register, and now and then something in the displacement's high
/// part.
fn distinct_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    match rng.below(13) {
        n @ 0..=6 => {
            insn[0] = 0xB9;
            insn[1] = DISTINCT_RRF[n as usize];
            let (r2, r3) = (usize::from(insn[3] & 0xF), usize::from(insn[2] >> 4));
            let second = case.gpr[r2];
            match rng.below(8) {
                0 => case.gpr[r3] = second,
                1 => case.gpr[r3] = second.wrapping_neg(),
                2 => case.gpr[r3] = !second,
                _ => {}
            }
        }
        n @ 7..=8 => {
            insn[0] = 0xEC;
            insn[5] = [0xD8, 0xDA][n as usize - 7];
            let third = case.gpr[usize::from(insn[1] & 0xF)];
            let i2 = match rng.below(8) {
                0 => Some(0),
                1 => Some(0xFFFF),
                2 => Some(0x8000),
                3 => Some(0x7FFF),
                4 => Some(third.wrapping_neg() as u16),
                _ => None,
            };
            if let Some(i2) = i2 {
                insn[2..4].copy_from_slice(&i2.to_be_bytes());
            }
        }
        n => {
            insn[0] = 0xEB;
            insn[5] = [0xDC, 0xDD, 0xDE, 0xDF][n as usize - 9];
            if rng.below(4) != 0 {
                let positions = rng.below(71) as u16;
                let base = if rng.below(4) == 0 { insn[2] & 0xF0 } else { 0 };
                insn[2] = base | (positions >> 8) as u8;
                insn[3] = positions as u8;
            }
            insn[4] = match rng.below(8) {
                0 => 0x01,
                1 => 0xFF,
                2 => rng.byte(),
                _ => 0,
            };
        }
    }
    insn
}

/// A case of [`generate`] with one of the thirteen instructions of the
/// distinct-operands facility in the place of its instruction, one in
/// eight by EXECUTE, and with the facilities beyond S/370 installed.
/// EXECUTE ORs a byte of R1 into the target's second byte: for X'EC'
/// and X'EB' those are other registers; not for X'B9', where it would
/// make another operation code.
fn generate_x370_distinct(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = distinct_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        let r1 = if insn[0] == 0xB9 {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// One of the three instructions of the load/store-on-condition
/// facility 1: LOCR, LOC or STOC with any mask, so that the condition
/// is met in about half of the cases. A storage operand is mostly in
/// the data area of the case, with the displacement's high part
/// mostly zero.
fn onc_instruction(rng: &mut Rng, base_regs: &[u8]) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    match rng.below(3) {
        0 => {
            insn[0] = 0xB9;
            insn[1] = 0xF2;
        }
        n => {
            insn[0] = 0xEB;
            insn[5] = [0xF2, 0xF3][n as usize - 1];
            if rng.below(4) != 0 {
                insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
            }
            insn[4] = match rng.below(8) {
                0 => 0x01,
                1 => 0xFF,
                2 => rng.byte(),
                _ => 0,
            };
        }
    }
    insn
}

/// A case of [`generate`] with one of the three instructions of the
/// load/store-on-condition facility 1 in the place of its instruction,
/// one in eight by EXECUTE, and with the facilities beyond S/370
/// installed. EXECUTE ORs a byte of R1 into the target's second byte:
/// for LOC and STOC that is another R1 and another mask; not for LOCR,
/// where it would make another operation code.
fn generate_x370_onc(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = onc_instruction(rng, &[10, 11, 12, 13]);
    if rng.below(8) == 0 {
        let r1 = if insn[0] == 0xB9 {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// The last bytes of the operation codes X'EBxx' of LAN, LAO, LAX, LAA
/// and LAAL of the interlocked-access facility 1.
const LOAD_AND_UPDATE: [u8; 5] = [0xF4, 0xF6, 0xF7, 0xF8, 0xFA];

/// A case of [`generate`] with one of the six instructions of the
/// interlocked-access facility 1 in the place of its instruction, one in
/// eight by EXECUTE, and with the facilities beyond S/370 installed:
/// LAA, LAAL, LAN, LAX, LAO or, one in six, LPD. A storage operand is
/// mostly in the data area of the case and, seven in eight, on a word
/// boundary; half of them have a value at the limits or what R3 holds.
/// EXECUTE ORs a byte of R1 into the target's second byte: R1 and R3 of
/// the five, and of LPD R3 and the bits beside it, which are part of its
/// operation code: there R1 has X'0' or X'4'.
fn generate_x370_interlocked(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let regs = [10u8, 11, 12, 13];
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let lpd = rng.below(6) == 0;
    let by_execute = rng.below(8) == 0;
    // R1 of EXECUTE: none of the bases.
    let r1 = if by_execute { rng.below(9) as usize } else { 0 };
    if lpd && r1 != 0 {
        case.gpr[r1] = (case.gpr[r1] & !0xF) | (4 * rng.below(2) as u32);
        if rng.below(4) != 0 {
            case.gpr[r1] &= !0x10;
        }
    }
    let based = |rng: &mut Rng| (regs[rng.below(4) as usize] << 4) | (rng.byte() & 0x01);
    if lpd {
        insn[0] = 0xC8;
        insn[1] = (insn[1] & 0xF0) | 0x4;
        if rng.below(8) != 0 {
            insn[1] &= 0xEF;
        }
        for at in [2, 4] {
            if rng.below(4) != 0 {
                insn[at] = based(rng);
            }
        }
    } else {
        insn[0] = 0xEB;
        insn[5] = LOAD_AND_UPDATE[rng.below(5) as usize];
        if rng.below(4) != 0 {
            insn[2] = based(rng);
        }
        insn[4] = match rng.below(8) {
            0 => 0x01,
            1 => 0xFF,
            2 => rng.byte(),
            _ => 0,
        };
    }
    // The operands' displacements end at byte 3 and, for LPD, at byte 5.
    let r3 = usize::from(insn[1] & 0xF);
    for (k, at) in [3usize, 5]
        .into_iter()
        .enumerate()
        .take(1 + usize::from(lpd))
    {
        if rng.below(8) != 0 {
            let (address, _) = operand_windows(&insn, &case.gpr)[k];
            insn[at] = insn[at].wrapping_sub(address as u8 & 3);
        }
        if rng.below(2) == 0 {
            let (address, _) = operand_windows(&insn, &case.gpr)[k];
            let value = match rng.below(4) {
                0 => case.gpr[r3],
                1 => !case.gpr[r3],
                _ => interesting_value(rng),
            };
            place(&mut case.data, address, &value.to_be_bytes());
        }
    }
    if by_execute {
        case.insn = [0x44, (r1 as u8) << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with COMPARE AND SWAP AND STORE in the place
/// of its instruction, one in eight by EXECUTE, and with the
/// facilities beyond S/370 installed. General register 0 mostly has
/// the function code 0 and a store characteristic of 0 to 3; general
/// register 1 mostly addresses a parameter list in the data area; the
/// operands are mostly there too and mostly on their boundaries; in
/// half of the cases the first operand has what R3 has. EXECUTE ORs a
/// byte of R1 into the target's second byte, R3 and the bits beside
/// it, which are part of the operation code: there R1 has X'0' or
/// X'2'.
fn generate_x370_csst(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let regs = [10u8, 11, 12, 13];
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    insn[0] = 0xC8;
    insn[1] = (insn[1] & 0xF0) | 0x2;
    let by_execute = rng.below(8) == 0;
    // R1 of EXECUTE: none of the bases, and not register 0 or 1.
    let r1 = if by_execute {
        2 + rng.below(7) as usize
    } else {
        0
    };
    if r1 != 0 {
        case.gpr[r1] = (case.gpr[r1] & !0xF) | (2 * rng.below(2) as u32);
    }
    let characteristic = match rng.below(8) {
        0 => u32::from(rng.byte()),
        1 => 4,
        _ => rng.below(4) as u32,
    };
    let function = match rng.below(8) {
        0 => u32::from(rng.byte()),
        1 => 1 + rng.below(2) as u32,
        _ => 0,
    };
    let reserved = if rng.below(4) == 0 {
        (rng.next() as u32) & 0xFFFF_0000
    } else {
        0
    };
    case.gpr[0] = reserved | characteristic << 8 | function;
    if rng.below(8) != 0 {
        let list = DATA + rng.below(DATA_LEN as u64 - 64) as u32;
        let high = if rng.below(4) == 0 {
            u32::from(rng.byte()) << 24
        } else {
            0
        };
        case.gpr[1] = high | list;
    }
    for at in [2, 4] {
        if rng.below(4) != 0 {
            insn[at] = (regs[rng.below(4) as usize] << 4) | (rng.byte() & 0x01);
        }
    }
    // The operands' displacements end at byte 3 and at byte 5: a word
    // on its boundary, and what the store characteristic asks for.
    let sizes = [4u32, 1 << characteristic.min(3)];
    for (k, at) in [3usize, 5].into_iter().enumerate() {
        if rng.below(8) != 0 {
            let (address, _) = operand_windows(&insn, &case.gpr)[k];
            insn[at] = insn[at].wrapping_sub(address as u8 & (sizes[k] as u8 - 1));
        }
    }
    // What is executed has R3 with EXECUTE's bits.
    let ored = if r1 != 0 { case.gpr[r1] as u8 } else { 0 };
    let r3 = usize::from((insn[1] | ored) >> 4);
    if rng.below(2) == 0 {
        let (address, _) = operand_windows(&insn, &case.gpr)[0];
        place(&mut case.data, address, &case.gpr[r3].to_be_bytes());
    }
    if by_execute {
        case.insn = [0x44, (r1 as u8) << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// COMPARE AND SWAP AND STORE as it is executed, on a machine that
/// has it.
fn csst(case: &Case) -> Option<[u8; 6]> {
    executed(case).filter(|t| case.facilities == X370 && (t[0], t[1] & 0xF) == (0xC8, 0x2))
}

/// CSST with an operand or its parameter list at the interval timer,
/// which the oracle counts in real time (N2): what is fetched there
/// goes into the first or the second operand. Also when CSST is the
/// target of EXECUTE.
fn csst_at_the_interval_timer(case: &Case) -> bool {
    csst(case).is_some_and(|t| {
        operand_windows(&t, &case.gpr).iter().any(|&(a, n)| {
            0x50u32.wrapping_sub(a) & 0x00FF_FFFF < n || a.wrapping_sub(0x50) & 0x00FF_FFFF < 4
        })
    })
}

/// CSST with the function code 1: the manual compares with a register
/// of 64 bits, which an S/370 has not, and Ferrite has a specification
/// exception; Hercules executes it with a left half of the register
/// that no S/370 instruction shows (N17).
fn csst_function_code_1(case: &Case) -> bool {
    csst(case).is_some() && case.gpr[0] as u8 == 1
}

/// CSST whose comparison is not equal, with PER's storage-alteration
/// event enabled: Hercules reports the event for the second operand,
/// where nothing is stored (H64; SA22-7832-12, p. 7-147: "only if a
/// store occurs"). The comparison is equal for certain when the first
/// operand is in the data area without DAT and has what R3 has.
fn csst_unequal_with_storage_events(case: &Case) -> bool {
    let Some(t) = csst(case) else {
        return false;
    };
    if per_events(case) & 0x2 == 0 {
        return false;
    }
    let (first, _) = operand_windows(&t, &case.gpr)[0];
    let r3 = usize::from(t[1] >> 4);
    let equal = case.dat.is_none() && (DATA..DATA + DATA_LEN as u32 - 4).contains(&first) && {
        let o = (first - DATA) as usize;
        case.data[o..o + 4] == case.gpr[r3].to_be_bytes()
    };
    !equal
}

/// LOAD PAIR DISJOINT with an operand that is not on a word boundary,
/// and an even R3: a specification exception (SA22-7832-12, p. 7-284);
/// Hercules loads the pair from where the operands are (H63).
fn lpd_off_a_word_boundary(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    case.facilities == X370
        && t[0] == 0xC8
        && t[1] & 0x1F == 0x04
        && operand_windows(&t, &case.gpr)
            .iter()
            .any(|(address, _)| address & 3 != 0)
}

/// Two-byte Unicode characters for CU24: few surrogate pairs, of which
/// Hercules makes a character from the first half alone (H65), and
/// half of those with a second half whose low ten bits are the first
/// half's, which it gets right; surrogates alone.
fn utf16_like(rng: &mut Rng, characters: usize) -> Vec<u8> {
    let mut v = Vec::new();
    for _ in 0..characters {
        let unit = match rng.below(64) {
            0..=19 => rng.below(0x80) as u16,
            20..=29 => 0x80 + rng.below(0x780) as u16,
            30..=49 => 0x800 + rng.below(0xD000) as u16,
            50 | 51 => {
                let high = 0xD800 + rng.below(0x400) as u16;
                v.extend(high.to_be_bytes());
                match rng.below(4) {
                    0 => rng.next() as u16,
                    1 => 0xDC00 + rng.below(0x400) as u16,
                    _ => 0xDC00 | (high & 0x3FF),
                }
            }
            52..=55 => 0xDC00 + rng.below(0x400) as u16,
            56 => 0xD800 + rng.below(0x400) as u16,
            _ => rng.next() as u16,
        };
        v.extend(unit.to_be_bytes());
    }
    v
}

/// UTF-32 characters of every range: of one to four bytes in UTF-8,
/// surrogates, and values beyond X'10FFFF'. Few of X'80' to X'7FF',
/// which Hercules' CU41 converts wrongly (H65).
fn utf32_like(rng: &mut Rng, characters: usize) -> Vec<u8> {
    let mut v = Vec::new();
    for _ in 0..characters {
        let c: u32 = match rng.below(32) {
            0..=9 => rng.below(0x80) as u32,
            10 => 0x80 + rng.below(0x780) as u32,
            11..=17 => 0x800 + rng.below(0xD000) as u32,
            18 => 0xE000 + rng.below(0x2000) as u32,
            19..=25 => 0x1_0000 + rng.below(0x10_0000) as u32,
            26 => 0xD800 + rng.below(0x400) as u32,
            27 | 28 => 0xDC00 + rng.below(0x400) as u32,
            29 => 0x11_0000 + rng.below(0x1000) as u32,
            _ => rng.next() as u32,
        };
        v.extend(c.to_be_bytes());
    }
    v
}

/// One of the eight instructions of extended-translation facility 3
/// and the parsing-enhancement facility with operands in the data area
/// of `case`, whose registers and data it sets: text for the
/// conversions, a string of two-byte characters for SRSTU, arguments
/// and a table with a few function codes for the tests.
fn etf3_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let pair = |gpr: &mut [u32; 16], r: u8, address: u32, length: u32| {
        gpr[usize::from(r)] = address;
        gpr[usize::from(r | 1)] = length;
    };
    let (a1, a2) = (data_address(rng), data_address(rng));
    match rng.below(8) {
        // The four conversions: text that mostly fits the second
        // operand's length, and room in the first for all of it, for a
        // part or for nothing.
        kind @ 0..=3 => {
            let (p1, p2) = register_pairs(rng);
            let characters = rng.below(40) as usize;
            let (op, text, most) = match kind {
                0 => (0xB0, utf8_like(rng, characters), 4),
                1 => (0xB1, utf16_like(rng, characters), 2),
                2 => (0xB2, utf32_like(rng, characters), 1),
                _ => (0xB3, utf32_like(rng, characters), 1),
            };
            insn[..4].copy_from_slice(&[0xB9, op, rng.byte(), p1 << 4 | p2]);
            place(&mut case.data, a2 & 0xFFFF, &text);
            let l2 = match rng.below(8) {
                0 => text.len().saturating_sub(1 + rng.below(3) as usize) as u32,
                1 => data_length(rng),
                _ => text.len() as u32,
            };
            let l1 = match rng.below(8) {
                0 => 0,
                1 | 2 => rng.below(most * text.len() as u64 + 2) as u32,
                3 => data_length(rng),
                _ => most as u32 * text.len() as u32 + rng.below(8) as u32,
            };
            pair(&mut case.gpr, p1, a1, l1);
            pair(&mut case.gpr, p2, a2, l2);
        }
        // SRSTU: characters of a small alphabet, the one searched for
        // mostly among them; the end mostly behind the text, sometimes
        // odd, the start, or anywhere.
        4 => {
            let n = rng.below(60) as u32;
            let text: Vec<u8> = (0..n)
                .flat_map(|_| [rng.below(2) as u8, 0x40 + rng.below(6) as u8])
                .collect();
            place(&mut case.data, a2 & 0xFFFF, &text);
            let (r1, r2) = if rng.below(16) == 0 {
                (rng.byte() & 0xF, rng.byte() & 0xF)
            } else {
                let a = 1 + rng.below(15) as u8;
                (a, 1 + (a + rng.below(14) as u8) % 15)
            };
            insn[..4].copy_from_slice(&[0xB9, 0xBE, rng.byte(), r1 << 4 | r2]);
            case.gpr[0] = u32::from(rng.below(2) as u8) << 8 | (0x40 + rng.below(7) as u32);
            if rng.below(16) == 0 {
                case.gpr[0] |= (rng.next() as u32) << 16;
            }
            let end = match rng.below(8) {
                0 => a2.wrapping_add(2 * n + 1),
                1 => a2,
                2 => data_address(rng),
                _ => a2.wrapping_add(2 * n),
            };
            if r1 != 0 {
                case.gpr[usize::from(r1)] = end;
            }
            if r2 != 0 {
                case.gpr[usize::from(r2)] = a2;
            }
        }
        // TRTR: arguments of a small alphabet at the first operand,
        // whose address is that of its rightmost byte, and a table of
        // zeros with a function byte or two.
        5 => {
            let l = if rng.below(4) == 0 {
                rng.byte()
            } else {
                rng.below(24) as u8
            };
            let mut table = [0u8; 256];
            for _ in 0..rng.below(3) {
                table[0x40 + rng.below(8) as usize] = 1 + rng.below(255) as u8;
            }
            let arguments: Vec<u8> = (0..=l).map(|_| 0x40 + rng.below(12) as u8).collect();
            let table_at = DATA + 8 * rng.below((DATA_LEN as u64 - 0x100) / 8) as u32;
            let right = DATA + 0x100 + rng.below(DATA_LEN as u64 - 0x200) as u32;
            place(&mut case.data, table_at, &table);
            place(&mut case.data, right - u32::from(l), &arguments);
            case.gpr[10] = right - rng.below(0x100) as u32;
            case.gpr[11] = table_at - rng.below(0x100) as u32;
            let (d1, d2) = (right - case.gpr[10], table_at - case.gpr[11]);
            insn = [
                0xD0,
                l,
                0xA0 | (d1 >> 8) as u8,
                d1 as u8,
                0xB0 | (d2 >> 8) as u8,
                d2 as u8,
            ];
        }
        // TRTE and TRTRE: mostly argument characters and function codes
        // of one byte; a table on a doubleword boundary with a function
        // code or two; the first operand's address at its first
        // character, for TRTRE the rightmost.
        kind => {
            let reverse = kind == 7;
            let m3 = match rng.below(16) {
                0..=7 => rng.byte() & 0x1,
                8..=10 => 0x4 | (rng.byte() & 0x3),
                11 | 12 => 0xA | (rng.byte() & 0x5),
                13 | 14 => 0x8 | (rng.byte() & 0x5),
                _ => rng.byte() & 0xF,
            };
            let (wide, codes_two) = (m3 & 0x8 != 0, m3 & 0x4 != 0);
            let r1 = if rng.below(16) == 0 {
                rng.byte() & 0xF
            } else {
                [2u8, 4, 6, 8, 12][rng.below(5) as usize]
            };
            let r2 = if rng.below(8) == 0 {
                rng.byte() & 0xF
            } else {
                [3u8, 5, 7, 9, 14][rng.below(5) as usize]
            };
            insn[..4].copy_from_slice(&[
                0xB9,
                if reverse { 0xBD } else { 0xBF },
                m3 << 4 | (rng.byte() & 0xF),
                r1 << 4 | r2,
            ]);
            let table_at = DATA + 8 * rng.below((DATA_LEN as u64 - 0x400) / 8) as u32;
            let mut table = vec![0u8; 0x400];
            for _ in 0..rng.below(3) {
                let argument = 0x40 + rng.below(8) as usize;
                let code = 1 + rng.below(0xFFFF) as u16;
                if codes_two {
                    table[2 * argument..2 * argument + 2].copy_from_slice(&code.to_be_bytes());
                } else {
                    table[argument] = (code as u8).max(1);
                }
            }
            place(&mut case.data, table_at, &table);
            let size: u32 = if wide { 2 } else { 1 };
            let characters = match rng.below(8) {
                0 => 0,
                1 => 0x380 + rng.below(0x100) as u32,
                _ => rng.below(80) as u32,
            };
            let mut length = size * characters;
            if wide && rng.below(16) == 0 {
                length += 1;
            }
            let text: Vec<u8> = (0..characters)
                .flat_map(|_| {
                    let low = 0x40 + rng.below(12) as u8;
                    if wide {
                        let high = if rng.below(8) == 0 { rng.byte() } else { 0 };
                        vec![high, low]
                    } else {
                        vec![low]
                    }
                })
                .collect();
            // The text within the data area, behind the table's part
            // with function codes or not.
            let text_at = DATA + rng.below(DATA_LEN as u64 - text.len() as u64 - 4) as u32;
            let keep: Vec<u8> = {
                let o = (table_at - DATA) as usize;
                case.data[o..o + 0x400].to_vec()
            };
            place(&mut case.data, text_at, &text);
            place(&mut case.data, table_at, &keep);
            let first = if reverse {
                text_at.wrapping_add((size * characters).saturating_sub(size))
            } else {
                text_at
            };
            let high = if rng.below(4) == 0 {
                u32::from(rng.byte()) << 24
            } else {
                0
            };
            case.gpr[1] = table_at
                | high
                | if rng.below(16) == 0 {
                    rng.below(8) as u32
                } else {
                    0
                };
            if r1 != 1 {
                case.gpr[usize::from(r1)] = first | high;
            }
            if r1 | 1 != 1 {
                case.gpr[usize::from(r1 | 1)] = length;
            }
        }
    }
    insn
}

/// A long HFP number for a square root: zeros with any sign and
/// characteristic, numbers less than zero, unnormalized ones, the ends
/// of the range, fractions that are zero in their left half only, and
/// any other positive number.
fn sqrt_number(rng: &mut Rng) -> u64 {
    let any = |rng: &mut Rng| {
        let mut v = 0u64;
        for _ in 0..8 {
            v = v << 8 | u64::from(rng.byte());
        }
        v
    };
    const FRACTION: u64 = 0x00FF_FFFF_FFFF_FFFF;
    match rng.below(16) {
        0 => 0,
        1 => u64::from(rng.byte()) << 56,
        2 => any(rng) | 1 << 63,
        3 => {
            // Unnormalized by one to thirteen digits.
            let v = any(rng);
            (v & !FRACTION & !(1 << 63)) | (v & FRACTION) >> (4 * (1 + rng.below(13)))
        }
        4 => 0x7FFF_FFFF_FFFF_FFFF,
        5 => 1 + rng.below(16),
        6 => (any(rng) & 0x7F00_0000_FFFF_FFFF) | u64::from(rng.byte() & 0x80) << 56,
        7 => (any(rng) & !(1 << 63)) | FRACTION,
        8 => (any(rng) & 0x7F00_0000_0000_0000) | 1 << (4 * rng.below(14)),
        _ => any(rng) & !(1 << 63),
    }
}

/// A case of [`generate`] with SQDR or SQER of the square-root facility
/// in the place of its instruction, one in eight by EXECUTE, and with
/// the facilities beyond S/370 installed. Seven in eight have registers
/// that S/370 has. EXECUTE ORs a byte of R1 into the target's second
/// byte, the operation code's: zero or X'01' there, which leaves SQDR or
/// makes SQER of it.
fn generate_x370_sqrt(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    insn[0] = 0xB2;
    insn[1] = 0x44 | rng.below(2) as u8;
    if rng.below(8) != 0 {
        insn[3] = ((2 * rng.below(4) as u8) << 4) | (2 * rng.below(4) as u8);
    }
    for f in case.fpr.iter_mut() {
        *f = sqrt_number(rng);
    }
    if rng.below(8) == 0 {
        let r1 = [0u8, 5][rng.below(2) as usize];
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.gpr[5] = (case.gpr[5] & !0xFF) | rng.below(2) as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with a floating-point instruction that takes
/// its registers from the sixteen of the basic floating-point
/// extensions: one of S/370's own, DXR, SQDR or SQER, one in eight by
/// EXECUTE. Seven in eight have registers that their operands may
/// have, an extended operand the first of a pair; three in four have
/// the AFP-register-control bit. The additional registers have numbers
/// that the oracle loads and stores by instructions ([`Case::afp`]).
fn generate_x370_bfpe(rng: &mut Rng) -> Case {
    const STORAGE: [u8; 19] = [
        0x60, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F, 0x70, 0x78, 0x79, 0x7A, 0x7B,
        0x7C, 0x7D, 0x7E, 0x7F,
    ];
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    match rng.below(16) {
        0 | 1 => (insn[0], insn[1]) = (0xB2, 0x2D),
        2 => (insn[0], insn[1]) = (0xB2, 0x44 | rng.below(2) as u8),
        3..=9 => insn[0] = 0x20 + rng.below(0x20) as u8,
        _ => insn[0] = STORAGE[rng.below(STORAGE.len() as u64) as usize],
    }
    if rng.below(8) != 0 {
        let fields: Vec<u8> = fp_operands(&insn)
            .iter()
            .map(|&(_, extended)| {
                if extended {
                    [0u8, 1, 4, 5, 8, 9, 12, 13][rng.below(8) as usize]
                } else {
                    rng.below(16) as u8
                }
            })
            .collect();
        match insn[0] {
            0xB2 => insn[3] = fields[0] << 4 | fields[1],
            0x20..=0x3F => insn[1] = fields[0] << 4 | fields[1],
            _ => {
                // The storage operand in the data area, with a number.
                insn[1] = fields[0] << 4;
                insn[2] = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
                let (addr, _) = operand_windows(&insn, &case.gpr)[0];
                place(&mut case.data, addr, &hfp_value(rng).to_be_bytes());
            }
        }
    }
    for f in case.fpr.iter_mut() {
        *f = hfp_value(rng);
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = hfp_value(rng);
    }
    case.afp = Some(afp);
    if rng.below(4) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the four instructions of the
/// floating-point-support sign-handling facility in the place of its
/// instruction: LPDFR, LNDFR, CPSDR or LCDFR with registers of the
/// sixteen and any third byte, one in eight by EXECUTE, whose R1 byte
/// makes each of the four of X'B370'. The registers hold any 64 bits,
/// since the four are of no radix; three in four have the
/// AFP-register-control bit. The additional registers are loaded and
/// stored on the oracle by instructions ([`Case::afp`]).
fn generate_x370_fps(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    insn[0] = 0xB3;
    insn[1] = 0x70 | rng.below(4) as u8;
    let any = |rng: &mut Rng| match rng.below(4) {
        0 => hfp_value(rng),
        1 => rng.next() & 0x8000_0000_0000_0000,
        _ => rng.next(),
    };
    for f in case.fpr.iter_mut() {
        *f = any(rng);
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = any(rng);
    }
    case.afp = Some(afp);
    if rng.below(4) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        let r1 = [0u8, 5][rng.below(2) as usize];
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.gpr[5] = (case.gpr[5] & !0xFF) | rng.below(4) as u32;
        if r1 != 0 {
            insn[1] = 0x70;
        }
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the eight instructions of the
/// HFP multiply-add/subtract facility in the place of its instruction:
/// MAER, MSER, MADR or MSDR with registers of the sixteen, or MAE, MSE,
/// MAD or MSD with the second operand in the data area, one in eight by
/// EXECUTE. Half the cases have numbers of a few digits with
/// characteristics near each other, whose product and sum the format
/// holds, and half any numbers: there the oracle's result is often not
/// the exact one, and the case is not compared
/// ([`multiply_add_in_two_steps`]). Three in four have the
/// AFP-register-control bit; the additional registers are loaded and
/// stored on the oracle by instructions ([`Case::afp`]).
fn generate_x370_hfpma(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let code = MULTIPLY_ADD[rng.below(4) as usize];
    let few = rng.below(2) == 0;
    let number = |rng: &mut Rng| {
        if few {
            // Up to three digits, anywhere in the first six, and a
            // characteristic of 60 to 67.
            let digits = rng.below(0x1000) << (44 - 4 * rng.below(4));
            rng.below(2) << 63 | (0x3C + rng.below(8)) << 56 | digits
        } else {
            hfp_value(rng)
        }
    };
    if rng.below(2) == 0 {
        (insn[0], insn[1]) = (0xB3, code);
    } else {
        insn[0] = 0xED;
        insn[1] &= 0xF0;
        insn[2] = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
        insn[5] = code;
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        place(&mut case.data, addr, &number(rng).to_be_bytes());
    }
    for f in case.fpr.iter_mut() {
        *f = number(rng);
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = number(rng);
    }
    case.afp = Some(afp);
    if rng.below(4) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the twelve instructions of the
/// HFP-unnormalized-extensions facility in the place of its
/// instruction: MYR, MYHR, MYLR, MAYR, MAYHR or MAYLR with registers
/// of the sixteen, or MY, MYH, MYL, MAY, MAYH or MAYL with the second
/// operand in the data area, one in eight by EXECUTE. Half the cases
/// have numbers with characteristics of 48 to 79, of a few digits or
/// of any, and in half of those the first operand's characteristic is
/// set by the product's, so that its digits lie over the product's 28
/// or to their right; half have any numbers. Where the oracle does not
/// compute what the manual says, the case is not compared
/// ([`multiply_unnormalized_differs`]). Three in four have the
/// AFP-register-control bit; the additional registers are loaded and
/// stored on the oracle by instructions ([`Case::afp`]).
fn generate_x370_hfpu(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let code = *MULTIPLY_UNNORMALIZED.start() + rng.below(6) as u8;
    let near = rng.below(2) == 0;
    let fraction = |rng: &mut Rng| {
        if rng.below(4) == 0 {
            rng.below(1 << 56)
        } else {
            rng.below(0x1000) << (4 * rng.below(12))
        }
    };
    let number = |rng: &mut Rng| {
        if near {
            rng.below(2) << 63 | (0x30 + rng.below(32)) << 56 | fraction(rng)
        } else {
            hfp_value(rng)
        }
    };
    for f in case.fpr.iter_mut() {
        *f = number(rng);
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = number(rng);
    }
    case.afp = Some(afp);
    let (r1, r3, second) = if rng.below(2) == 0 {
        (insn[0], insn[1]) = (0xB3, code);
        (insn[2] >> 4, insn[3] >> 4, case_fp(&case, insn[3] & 0xF))
    } else {
        insn[0] = 0xED;
        insn[1] &= 0xF0;
        insn[2] = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
        insn[5] = code;
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        let second = number(rng);
        place(&mut case.data, addr, &second.to_be_bytes());
        (insn[4] >> 4, insn[1] >> 4, second)
    };
    if near && rng.below(2) == 0 {
        // The first operand from 20 digits to the right of the
        // product's last digit to 19 digits into the 28.
        let product = (second >> 56 & 0x7F) + (case_fp(&case, r3) >> 56 & 0x7F);
        let characteristic = (product + rng.below(40)).saturating_sub(64 + 34) & 0x7F;
        let first = rng.below(2) << 63 | characteristic << 56 | fraction(rng);
        let r = usize::from(r1);
        if r & 0x9 == 0 {
            case.fpr[r / 2] = first;
        } else if let Some(afp) = case.afp.as_mut() {
            afp[if r < 8 { r / 2 } else { r - 4 }] = first;
        }
    }
    if rng.below(4) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the 26 instructions of the
/// HFP-extensions facility in the place of its instruction: three in
/// four one of the twenty with registers, the others one of the six
/// with the second operand in the data area; one in eight by EXECUTE.
/// Seven in eight have registers that their operands may have, an
/// extended operand the first of a pair, and a modifier that CONVERT
/// TO FIXED has. The floating-point registers have any numbers,
/// numbers of some digits with characteristics about the integers of
/// 32 bits, numbers of few digits (halves and the like), numbers at
/// the ends of that range, and the greatest short number with more
/// digits behind it. Three in four have the AFP-register-control bit;
/// the additional registers are loaded and stored on the oracle by
/// instructions ([`Case::afp`]). LXER with a fraction that is not zero
/// is not compared ([`lxer_low_characteristic`]).
fn generate_x370_hfpx(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let number = |rng: &mut Rng| match rng.below(4) {
        0 => hfp_value(rng),
        1 => rng.below(2) << 63 | (0x3C + rng.below(15)) << 56 | rng.below(1 << 56),
        2 => {
            rng.below(2) << 63
                | (0x40 + rng.below(10)) << 56
                | rng.below(0x1000) << (4 * rng.below(12))
        }
        _ if rng.below(4) == 0 => {
            // The greatest short number and what follows it, which
            // LEXR may round beyond the characteristic 127.
            rng.below(2) << 63 | 0x7FFF_FFFF_0000_0000 | rng.next() & 0xFFFF_FFFF
        }
        _ => {
            // 2^31 - 2, 2^31 - 1 and 2^31, and a little more.
            let end = [
                0x487F_FFFF_FE00_0000u64,
                0x487F_FFFF_FF00_0000,
                0x4880_0000_0000_0000,
            ][rng.below(3) as usize];
            let more =
                [0u64, 1, 0x7F_FFFF, 0x80_0000, 0x80_0001, 0x100_0000][rng.below(6) as usize];
            rng.below(2) << 63 | (end + more)
        }
    };
    for f in case.fpr.iter_mut() {
        *f = number(rng);
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = number(rng);
    }
    case.afp = Some(afp);
    let allowed = rng.below(8) != 0;
    let field = |rng: &mut Rng, extended: bool| {
        if extended {
            [0u8, 1, 4, 5, 8, 9, 12, 13][rng.below(8) as usize]
        } else {
            rng.below(16) as u8
        }
    };
    if rng.below(4) != 0 {
        (insn[0], insn[1]) = (0xB3, HFPX_RR[rng.below(HFPX_RR.len() as u64) as usize]);
        if allowed {
            // Which of the two fields names an extended operand.
            let (first, second) = match insn[1] {
                0x60..=0x63 | 0x67 | 0x69 | 0x36 => (true, true),
                0x66 | 0xBA => (false, true),
                0x25 | 0x26 | 0xB6 => (true, false),
                _ => (false, false),
            };
            insn[3] = field(rng, first) << 4 | field(rng, second);
            if matches!(insn[1], 0xB8..=0xBA) {
                insn[2] = [0u8, 1, 4, 5, 6, 7][rng.below(6) as usize] << 4 | insn[2] & 0xF;
            }
        }
    } else {
        insn[0] = 0xED;
        insn[5] = HFPX_RX[rng.below(HFPX_RX.len() as u64) as usize];
        insn[1] &= 0xF0;
        if allowed {
            insn[1] = field(rng, matches!(insn[5], 0x25 | 0x26)) << 4;
        }
        insn[2] = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        place(&mut case.data, addr, &number(rng).to_be_bytes());
    }
    if rng.below(4) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the eight instructions of
/// extended-translation facility 3 and the parsing-enhancement
/// facility in the place of its instruction, one in eight by EXECUTE,
/// and with the facilities beyond S/370 installed.
fn generate_x370_etf3(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = etf3_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: for
        // X'B9' that makes another instruction, so not there; for TRTR
        // it is the length.
        let r1 = if insn[0] == 0xB9 || rng.below(2) == 0 {
            0
        } else {
            1 + rng.below(8) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// The second bytes of the operation codes of the message-security
/// assist that process operands: KMAC, KMF, KMO, KMCTR, KM, KMC, KIMD
/// and KLMD.
const MSA: [u8; 8] = [0x1E, 0x2A, 0x2B, 0x2D, 0x2E, 0x2F, 0x3E, 0x3F];

/// The ciphers of the assist: KMF, KMO, KMCTR, KM, KMC.
const MSA_CIPHERS: [u8; 5] = [0x2A, 0x2B, 0x2D, 0x2E, 0x2F];

/// KMF's and KMCTR's second bytes (extension 4).
const KMF: u8 = 0x2A;
const KMCTR: u8 = 0x2D;

/// PCKMO's second byte (extension 3), PCC's (extension 4), PRNO's
/// (extensions 5 and 7).
const PCKMO: u8 = 0x28;
const PCC: u8 = 0x2C;
const PRNO: u8 = 0x3C;

/// Function codes that no model has (SA22-7832-12's tables), or that
/// none of the instructions has, for the cases of the special
/// conditions.
const MSA_UNASSIGNED: [u32; 8] = [4, 5, 6, 7, 8, 16, 100, 127];

/// The bytes of the key of a cipher function `code`, with the pattern's
/// of an encrypted one.
fn msa_key_bytes(code: u32) -> u32 {
    let key = match code & 0x7F {
        1 | 9 => 8,
        2 | 10 | 18 | 26 | 50 | 58 => 16,
        3 | 11 | 19 | 27 => 24,
        20 | 28 | 52 | 60 => 32,
        _ => 0,
    };
    key + match code & 0x7F {
        9..=11 => 24,
        26..=28 | 58 | 60 => 32,
        _ => 0,
    }
}

/// The bytes of the parameter block of the function `code` of the
/// instruction `op` (SA22-7201-08, figures 7-3, 7-4, 7-35, 7-36, 7-49;
/// SA22-7832-12's figures of the extensions).
fn msa_parameter_bytes(op: u8, code: u32) -> u32 {
    let c = code & 0x7F;
    let key = msa_key_bytes(c);
    let block = msa_block_bytes(0x2E, c);
    match (op, c) {
        (_, 0) => 16,
        // PCKMO's blocks: the key, the pattern behind it.
        (PCKMO, 1..=3) => 8 * c + 24,
        (PCKMO, 18..=20) => 16 + 8 * (c - 18) + 32,
        (PCKMO, _) => 16,
        // PCC's: the key, i, j, t and the XTS parameter; ML, 7 bytes, the
        // message block, the chaining value and the key.
        (PCC, 50..) => key + 64,
        (PCC, _) => 8 + 2 * block + key,
        // KM's XTS functions: the key, the XTS parameter.
        (0x2E, 50..) => key + 16,
        (0x2E | KMCTR, _) => key,
        (0x2F, 67) => 32,
        // The chaining value, the key.
        (0x1E | KMF | 0x2B | 0x2F, _) => block + key,
        (0x3E, 65) => 32,
        (0x3E, 2) => 32,
        (0x3E, 3) => 64,
        (0x3E, _) => 20,
        (_, 2) => 40,
        (_, 3) => 80,
        _ => 28,
    }
}

/// The bytes of a data block of the function `code` of the instruction
/// `op`: 16 for AES, XTS and GHASH, 128 for SHA-512, 64 for the other
/// digests, 8 for the others.
fn msa_block_bytes(op: u8, code: u32) -> u32 {
    match (op, code & 0x7F) {
        (0x3E, 65) => 16,
        (0x3E | 0x3F, 3) => 128,
        (0x3E | 0x3F, _) => 64,
        (_, 18..=20 | 26..=28 | 50 | 52 | 58 | 60) => 16,
        _ => 8,
    }
}

/// The unit of a case's second operand: KMF's segment, s from bits 0-7
/// of general register 0, or the data block.
fn msa_unit_bytes(op: u8, gr0: u32) -> u32 {
    if op == KMF && gr0 & 0x7F != 0 {
        gr0 >> 24
    } else {
        msa_block_bytes(op, gr0)
    }
}

/// One of the eight instructions with operands with a function of the
/// base or of the extensions 1 to 4, its registers even and its
/// parameter block and operands in the data area, apart from each
/// other: the parameter block at its start, the second operand behind
/// it, KMCTR's third after that, the first in the second half. One in
/// sixteen with other registers, one in sixteen with a function code
/// that is none or the modifier bit of the digests, one in sixteen the
/// query, and one in eight operands with a length that is no multiple
/// of the block; a few operands that run out of the data area, and a
/// first operand that is the second. KMF's length of cipher feedback is
/// one in eight out of range, never zero with an AES function, which
/// ends the oracle.
fn msa_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    match rng.below(14) {
        0 | 1 => return pckmo_instruction(rng, case),
        2 | 3 => return pcc_instruction(rng, case),
        4 | 5 => return prno_instruction(rng, case),
        _ => {}
    }
    let op = MSA[rng.below(8) as usize];
    let cipher = MSA_CIPHERS.contains(&op);
    let digest = matches!(op, 0x3E | 0x3F);
    let pick = |rng: &mut Rng| [2u8, 4, 6, 10, 12, 14][rng.below(6) as usize];
    let (r1, r2) = if rng.below(16) == 0 {
        (rng.below(16) as u8, rng.below(16) as u8)
    } else {
        let r2 = pick(rng);
        let r1 = loop {
            let r = pick(rng);
            if r != r2 || rng.below(8) == 0 {
                break r;
            }
        };
        (r1, r2)
    };
    // The base's functions; extension 1's: AES-128 (18) of the ciphers,
    // KMC's generator (67), SHA-256 (2) of the digests; extension 2's:
    // AES-192 and AES-256 (19, 20) of the ciphers, SHA-512 (3) of the
    // digests; extension 4's: KMAC's AES, KM's XTS (50, 52), KIMD's
    // GHASH (65), and KMF, KMO and KMCTR.
    let code = match rng.below(16) {
        0 => MSA_UNASSIGNED[rng.below(8) as usize],
        1 => 0x81,
        2 => 0,
        _ if op == 0x3E && rng.below(4) == 0 => 65,
        _ if digest => 1 + rng.below(3) as u32,
        _ => {
            // Extension 3's encrypted keys, one in four: 9 to 11, 26 to 28,
            // KM's XTS 58 and 60.
            let encrypted = if rng.below(4) == 0 { 8 } else { 0 };
            let code = match (op, rng.below(8)) {
                (_, c @ 0..=2) => 18 + c as u32 + encrypted,
                (0x2F, 3) => 67,
                (0x2E, 4) => [50, 52][rng.below(2) as usize] + encrypted,
                _ => 1 + rng.below(3) as u32 + encrypted,
            };
            code | if cipher && rng.below(2) == 0 { 0x80 } else { 0 }
        }
    };
    // Bits 0-23 of general register 0 are ignored, but for KMF's length
    // of cipher feedback in bits 0-7.
    let ignored = if rng.below(4) == 0 {
        rng.next() as u32 & 0xFFFF_FF00
    } else {
        0
    };
    case.gpr[0] = ignored | code;
    if op == KMF {
        let block = msa_block_bytes(op, code);
        let aes = matches!(code & 0x7F, 18..=20 | 26..=28);
        let s = match rng.below(8) {
            0 if aes => block + 1 + rng.below(u64::from(255 - block)) as u32,
            0 => [0, 9, 16, 255][rng.below(4) as usize],
            1 => block,
            _ => 1 + rng.below(u64::from(block)) as u32,
        };
        case.gpr[0] = ignored & 0x00FF_FF00 | s << 24 | code;
    }
    let block = msa_unit_bytes(op, case.gpr[0]).max(1);
    let length = match rng.below(16) {
        0 => 0,
        1 | 2 if op == 0x3F => rng.below(0x200) as u32,
        1 => rng.below(0x300) as u32,
        2 => block * (0x40 + rng.below(0x40) as u32),
        3 if op == KMF => block * (0x4000 / block + rng.below(3) as u32),
        3 => [0x8000_0000, 0xFFFF_FFF8, 0x4000, 0x4008][rng.below(4) as usize],
        _ if op == 0x3F => rng.below(5 * u64::from(block)) as u32,
        _ => block * rng.below(if digest { 12 } else { 512 / block as u64 }) as u32,
    };
    let parameters = DATA + rng.below(0x20) as u32;
    let second = DATA + 0x40 + rng.below(0x7C0) as u32;
    let first = if rng.below(8) == 0 {
        second
    } else {
        DATA + 0x1000 + rng.below(0xC00) as u32
    };
    // KMCTR's R3, the counters' address, an even register mostly.
    let r3 = if op != KMCTR || rng.below(16) == 0 {
        rng.below(16) as u8
    } else {
        pick(rng)
    };
    if op == KMCTR && r3 != r1 && r3 != r2 {
        case.gpr[usize::from(r3)] = DATA + 0x800 + rng.below(0x800) as u32;
    }
    if r1 != r2 || !cipher {
        case.gpr[usize::from(r1)] = first;
    }
    case.gpr[1] = parameters;
    case.gpr[usize::from(r2)] = second;
    case.gpr[usize::from(r2) | 1] = length;
    // Ones in bits 0-7 of an address now and then.
    if rng.below(16) == 0 {
        let r = [r1, r2, r3][rng.below(if op == KMCTR { 3 } else { 2 }) as usize];
        case.gpr[usize::from(r)] |= u32::from(rng.byte()) << 24;
    }
    [0xB9, op, r3 << 4 | rng.byte() & 0xF, r1 << 4 | r2, 0, 0]
}

/// PCKMO (extension 3): its query and its six functions, one in eight
/// with another code or bit 24 of general register 0; the parameter
/// block in the data area, now and then near its end, with ones in bits
/// 0-7 of its address now and then.
fn pckmo_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let code = match rng.below(8) {
        0 => MSA_UNASSIGNED[rng.below(8) as usize] | if rng.below(2) == 0 { 0x80 } else { 0 },
        _ => [0, 1, 2, 3, 18, 19, 20][rng.below(7) as usize],
    };
    case.gpr[0] = if rng.below(4) == 0 {
        rng.next() as u32 & 0xFFFF_FF00
    } else {
        0
    } | code;
    case.gpr[1] = if rng.below(8) == 0 {
        DATA + 0x2000 - rng.below(0x40) as u32
    } else {
        DATA + rng.below(0x40) as u32
    } | if rng.below(16) == 0 {
        u32::from(rng.byte()) << 24
    } else {
        0
    };
    [0xB9, PCKMO, rng.byte(), rng.byte(), 0, 0]
}

/// PCC (extension 4): its query and its sixteen functions, one in eight
/// with another code or bit 24 of general register 0; the parameter
/// block in the data area, now and then near its end, with ones in bits
/// 0-7 of its address now and then. Its message length is mostly in
/// range, and an XTS function's bit index mostly zero or below 128.
fn pcc_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let encrypted = if rng.below(4) == 0 { 8 } else { 0 };
    let code = match rng.below(8) {
        0 => MSA_UNASSIGNED[rng.below(8) as usize] | if rng.below(2) == 0 { 0x80 } else { 0 },
        1 => 0,
        2 | 3 => [50, 52][rng.below(2) as usize] + encrypted,
        _ => [1, 2, 3, 18, 19, 20][rng.below(6) as usize] + encrypted,
    };
    case.gpr[0] = if rng.below(4) == 0 {
        rng.next() as u32 & 0xFFFF_FF00
    } else {
        0
    } | code;
    let offset = if rng.below(8) == 0 {
        0x2000 - rng.below(0x90) as u32
    } else {
        rng.below(0x40) as u32
    };
    case.gpr[1] = (DATA + offset)
        | if rng.below(16) == 0 {
            u32::from(rng.byte()) << 24
        } else {
            0
        };
    let at = offset as usize;
    let block = msa_block_bytes(0x2E, code) as u64;
    if code >= 50 && at + 128 <= case.data.len() {
        // t: zero, below 128, or left as it is.
        let t = at + msa_key_bytes(code) as usize + 32;
        if rng.below(4) != 0 {
            case.data[t..t + 15].fill(0);
            case.data[t + 15] = if rng.below(2) == 0 {
                0
            } else {
                rng.below(129) as u8
            };
        }
        // j: zero now and then.
        if rng.below(4) == 0 {
            case.data[t - 16..t].fill(0);
        }
    } else if at < case.data.len() && rng.below(4) != 0 {
        // ML: 0 to the block's bits, now and then above.
        let above = rng.below(2);
        case.data[at] = rng.below(8 * block + 1 + above) as u8;
    }
    [0xB9, PCC, rng.byte(), rng.byte(), 0, 0]
}

/// PRNO (extensions 5 and 7): the query, the ratio, the seed and the
/// generate of SHA-512-DRNG, TRNG, one in ten another code, bit 24 now
/// and then; even registers mostly; the parameter block in the data
/// area, its reseed counter zero one in four; the operands in the data
/// area, short mostly, long or beyond it now and then, the seed's
/// second operand now and then above 512 bytes.
fn prno_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let modifier = if rng.below(4) == 0 { 0x80 } else { 0 };
    let code = match rng.below(10) {
        0 => MSA_UNASSIGNED[rng.below(8) as usize] | modifier,
        1 | 2 => modifier,
        3 => 112 | modifier,
        4 | 5 => 0x83,
        6 | 7 => 3,
        _ => 114 | modifier,
    };
    case.gpr[0] = if rng.below(4) == 0 {
        rng.next() as u32 & 0xFFFF_FF00
    } else {
        0
    } | code;
    let offset = if rng.below(8) == 0 {
        0x2000 - rng.below(0x100) as u32
    } else {
        rng.below(0x40) as u32
    };
    case.gpr[1] = DATA + offset;
    if rng.below(4) == 0 && offset as usize + 8 <= case.data.len() {
        case.data[offset as usize + 4..offset as usize + 8].fill(0);
    }
    let pick = |rng: &mut Rng| [2u8, 4, 6, 10, 12, 14][rng.below(6) as usize];
    let (r1, r2) = if rng.below(16) == 0 {
        (rng.below(16) as u8, rng.below(16) as u8)
    } else {
        let r1 = pick(rng);
        let r2 = loop {
            let r = pick(rng);
            if r != r1 {
                break r;
            }
        };
        (r1, r2)
    };
    let length = |rng: &mut Rng, most: u64| match rng.below(16) {
        0 | 1 => 0,
        2 => [0x1000, 0x2000, 0x8000_0000][rng.below(3) as usize],
        _ => rng.below(most) as u32,
    };
    case.gpr[usize::from(r1)] = DATA + 0x1000 + rng.below(0xC00) as u32;
    case.gpr[usize::from(r1) | 1] = length(rng, 0x300);
    case.gpr[usize::from(r2)] = DATA + 0x40 + rng.below(0x7C0) as u32;
    case.gpr[usize::from(r2) | 1] = length(rng, if code == 0x83 { 520 } else { 0x300 });
    [0xB9, PRNO, rng.byte(), r1 << 4 | r2, 0, 0]
}

fn generate_x370_msa(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = msa_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: for
        // X'B9' that makes another instruction, so not there.
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A compression dictionary for the fuzz run, CDSS 1 in the data area's
/// first 4K: under each of the characters a to h a tree of children three
/// levels deep, each child with up to four extension characters (one with
/// more than one child), child characters and sibling descriptors after
/// the fifth (or fourth, with D) child, the examine-child bits set where a
/// child has extension characters or children, and now and then zero there
/// (the preferred path). The children's characters under a parent are
/// distinct, as what identical ones that do not lead match is the model's.
/// With format 0 no sibling descriptor that is the last has seven siblings
/// (H112); with format 1 (`tree.format_1`) a descriptor has fourteen, its
/// second half at X'1000' on (the expansion dictionary). The tree's
/// entries are from `tree.next` to `tree.limit`. A damaged case changes
/// one entry (a CCT of 7, an ACT of 6, a child beyond the dictionary); a
/// descriptor is not given an SCT of 7.
fn compression_dictionary(rng: &mut Rng, data: &mut [u8], tree: &mut Tree) {
    data[..0x1000].fill(0);
    if tree.format_1 {
        data[0x1000 + 8 * tree.next..0x1000 + 8 * tree.limit].fill(0);
    }
    let from = tree.next;
    for c in b'a'..=b'h' {
        compression_entry(rng, data, usize::from(c), &[], 0, true, tree);
    }
    if rng.below(8) == 0 && tree.next > from {
        let i = from + rng.below((tree.next - from) as u64) as usize;
        match rng.below(3) {
            0 if tree.descriptors.contains(&i) => data[8 * i + 1] = 0xFF,
            0 => data[8 * i] |= 0xE0,
            1 => data[8 * i + 1] |= 0xC0,
            _ => {
                data[8 * i] = data[8 * i] & 0x1F | 0x20;
                data[8 * i + 1] |= 0x1F;
                data[8 * i + 2] = 0xFF;
            }
        }
    }
}

/// The entries of a compression dictionary given so far: the next free
/// one and the end of those the tree may take, those that are sibling
/// descriptors, and their format.
struct Tree {
    next: usize,
    limit: usize,
    descriptors: Vec<usize>,
    format_1: bool,
}

/// The entry `index` with its additional extension characters `ecs`, and
/// its children below it.
fn compression_entry(
    rng: &mut Rng,
    data: &mut [u8],
    index: usize,
    ecs: &[u8],
    depth: u32,
    alphabet: bool,
    tree: &mut Tree,
) -> bool {
    // A descriptor's siblings.
    let per = if tree.format_1 { 14 } else { 7 };
    let n = if depth >= 3 || rng.below(3) == 0 {
        0
    } else {
        let most = match rng.below(8) {
            0 if tree.format_1 => 24,
            0 | 1 => 12,
            _ => 4,
        };
        1 + rng.below(most) as usize
    };
    // The children's characters, distinct, from a to h and some others,
    // with format 1 more.
    let mut chars: Vec<u8> = (b'a'..=b'h').collect();
    chars.extend(b"xyz012");
    if tree.format_1 {
        chars.extend(b"ijklmnopqrst");
    }
    for k in (1..chars.len()).rev() {
        chars.swap(k, rng.below(k as u64 + 1) as usize);
    }
    let mut n = n.min(chars.len());
    let d = !alphabet && n > 1 && ecs.len() == 1;
    let slots = if n <= 1 {
        n
    } else if d {
        4
    } else {
        5
    };
    // No last format-0 descriptor of exactly seven siblings: its SCT of 7
    // the oracle takes as SCT 0, with another descriptor after it (H112).
    if !tree.format_1 && n > slots && (n - slots) % 7 == 0 {
        n -= 1;
    }
    let in_parent = n.min(slots);
    let mut rest = n - in_parent;
    let groups = rest.div_ceil(per);
    let total = n + groups;
    if n > 0 && tree.next + total > tree.limit {
        // No room: the entry without children.
        let mut e = [0u8; 8];
        let ecs = &ecs[..ecs.len().min(4)];
        e[1] = (ecs.len() as u8) << 5;
        e[3..3 + ecs.len()].copy_from_slice(ecs);
        data[8 * index..8 * index + 8].copy_from_slice(&e);
        return !ecs.is_empty();
    }
    let cptr = tree.next;
    tree.next += total;
    let mut e = [0u8; 8];
    let mut examine = vec![false; n];
    // Each child's own extension characters and subtree.
    let mut at = cptr;
    for (k, ex) in examine.iter_mut().enumerate() {
        if k >= in_parent && (k - in_parent) % per == 0 {
            at += 1;
        }
        let own: Vec<u8> = (0..rng.below(5))
            .map(|_| b'a' + rng.below(8) as u8)
            .collect();
        let has = compression_entry(rng, data, at, &own, depth + 1, false, tree);
        *ex = has && rng.below(8) != 0;
        at += 1;
    }
    // The parent itself.
    let cct = match (n, d) {
        (0, _) => 0,
        (1, _) => 1,
        (_, false) if rest > 0 => 6,
        (_, true) if rest > 0 => 5,
        _ => n as u8,
    };
    e[0] = cct << 5;
    e[1] = (cptr >> 8) as u8 & 0x1F;
    e[2] = cptr as u8;
    if n <= 1 {
        let ecs = if alphabet {
            &[][..]
        } else {
            &ecs[..ecs.len().min(4)]
        };
        e[1] |= (ecs.len() as u8) << 5;
        e[3..3 + ecs.len()].copy_from_slice(ecs);
        if n == 1 {
            e[0] |= u8::from(examine[0]) << 4;
            e[3 + ecs.len()] = chars[0];
        }
    } else {
        let start = if d {
            e[1] |= 0x20;
            e[3] = ecs[0];
            4
        } else {
            3
        };
        e[start..start + in_parent].copy_from_slice(&chars[..in_parent]);
        for (k, &x) in examine.iter().take(in_parent).enumerate() {
            e[0] |= u8::from(x) << (4 - k);
        }
        // YY: the first descriptor's two siblings after those it has bits
        // for.
        if rest > 0 {
            let yy = |k: usize| u8::from(examine.get(in_parent + k) == Some(&true));
            e[1] |= yy(per - 2) << 7 | yy(per - 1) << 6;
        }
    }
    data[8 * index..8 * index + 8].copy_from_slice(&e);
    // The sibling descriptors.
    let mut sd = cptr + in_parent;
    let mut k = in_parent;
    while rest > 0 {
        let m = rest.min(per);
        let more = rest > per;
        if tree.format_1 {
            let mut s = [0u8; 16];
            // 14 and another descriptor: SCT 15, or 0 as 15 (D113).
            let sct = if more {
                [15u8, 0][rng.below(2) as usize]
            } else {
                m as u8
            };
            let mut y = 0u16;
            for j in 0..m.min(12) {
                y |= u16::from(examine[k + j]) << (11 - j);
            }
            s[0] = sct << 4 | (y >> 8) as u8;
            s[1] = y as u8;
            s[2..2 + m].copy_from_slice(&chars[k..k + m]);
            data[8 * sd..8 * sd + 8].copy_from_slice(&s[..8]);
            data[0x1000 + 8 * sd..0x1000 + 8 * sd + 8].copy_from_slice(&s[8..]);
        } else {
            let mut s = [0u8; 8];
            s[0] = if more { 0 } else { (m as u8) << 5 };
            for j in 0..m.min(5) {
                s[0] |= u8::from(examine[k + j]) << (4 - j);
            }
            s[1..1 + m].copy_from_slice(&chars[k..k + m]);
            data[8 * sd..8 * sd + 8].copy_from_slice(&s);
        }
        tree.descriptors.push(sd);
        sd += 1 + m;
        k += m;
        rest -= m;
    }
    !ecs.is_empty() || n > 0
}

/// The expansion dictionary of [`cmpsc_instruction`].
fn expansion_dictionary(rng: &mut Rng, data: &mut [u8]) {
    let mut len = [0u32; 512];
    let damaged = rng.below(4) == 0;
    for i in 0..256usize {
        data[8 * i..8 * i + 8].copy_from_slice(&[1, i as u8, 0, 0, 0, 0, 0, 0]);
    }
    len[..256].fill(1);
    for i in 256..512usize {
        let mut e = [0u8; 8];
        for b in &mut e[1..] {
            *b = rng.byte();
        }
        let kind = if damaged {
            rng.below(20)
        } else {
            3 + rng.below(17)
        };
        match kind {
            0 => e[0] = 0xC0 | rng.byte() & 0x1F,
            1 => e[0] = rng.byte() & 0x18,
            2 => {
                e[0] = 0x20 | 0x1F;
                e[1] = 0xFF;
            }
            3..=10 => {
                let csl = 1 + rng.below(7) as u8;
                e[0] = csl
                    | if rng.below(8) == 0 {
                        rng.byte() & 0x18
                    } else {
                        0
                    };
                len[i] = u32::from(csl);
            }
            _ => {
                // A predecessor below this entry, the logically correct
                // offset (its symbol's length): what an incorrect one
                // stores is unpredictable (SA22-7208-01, 1.1).
                let p = rng.below(i as u64) as usize;
                let psl = 1 + rng.below(5) as u32;
                if len[p] > 255 {
                    e[0] = 1;
                    len[i] = 1;
                } else {
                    e[0] = (psl as u8) << 5 | (p >> 8) as u8;
                    e[1] = p as u8;
                    e[7] = len[p] as u8;
                    len[i] = psl + len[p];
                }
            }
        }
        data[8 * i..8 * i + 8].copy_from_slice(&e);
    }
}

/// COMPRESSION CALL's expansion (D113). The expansion dictionary at the
/// data area's start, its entries 0-511 in the first 4K: 0-255
/// unpreceded entries of their own character (for predecessor pointers
/// below 256), 256-511 unpreceded and preceded ones whose predecessor is
/// a lower entry and whose offset is mostly the logically correct one,
/// some damaged (a PSL of 6 or 7, a CSL of 0, a pointer beyond the
/// dictionary). The compressed data at DATA + X'1000' (up to 1K bytes,
/// symbols below 512 of the CDSS's width), the first operand from DATA +
/// X'1400' (up to 3K bytes), the CDSS mostly 1 or 2; now and then R1 or
/// R2 zero (general register 0 then an address at X'11100'), an odd one,
/// a CDSS of 0 or above 5, reserved bits.
fn cmpsc_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    // Expansion or, half the cases, compression: with format-0
    // descriptors, with format-1 descriptors (F1), or with symbol
    // translation (ST), not both (unpredictable). F1 and ST with CDSS 1,
    // their trees in the entries X'80'-X'FF' (no character of the text has
    // them as its alphabet entry): F1's second halves at X'1400'-X'17FF'
    // (the first operand from X'1800'); ST's table after the dictionary,
    // which then ends at the table, before the text (H114).
    let compress = rng.below(2) == 0;
    let format = if compress { rng.below(4) } else { 0 };
    let (format_1, translation) = (format == 1, format == 2);
    let mut stt_offset = 0;
    if compress {
        let mut tree = Tree {
            next: 256,
            limit: 512,
            descriptors: Vec::new(),
            format_1,
        };
        if format_1 || translation {
            (tree.next, tree.limit) = (0x80, 0x100);
        }
        compression_dictionary(rng, &mut case.data, &mut tree);
        if translation {
            stt_offset = 0x800 + 0x80 * rng.below(9) as usize;
            // Interchange symbols of 9 bits, the left bits zeros (else
            // unpredictable; the oracle ORs those in the symbol's first
            // byte into the bits before it, H115).
            for i in 0..stt_offset / 8 {
                let symbol = rng.next() as u16 & 0x1FF;
                case.data[stt_offset + 2 * i..stt_offset + 2 * i + 2]
                    .copy_from_slice(&symbol.to_be_bytes());
            }
        }
    } else {
        expansion_dictionary(rng, &mut case.data);
    }
    let cdss = match rng.below(16) {
        _ if format_1 || translation => 1,
        0 => [0, 6, 7, 15][rng.below(4) as usize],
        1..=7 => 1,
        8..=12 => 2,
        _ => 3 + rng.below(3) as u32,
    };
    let width = 8 + cdss.clamp(1, 5);
    // A compression mostly from the CBN 0 (from another the oracle sets
    // no change bit, H111).
    let cbn = if compress && rng.below(8) != 0 {
        0
    } else {
        rng.below(8) as u32
    };
    let n = rng.below(0x380) as usize;
    let mut bits = vec![0u8; 0x400];
    let mut at = cbn as usize;
    for _ in 0..n {
        let s = rng.below(512) as u32;
        for k in 0..width {
            if s >> (width - 1 - k) & 1 != 0 && at / 8 < bits.len() {
                bits[at / 8] |= 0x80 >> (at % 8);
            }
            at += 1;
        }
    }
    if compress {
        // A text of the dictionary's characters and some others.
        let chars: &[u8] = if format_1 {
            b"abcdefghabcdefghxyz012ijklmnopqrstAZ"
        } else {
            b"abcdefghabcdefghxyz012AZ"
        };
        for b in &mut bits {
            *b = chars[rng.below(chars.len() as u64) as usize];
        }
    }
    case.data[0x1000..0x1400].copy_from_slice(&bits);
    let e = if compress { 0 } else { 0x100 };
    let control = u32::from(format_1) << 9 | u32::from(translation) << 16;
    case.gpr[0] = e | cdss << 12 | control;
    if rng.below(8) == 0 {
        // Reserved bits; in a compression ST and F1 as chosen above (in
        // an expansion they are ignored).
        case.gpr[0] |= rng.next() as u32 & if compress { 0xFFFE_0CFF } else { 0xFFFF_0EFF };
    }
    case.gpr[1] = DATA | (stt_offset as u32 >> 7) << 3 | cbn;
    if rng.below(4) == 0 {
        // Bits 0-7 ignored; the STT offset's ignored but in ST.
        case.gpr[1] |= rng.next() as u32
            & if translation {
                0xFF00_0000
            } else {
                0xFF00_0FF8
            };
    }
    let pick = |rng: &mut Rng| [2u8, 4, 6, 8, 10, 12, 14][rng.below(7) as usize];
    let (r1, r2) = match rng.below(32) {
        0 => (0, pick(rng)),
        1 => (pick(rng), 0),
        2 => (rng.below(16) as u8 | 1, pick(rng)),
        3 => (pick(rng), rng.below(16) as u8 | 1),
        _ => {
            let r1 = pick(rng);
            let r2 = loop {
                let r = pick(rng);
                if r != r1 {
                    break r;
                }
            };
            (r1, r2)
        }
    };
    if r1 == 0 || r2 == 0 {
        // General register 0 an address beyond the data area, its CDSS,
        // E, ST and F1 as they are.
        case.gpr[0] =
            if compress { 0x0002_0000 } else { 0x0001_0100 } | cdss.clamp(1, 5) << 12 | control;
    }
    let length = |rng: &mut Rng, most: u64| match rng.below(16) {
        0 | 1 => rng.below(4) as u32,
        _ => rng.below(most) as u32,
    };
    if r1 != 0 {
        // Format 1's second halves before the first operand.
        let (from, most) = if format_1 {
            (0x1800, 0x700)
        } else {
            (0x1400, 0xB00)
        };
        case.gpr[usize::from(r1 & !1)] = DATA + from + rng.below(0x100) as u32;
        case.gpr[usize::from(r1 & !1) | 1] = length(rng, most);
    }
    if r2 != 0 {
        case.gpr[usize::from(r2 & !1)] = DATA + 0x1000;
        case.gpr[usize::from(r2 & !1) | 1] = length(rng, 0x400);
    }
    if rng.below(8) == 0 {
        case.gpr[usize::from(r1 & !1)] |= u32::from(rng.byte()) << 24;
    }
    [0xB2, 0x63, rng.byte(), r1 << 4 | r2, 0, 0]
}

fn generate_x370_cmpsc(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    case.insn = cmpsc_instruction(rng, &mut case);
    case.facilities = X370;
    case
}

/// A case of COMPRESSION CALL that is not compared:
///
/// - R1 and R2 the same register (both zero): the operands overlap,
///   whose results "are unpredictable" (SA22-7208-01, 1.2.1);
/// - an access exception or a data exception after index symbols were
///   expanded: Ferrite leaves the registers after them (D113), the
///   oracle where it stopped, for a nullifying one before them (H109),
///   for a terminating one its own (N26);
/// - a compression that ends with a data exception, after which the
///   oracle has advanced the second operand by the bytes it read (N26);
///   one from a CBN other than zero, whose stores the oracle does not
///   mark in the change bits (H111);
/// - PER's general-register alteration for a register that the
///   instruction writes, which the oracle does not report, and its
///   storage alteration, which it reports only for the first byte that
///   the instruction stores into a 2K block, and not when a data
///   exception ends the execution (H108).
fn cmpsc_deviation(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if case.facilities != X370 || t[0] != 0xB2 || t[1] != 0x63 {
        return false;
    }
    let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
    if r1 == r2 {
        return true;
    }
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).unwrap() > 0 {
        return false;
    }
    let per = cpu.psw.ec && cpu.psw.system_mask & 0x40 != 0;
    if per && case.per[0] & 0x1000_0000 != 0 {
        let mask = case.per[0] & 0xFFFF;
        let written = [1, r1, r1 | 1, r2, r2 | 1];
        if written.iter().any(|&r| mask & 0x8000 >> r != 0) {
            return true;
        }
    }
    if per && case.per[0] & 0x2000_0000 != 0 {
        return true;
    }
    let compression = cpu.gpr[0] & 0x100 == 0;
    if compression && cpu.gpr[1] & 7 != 0 {
        return true;
    }
    let before = cpu.gpr.clone();
    match cpu.step(&mem) {
        Step::ProgramInterruption(ProgramException::Data) => compression,
        Step::ProgramInterruption(
            ProgramException::Specification | ProgramException::Operation | ProgramException::Per,
        )
        | Step::Executed => false,
        Step::ProgramInterruption(_) => cpu.gpr != before,
        _ => false,
    }
}

/// The condition code of a case's PSW.
fn case_cc(case: &Case) -> u8 {
    if case.psw[1] & 0x08 != 0 {
        case.psw[2] >> 4 & 3
    } else {
        case.psw[4] >> 4 & 3
    }
}

/// A case of the message-security assist that is not compared:
///
/// - PCC's query with bit 24 of general register 0 one, a specification
///   exception, whose status word the oracle stores (H96);
/// - PRNO with R1 or R2 odd or zero, which the oracle does not check
///   (H101); and SHA-512-DRNG (H100, H102 to H107, N25) and TRNG (N24):
///   compared are the query, the ratio and the specification exceptions;
/// - PCC's XTS parameter ended by condition code 1 or 2, an encrypted
///   key's (the generator's pattern is no machine's) or j nonzero with t
///   above 127: Hercules checks t's store only when it stores the
///   result, and counts only the XTS parameter as stored (H99);
/// - ones in bits 0-7 of an address register, which Hercules leaves
///   where the manual sets zeros (H94);
/// - KMCTR with an AES function and R1 = R2 or R2 = R3 (not all three):
///   Hercules leaves R3 or increments it twice (H97);
/// - KLMD from condition code 3 whose second operand ends with the whole
///   blocks of the execution: Hercules sets condition code 3 with a
///   length of zero (H93);
/// - a parameter block that overlaps an operand, or a first operand
///   that overlaps the second or KMCTR's third destructively, whose
///   results "are unpredictable" (SA22-7201-08, p. 7-28; SA22-7832-12's
///   KMCTR);
/// - the ciphers with PER's storage-alteration event, which Hercules
///   reports after the whole execution (H95);
/// - an execution that Ferrite ends with condition code 3 before a block
///   whose access nullifies or suppresses, where Hercules takes the
///   exception (H58): condition code 3 where no amount of an execution
///   ends;
/// - PCKMO's function that stores a wrapped key and its pattern, each
///   machine's own (N22).
///
/// The functions with an encrypted key are compared: a parameter block
/// of the generator's has a pattern that is neither machine's, and both
/// end with condition code 1, without accessing an operand. So are the
/// queries, PCC's functions, and KMF's lengths of cipher feedback.
fn msa_deviation(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if case.facilities != X370
        || t[0] != 0xB9
        || !(MSA.contains(&t[1]) || t[1] == PCKMO || t[1] == PCC || t[1] == PRNO)
    {
        return false;
    }
    let op = t[1];
    let gr0 = case.gpr[0];
    let code = gr0 & 0x7F;
    if op == PRNO {
        let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
        if !matches!(code, 0 | 3 | 112 | 114) {
            return false;
        }
        if r1 == 0 || r1 & 1 != 0 || r2 == 0 || r2 & 1 != 0 {
            return true;
        }
        if code == 3 && gr0 & 0x80 != 0 && case.gpr[r2 | 1] > 512 {
            return true;
        }
        // SHA-512-DRNG and TRNG: their bytes are not the oracle's (H100,
        // N24), and where an exception ends them the oracle has done its
        // accesses in another order (N25, H107): not compared.
        return matches!(code, 3 | 114);
    }
    if op == PCC {
        let xts = match code {
            58 | 60 => return true,
            50 | 52 => logical_bytes(case, case.gpr[1].wrapping_add(msa_key_bytes(code) + 16), 32),
            _ => Vec::new(),
        };
        if xts.len() == 32 {
            let j = u128::from_be_bytes(xts[..16].try_into().unwrap());
            let t = u128::from_be_bytes(xts[16..].try_into().unwrap());
            if j != 0 && t > 127 {
                return true;
            }
        }
        return gr0 & 0xFF == 0x80;
    }
    if op == PCKMO {
        // A key wrapped by each machine's own wrapping key, with its
        // pattern (N22): not compared when it is stored.
        let (mut cpu, mem) = setup(case);
        if cpu.settle(&mem).unwrap() > 0 {
            return false;
        }
        return code != 0
            && matches!(
                cpu.step(&mem),
                Step::Executed | Step::ProgramInterruption(ProgramException::Per)
            );
    }
    if code == 0 {
        return false;
    }
    let (r1, r2, r3) = (
        usize::from(t[3] >> 4),
        usize::from(t[3] & 0xF),
        usize::from(t[2] >> 4),
    );
    let cipher = MSA_CIPHERS.contains(&op);
    let s = gr0 >> 24;
    let aes = |c: u32| matches!(c, 18..=20 | 26..=28);
    let valid = r2 != 0
        && r2 & 1 == 0
        && (!cipher || r1 != 0 && r1 & 1 == 0)
        && (op != KMCTR || r3 != 0 && r3 & 1 == 0)
        && (cipher || gr0 & 0x80 == 0)
        && match op {
            0x3E => matches!(code, 1..=3 | 65),
            0x3F => matches!(code, 1..=3),
            0x2E => matches!(code, 1..=3 | 9..=11 | 18..=20 | 26..=28 | 50 | 52 | 58 | 60),
            0x2F => matches!(code, 1..=3 | 9..=11 | 18..=20 | 26..=28 | 67),
            KMF => {
                matches!(code, 1..=3 | 9..=11 | 18..=20 | 26..=28)
                    && s != 0
                    && s <= if aes(code) { 16 } else { 8 }
            }
            _ => matches!(code, 1..=3 | 9..=11 | 18..=20 | 26..=28),
        };
    if !valid {
        return false;
    }
    let length = case.gpr[r2 | 1];
    if case.gpr[r2] >> 24 != 0
        || cipher && case.gpr[r1] >> 24 != 0
        || op == KMCTR && case.gpr[r3] >> 24 != 0
    {
        return true;
    }
    if op == KMCTR && aes(code) && (r1 == r2) != (r2 == r3) {
        return true;
    }
    let block = msa_unit_bytes(op, gr0);
    // An execution's amount: 16K bytes, KMF's least multiple of s from
    // there on.
    let full = 0x4000u32.next_multiple_of(block);
    let amount = length.min(full);
    if op == 0x3F
        && case_cc(case) == 3
        && length != 0
        && length.is_multiple_of(block)
        && length <= 0x4000
    {
        return true;
    }
    let range = |a: u32, n: u32| (a & 0x00FF_FFFF, (a & 0x00FF_FFFF).wrapping_add(n));
    let meet = |(a, b): (u32, u32), (c, d): (u32, u32)| a < d && c < b;
    let parameters = range(case.gpr[1], msa_parameter_bytes(op, gr0));
    let second = range(case.gpr[r2], amount);
    if amount != 0 && meet(parameters, second) {
        return true;
    }
    if cipher && amount != 0 {
        let first = range(case.gpr[r1], amount);
        if meet(parameters, first) || second.0 < first.0 && first.0 < second.1 {
            return true;
        }
        if op == KMCTR {
            let third = range(case.gpr[r3], amount);
            if meet(parameters, third) || third.0 < first.0 && first.0 < third.1 {
                return true;
            }
        }
        if per_events(case) != 0 && case.per[0] & 0x2000_0000 != 0 {
            return true;
        }
    }
    // Ferrite's end, without PER.
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).unwrap() > 0 {
        return false;
    }
    if cpu.psw.ec {
        cpu.psw.system_mask &= !0x40;
    }
    let before = cpu.gpr[r2 | 1];
    if cpu.step(&mem) != Step::Executed || cpu.psw.cc != 3 {
        return false;
    }
    let processed = before.wrapping_sub(cpu.gpr[r2 | 1]);
    if op != 0x3F {
        return processed != full;
    }
    // KLMD's amount: its whole blocks, up to 16K, and condition code 3
    // when a block or more is left, or any after condition code 3.
    let whole = (length - length % block).min(0x4000);
    let rest = length - whole;
    !(processed == whole && (rest >= block || case_cc(case) == 3 && rest != 0))
}

/// The instruction of extended-translation facility 3 or the
/// parsing-enhancement facility that a case executes, and the second
/// byte of its operation code (X'D0' for TRTR).
fn etf3_executed(case: &Case) -> Option<([u8; 6], u8)> {
    let t = executed(case)?;
    let op = match (t[0], t[1]) {
        (0xB9, 0xB0..=0xB3 | 0xBD..=0xBF) => t[1],
        (0xD0, _) => 0xD0,
        _ => return None,
    };
    (case.facilities == X370).then_some((t, op))
}

/// The bytes of a case's storage from a logical address of its operand
/// space on, before anything is executed, as far as the address is
/// translated.
fn logical_bytes(case: &Case, address: u32, length: u32) -> Vec<u8> {
    let (cpu, mem) = setup(case);
    let mut bytes = Vec::new();
    for i in 0..length.min(DATA_LEN as u32) {
        let logical = address.wrapping_add(i) & 0x00FF_FFFF;
        let real = if cpu.psw.dat() {
            let std = if cpu.psw.space_control {
                cpu.cr[7]
            } else {
                cpu.cr[1]
            };
            match ferrite_arch_s370::display::real_of_virtual(
                &mem, cpu.cr[0], std, 0, logical, true,
            ) {
                Ok(real) => real,
                Err(_) => break,
            }
        } else {
            logical
        };
        match mem.read_u8(u64::from(real)) {
            Ok(byte) => bytes.push(byte),
            Err(_) => break,
        }
    }
    bytes
}

/// Where Hercules does otherwise than the manual for the instructions
/// of extended-translation facility 3 and the parsing-enhancement
/// facility, and what the manual calls unpredictable; such cases are
/// skipped.
///
/// - A conversion with one pair of registers for both operands, or
///   with operands that overlap: unpredictable.
/// - CU41 converts a character of X'80' to X'7FF' wrongly and takes
///   X'DC00' to X'DCFF' for invalid, and CU24 makes a surrogate pair's
///   character of its first half alone (H65): skipped when such a
///   character is among those that Ferrite processes or stops at.
/// - With no room in the first operand for the smallest result Hercules
///   sets condition code 1 without a look at the second operand, where
///   the manual has 0 for one without a whole character and 2 for an
///   invalid one (H55): found by what Ferrite leaves in the registers.
/// - CU14 accesses the first byte of an operand of length zero (H54).
/// - SRSTU with an end one less than the start examines nothing, and
///   sets condition code 3 when the operand ends with the 4096th
///   character (H66).
/// - TRTE and TRTRE take the table's address with its bits 29-31, and
///   leave R2 when the first operand has the length zero (H67).
/// - An operand in low storage may hold the interval timer.
fn etf3_deviation(case: &Case) -> bool {
    let Some((t, op)) = etf3_executed(case) else {
        return false;
    };
    let address = |r: usize| case.gpr[r] & 0x00FF_FFFF;
    let low = |r: usize| address(r) < 0x54;
    let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
    match op {
        0xB0..=0xB3 => {
            if (r1 | r2) & 1 != 0 {
                return false;
            }
            if r1 == r2 || low(r1) || low(r2) {
                return true;
            }
            let (l1, l2) = (case.gpr[r1 + 1], case.gpr[r2 + 1]);
            if op == 0xB0 && (l1 == 0 || l2 == 0) {
                return true;
            }
            // "When the second operand overlaps the first operand, the
            // results are unpredictable."
            let (a1, a2) = (address(r1), address(r2));
            let reach = |l: u32| l.min(DATA_LEN as u32);
            if a1 < a2 + reach(l2) && a2 < a1 + reach(l1) {
                return true;
            }
            // What Ferrite makes of it, without PER, whose interruption
            // would hide how the instruction ended.
            let (mut cpu, mem) = setup(case);
            if cpu.settle(&mem).unwrap() > 0 {
                return false;
            }
            if cpu.psw.ec {
                cpu.psw.system_mask &= !0x40;
            }
            let step = cpu.step(&mem);
            let (left1, left2) = (cpu.gpr[r1 + 1], cpu.gpr[r2 + 1]);
            let (least_out, least_in) = match op {
                0xB0 => (4, 1),
                0xB1 => (4, 2),
                0xB2 => (1, 4),
                _ => (2, 4),
            };
            if left1 < least_out
                && left2 >= least_in
                && !(step == Step::Executed && cpu.psw.cc == 1)
            {
                return true;
            }
            // The characters processed, and the one after them.
            let taken = l2 - left2;
            let text = logical_bytes(case, case.gpr[r2], (taken + 4).min(l2));
            match op {
                0xB2 => text.as_chunks::<4>().0.iter().any(|c| {
                    let c = u32::from_be_bytes(*c);
                    matches!(c, 0x80..=0x7FF | 0xDC00..=0xDCFF)
                }),
                0xB1 => {
                    // Hercules' character of a pair: the second and
                    // third bytes from the first half alone.
                    let mut i = 0;
                    let mut differs = false;
                    while i + 4 <= text.len() {
                        let (high, low) = (
                            u16::from_be_bytes([text[i], text[i + 1]]),
                            u16::from_be_bytes([text[i + 2], text[i + 3]]),
                        );
                        if matches!(high, 0xD800..=0xDBFF) {
                            differs |= low & 0x3FF != high & 0x3FF;
                            i += 4;
                        } else {
                            i += 2;
                        }
                    }
                    differs
                }
                _ => false,
            }
        }
        0xBE => {
            let (end, start) = (address(r1), address(r2));
            low(r1)
                || low(r2)
                || end.wrapping_add(1) & 0x00FF_FFFF == start
                || end.wrapping_sub(start) & 0x00FF_FFFE == 2 * 4096
        }
        0xBD | 0xBF => {
            if r1 & 1 != 0 {
                return false;
            }
            let length = case.gpr[r1 + 1];
            low(r1)
                || address(1) < 0x54
                || case.gpr[1] & 0x7 != 0
                || length == 0 && r2 != r1 && r2 != r1 + 1 && case.gpr[r2] != 0
        }
        _ => false,
    }
}

/// The last bytes of the operation codes X'ECxx' of the eight
/// compare-and-branch instructions: CRB, CLRB, CRJ, CLRJ, CIB, CLIB,
/// CIJ and CLIJ.
const COMPARE_AND_BRANCH: [u8; 8] = [0xF6, 0xF7, 0x76, 0x77, 0xFE, 0xFF, 0x7E, 0x7F];

/// The instructions of X'C4' and X'C6' with an operand relative to the
/// instruction: LLHRL, LHRL, STHRL, LRL, STRL, CHRL, CLHRL, CRL, CLRL
/// and PFDRL.
const RELATIVE_LONG: [(u8, u8); 10] = [
    (0xC4, 0x2),
    (0xC4, 0x5),
    (0xC4, 0x7),
    (0xC4, 0xD),
    (0xC4, 0xF),
    (0xC6, 0x5),
    (0xC6, 0x7),
    (0xC6, 0xD),
    (0xC6, 0xF),
    (0xC6, 0x2),
];

/// The second bytes of the operation codes X'E5xx' with an immediate
/// operand of 16 bits: MVHHI, MVHI, MVGHI, CHHSI, CHSI, CGHSI, CLHHSI,
/// CLFHSI and CLGHSI.
const STORAGE_IMMEDIATE: [u8; 9] = [0x44, 0x4C, 0x48, 0x54, 0x5C, 0x58, 0x55, 0x5D, 0x59];

/// The last bytes of the operation codes X'EBxx' of ASI, ALSI, AGSI and
/// ALGSI.
const ADD_TO_STORAGE: [u8; 4] = [0x6A, 0x6E, 0x7A, 0x7E];

/// EXECUTE RELATIVE LONG, on a machine that has it.
fn is_exrl(case: &Case) -> bool {
    case.facilities == X370 && case.insn[0] == 0xC6 && case.insn[1] & 0xF == 0
}

/// EXECUTE, or EXECUTE RELATIVE LONG on a machine that has it.
fn execute_type(case: &Case) -> bool {
    case.insn[0] == 0x44 || is_exrl(case)
}

/// One of the thirty-nine instructions of the general-instructions
/// extension, or EXECUTE RELATIVE LONG, at the address `at`. The
/// comparisons often have equal operands: the same register twice, an
/// immediate operand that is what R1 holds, or R1's value at the
/// storage operand. A storage operand is in the data area of `case`,
/// mostly, and a relative one mostly on a word boundary; what is added
/// to storage is often next to an overflow. EXECUTE RELATIVE LONG has
/// its target at [`EX_TARGET`], mostly.
fn gie_instruction(rng: &mut Rng, case: &mut Case, base_regs: &[u8], at: u32) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let reg = |rng: &mut Rng| base_regs[rng.below(base_regs.len() as u64) as usize];
    let r1 = usize::from(insn[1] >> 4);
    // A storage operand with a base: mostly in the data area.
    let based = |rng: &mut Rng, insn: &mut [u8; 6]| {
        if rng.below(4) != 0 {
            insn[2] = (reg(rng) << 4) | (rng.byte() & 0x01);
        }
    };
    // The high part of a displacement of 20 bits: mostly zero.
    let high = |rng: &mut Rng| match rng.below(8) {
        0 => 0x01,
        1 => 0xFF,
        2 => rng.byte(),
        _ => 0,
    };
    // Eight bytes that the instruction finds at its storage operand:
    // values at the limits, or what R1 holds.
    let operand = |rng: &mut Rng, own: u32| -> [u8; 8] {
        let word = |rng: &mut Rng| match rng.below(4) {
            0 => own,
            1 => rng.next() as u32,
            _ => interesting_value(rng),
        };
        let (high, low) = (word(rng), word(rng));
        (u64::from(high) << 32 | u64::from(low)).to_be_bytes()
    };
    match rng.below(40) {
        n @ 0..=7 => {
            insn[0] = 0xEC;
            insn[5] = COMPARE_AND_BRANCH[n as usize];
            if insn[5] & 0x08 == 0 {
                if rng.below(4) == 0 {
                    insn[1] = (insn[1] & 0xF0) | (insn[1] >> 4);
                }
            } else if rng.below(2) == 0 {
                insn[4] = case.gpr[r1] as u8;
            }
            if insn[5] & 0x80 != 0 {
                based(rng, &mut insn);
            }
        }
        n @ 8..=9 => {
            insn[0] = 0xB9;
            insn[1] = 0x72 + (n as u8 - 8);
            if rng.below(4) == 0 {
                insn[3] = (insn[3] & 0xF0) | (insn[3] >> 4);
            }
        }
        n @ 10..=11 => {
            insn[0] = 0xEC;
            insn[5] = 0x72 + (n as u8 - 10);
            if rng.below(2) == 0 {
                insn[2..4].copy_from_slice(&(case.gpr[r1] as u16).to_be_bytes());
            }
        }
        n @ 12..=21 => {
            let (first, ext) = RELATIVE_LONG[n as usize - 12];
            insn[0] = first;
            insn[1] = (insn[1] & 0xF0) | ext;
            if rng.below(8) != 0 {
                let mut offset = rng.below(DATA_LEN as u64 - 8) as u32 & !1;
                if rng.below(8) != 0 {
                    offset &= !3;
                }
                let address = DATA + offset;
                insn[2..6].copy_from_slice(&(address.wrapping_sub(at) / 2).to_be_bytes());
                if rng.below(2) == 0 {
                    let bytes = operand(rng, case.gpr[r1]);
                    place(&mut case.data, address, &bytes[4..]);
                }
            }
        }
        22 => {
            insn[0] = 0xE3;
            insn[5] = 0x36;
            based(rng, &mut insn);
            insn[4] = high(rng);
        }
        23 => {
            insn[0] = 0xC2;
            insn[1] = (insn[1] & 0xF0) | 0x1;
            if rng.below(2) == 0 {
                insn[2..6].copy_from_slice(&interesting_value(rng).to_be_bytes());
            }
        }
        n @ 24..=25 => {
            insn[0] = 0xE3;
            insn[5] = if n == 24 { 0x5C } else { 0x7C };
            if rng.below(4) != 0 {
                insn[1] = (insn[1] & 0xF0) | if rng.below(2) == 0 { 0 } else { reg(rng) };
            }
            based(rng, &mut insn);
            insn[4] = high(rng);
            if rng.below(2) == 0 {
                let (address, _) = operand_windows(&insn, &case.gpr)[0];
                let bytes = operand(rng, case.gpr[r1 | 1]);
                place(&mut case.data, address, &bytes[4..]);
            }
        }
        n @ 26..=34 => {
            insn[0] = 0xE5;
            insn[1] = STORAGE_IMMEDIATE[n as usize - 26];
            based(rng, &mut insn);
            match rng.below(8) {
                0 => insn[4..6].copy_from_slice(&[0, 0]),
                1 => insn[4..6].copy_from_slice(&[0xFF, 0xFF]),
                2 => insn[4..6].copy_from_slice(&[0x80, 0x00]),
                _ => {}
            }
            // A comparison: often the immediate operand, with its sign
            // or with zeros on its left, is what the storage has.
            if insn[1] >= 0x50 && rng.below(2) == 0 {
                let (address, _) = operand_windows(&insn, &case.gpr)[0];
                let i2 = u16::from_be_bytes([insn[4], insn[5]]);
                let value = if insn[1] & 0x01 != 0 || rng.below(4) == 0 {
                    u64::from(i2)
                } else {
                    i64::from(i2 as i16) as u64
                };
                let length = match insn[1] & 0x0C {
                    0x04 => 2,
                    0x0C => 4,
                    _ => 8,
                };
                place(&mut case.data, address, &value.to_be_bytes()[8 - length..]);
            }
        }
        n @ 35..=38 => {
            insn[0] = 0xEB;
            insn[5] = ADD_TO_STORAGE[n as usize - 35];
            based(rng, &mut insn);
            insn[4] = high(rng);
            match rng.below(8) {
                0 => insn[1] = 0x01,
                1 => insn[1] = 0xFF,
                2 => insn[1] = 0x80,
                3 => insn[1] = 0x7F,
                4 => insn[1] = 0,
                _ => {}
            }
            if rng.below(2) == 0 {
                let (address, _) = operand_windows(&insn, &case.gpr)[0];
                let bytes = operand(rng, 0x7FFF_FFFF);
                let length = if insn[5] & 0x10 != 0 { 8 } else { 4 };
                place(&mut case.data, address, &bytes[8 - length..]);
            }
        }
        _ => {
            insn[0] = 0xC6;
            insn[1] &= 0xF0;
            if rng.below(8) != 0 {
                let i2 = (EX_TARGET as u32).wrapping_sub(at) / 2;
                insn[2..6].copy_from_slice(&i2.to_be_bytes());
            }
        }
    }
    insn
}

/// A case of [`generate`] with one of the thirty-nine instructions of
/// the general-instructions extension or EXECUTE RELATIVE LONG in the
/// place of its instruction, one in eight by EXECUTE, and with the
/// facilities beyond S/370 installed. The target of EXECUTE RELATIVE
/// LONG is one of them too, or what [`generate`] has for EXECUTE.
/// EXECUTE ORs a byte of R1 into the target's second byte: that may
/// make another instruction of the same first byte, or a code that is
/// none on both machines; not for X'B9', where it would make another
/// operation code, among them ones of Hercules' option that Ferrite
/// does not have yet.
fn generate_x370_gie(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let regs = [10, 11, 12, 13];
    if rng.below(8) == 0 {
        let insn = gie_instruction(rng, &mut case, &regs, EX_TARGET as u32);
        let r1 = if insn[0] == 0xB9 {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = gie_instruction(rng, &mut case, &regs, CODE as u32);
        if (case.insn[0], case.insn[1] & 0xF) == (0xC6, 0) && rng.below(2) == 0 {
            case.ex_target = gie_instruction(rng, &mut case, &regs, EX_TARGET as u32);
            // A byte of R1 makes of X'B9' what Ferrite may not have yet.
            if case.ex_target[0] == 0xB9 {
                case.insn[1] = 0;
            }
        }
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with one of the N3 instructions in the place
/// of its instruction, one in eight by EXECUTE, and with the facilities
/// beyond S/370 installed.
fn generate_x370_n3(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = n3_instruction(rng, &[10, 11, 12, 13]);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: not for
        // X'B9' and X'C0', where that makes another operation code,
        // among them ones of Hercules' option that Ferrite does not have
        // yet.
        let r1 = if matches!(insn[0], 0xB9 | 0xC0) {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// EXTRACT PSW with a second operand: ESA/390 places bit 32 of the PSW
/// in its bit 0 and zeros in the rest, "instead of an instruction
/// address" (SA22-7201-08, p. 7-76); Hercules places the whole second
/// word of the System/370 PSW there, with the instruction address (H56).
fn epsw_second_operand(case: &Case) -> bool {
    executed(case).is_some_and(|t| (t[0], t[1]) == (0xB9, 0x8D) && t[3] & 0xF != 0)
        && case.facilities == X370
}

/// An instruction whose fetch an access exception prohibits, at an
/// address in PER's storage area with the instruction-fetching event on:
/// the event "is not indicated when an access exception prohibits access
/// to the first halfword of the instruction" (GA22-7000-10, p. 4-20,
/// rule 1; the figure on p. 4-22 has No), by whatever path the CPU
/// comes to the instruction. Hercules indicates it, with the
/// interruption codes X'0084', X'0085', X'0090' and X'0091', for the
/// instruction that a case's instruction leads to, by a branch, in
/// sequence or by a new PSW; not for the case's own, which follows the
/// shim's setting of the state (H57). Found by what Ferrite does.
fn prohibited_fetch_in_the_area(case: &Case) -> bool {
    if per_events(case) & 0x4 == 0 {
        return false;
    }
    let (mut cpu, mem) = setup(case);
    for round in 0..2 {
        let (psw, ia) = (cpu.psw, cpu.psw.address);
        let event = psw.ec && psw.system_mask & 0x40 != 0 && cpu.cr[9] & 0x4000_0000 != 0;
        let (start, end) = (cpu.cr[10] & 0x00FF_FFFF, cpu.cr[11] & 0x00FF_FFFF);
        let in_area = if start <= end {
            (start..=end).contains(&ia)
        } else {
            ia >= start || ia <= end
        };
        let Ok(taken) = cpu.settle(&mem) else {
            return false;
        };
        if round == 1 && taken > 0 && event && in_area {
            // The program interruption of the fetch: its code is an
            // access exception's, its old PSW has the instruction's
            // address, advanced by the length stored at 141 unless a
            // segment- or page-translation exception nullifies (p. 6-8).
            let advanced = match mem.read_u16(142).unwrap_or(0) {
                0x04 | 0x05 | 0x12 => u32::from(mem.read_u8(141).unwrap_or(0)),
                0x10 | 0x11 => 0,
                _ => return false,
            };
            let old = mem.read_u32(44).unwrap_or(0);
            return (ia + advanced) & 0x00FF_FFFF == old & 0x00FF_FFFF;
        }
        cpu.step(&mem);
    }
    false
}

/// A case of [`generate`] with one of the instructions beyond S/370 in
/// the place of its instruction, one in eight by EXECUTE, and with their
/// facilities installed.
fn generate_x370(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = x370_instruction(rng, &[10, 11, 12, 13]);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: not for
        // X'B2', where that makes another instruction, among them ones of
        // Hercules' option that Ferrite does not have yet.
        let r1 = if insn[0] == 0xB2 {
            0
        } else {
            rng.below(16) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// A case of [`generate`] with IPM or DXR in the place of its
/// instruction, one in eight by EXECUTE, and with their facility alone:
/// for the oracle without Hercules' option, which has the two as 370-XA
/// defines them.
fn generate_ipm_dxr(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    if rng.below(4) == 0 {
        insn[..2].copy_from_slice(&[0xB2, 0x22]);
    } else {
        insn[..2].copy_from_slice(&[0xB2, 0x2D]);
        // Mostly the register pairs 0 and 4.
        if rng.below(4) != 0 {
            insn[3] &= 0x44;
        }
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = IPM_DXR;
    case
}

/// An address for a storage operand of [`storage_instruction`]'s
/// instructions: in the data area, often shortly before or at the start
/// of a block of 2K bytes, where an execution ends; sometimes with ones
/// in bits 0-7, which are no part of an address.
fn data_address(rng: &mut Rng) -> u32 {
    let a = match rng.below(4) {
        0 => DATA + 0x800 * (1 + rng.below(3) as u32) - 1 - rng.below(0x120) as u32,
        1 => DATA + 0x800 * rng.below(4) as u32 + rng.below(8) as u32,
        _ => DATA + rng.below(DATA_LEN as u64 - 0x100) as u32,
    };
    if rng.below(4) == 0 {
        a | u32::from(rng.byte()) << 24
    } else {
        a
    }
}

/// A length for such an operand: mostly short, sometimes zero, around
/// the amounts that end an execution, or very large.
fn data_length(rng: &mut Rng) -> u32 {
    match rng.below(10) {
        0 => 0,
        1 => rng.below(5) as u32,
        2 => 0x6F0 + rng.below(0x220) as u32,
        3 => [0xFFFF_FFFF, 0x8000_0000, 0x1000, 0x800, 0x700][rng.below(5) as usize],
        _ => rng.below(300) as u32,
    }
}

/// A pair of even registers for the operands with an address and a
/// length, different ones; rarely any registers.
fn register_pairs(rng: &mut Rng) -> (u8, u8) {
    if rng.below(16) == 0 {
        return (rng.byte() & 0xF, rng.byte() & 0xF);
    }
    const EVEN: [u8; 6] = [2, 4, 6, 8, 10, 12];
    let a = rng.below(6) as usize;
    let b = (a + 1 + rng.below(5) as usize) % 6;
    (EVEN[a], EVEN[b])
}

/// Bytes that look like UTF-8: characters of one to four bytes, with
/// bytes that cannot begin a character and wrong continuation bytes
/// among them.
fn utf8_like(rng: &mut Rng, characters: usize) -> Vec<u8> {
    let mut v = Vec::new();
    let cont = |rng: &mut Rng| {
        if rng.below(8) == 0 {
            rng.byte()
        } else {
            0x80 | (rng.byte() & 0x3F)
        }
    };
    for _ in 0..characters {
        match rng.below(12) {
            0..=3 => v.push(rng.byte() & 0x7F),
            4 | 5 => v.extend([0xC0 | (rng.byte() & 0x1F), cont(rng)]),
            6 | 7 => v.extend([0xE0 | (rng.byte() & 0x0F), cont(rng), cont(rng)]),
            8 | 9 => v.extend([0xF0 | (rng.byte() & 0x07), cont(rng), cont(rng), cont(rng)]),
            10 => v.push(if rng.below(2) == 0 {
                0x80 | (rng.byte() & 0x3F)
            } else {
                0xF8 | (rng.byte() & 0x07)
            }),
            _ => v.push(rng.byte()),
        }
    }
    v
}

/// Two-byte Unicode characters of every range, with surrogate pairs and
/// surrogates alone.
fn unicode_like(rng: &mut Rng, characters: usize) -> Vec<u8> {
    let mut v = Vec::new();
    for _ in 0..characters {
        let unit = match rng.below(8) {
            0 | 1 => rng.below(0x80) as u16,
            2 => 0x80 + rng.below(0x780) as u16,
            3 => 0x800 + rng.below(0xD000) as u16,
            4 | 5 => {
                v.extend((0xD800 + rng.below(0x400) as u16).to_be_bytes());
                if rng.below(4) == 0 {
                    rng.next() as u16
                } else {
                    0xDC00 + rng.below(0x400) as u16
                }
            }
            6 => 0xDC00 + rng.below(0x400) as u16,
            _ => rng.next() as u16,
        };
        v.extend(unit.to_be_bytes());
    }
    v
}

/// One of the nine instructions with storage operands of any length,
/// with operands in the data area of `case`, whose registers and data
/// it sets: strings with their ending character, equal stretches for
/// the comparisons, pairs of address and length, and text for the
/// conversions.
fn storage_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    // Any registers but 0 for the string instructions' addresses, rarely
    // any at all.
    let (s1, s2) = if rng.below(16) == 0 {
        (rng.byte() & 0xF, rng.byte() & 0xF)
    } else {
        let a = 1 + rng.below(15) as u8;
        (a, 1 + (a + rng.below(14) as u8) % 15)
    };
    let (p1, p2) = register_pairs(rng);
    let (a1, a2) = (data_address(rng), data_address(rng));
    let character = if rng.below(4) == 0 {
        rng.byte()
    } else {
        case.data[(a2 & 0xFFFF) as usize % DATA_LEN]
    };
    // General register 0 of the string instructions: the character, and
    // rarely ones in the bits that must be zeros.
    let gr0 = if rng.below(16) == 0 {
        rng.next() as u32
    } else {
        u32::from(character)
    };
    let stretch = rng.below(700) as usize;
    let copy = |data: &mut Vec<u8>, to: u32, from: u32, n: usize| {
        let (to, from) = ((to & 0xFFFF) as usize, (from & 0xFFFF) as usize);
        let (to, from) = (to - DATA as usize, from - DATA as usize);
        let n = n.min(DATA_LEN - to).min(DATA_LEN - from);
        let bytes = data[from..from + n].to_vec();
        data[to..to + n].copy_from_slice(&bytes);
    };
    let set_pair = |gpr: &mut [u32; 16], r: u8, a: u32, l: u32| {
        gpr[usize::from(r)] = a;
        gpr[usize::from(r | 1)] = l;
    };
    match rng.below(14) {
        // CLST: often an equal stretch, the ending character in it or
        // after it.
        0 | 1 => {
            insn[..4].copy_from_slice(&[0xB2, 0x5D, rng.byte(), s1 << 4 | s2]);
            case.gpr[usize::from(s1)] = a1;
            case.gpr[usize::from(s2)] = a2;
            case.gpr[0] = gr0;
            if rng.below(3) != 0 {
                copy(&mut case.data, a1, a2, stretch);
            }
            for a in [a1, a2] {
                if rng.below(2) == 0 {
                    place(
                        &mut case.data,
                        (a & 0xFFFF) + rng.below(stretch as u64 + 4) as u32,
                        &[character],
                    );
                }
            }
        }
        // MVST
        2 | 3 => {
            insn[..4].copy_from_slice(&[0xB2, 0x55, rng.byte(), s1 << 4 | s2]);
            case.gpr[usize::from(s1)] = a1;
            case.gpr[usize::from(s2)] = a2;
            case.gpr[0] = gr0;
            if rng.below(4) != 0 {
                place(
                    &mut case.data,
                    (a2 & 0xFFFF) + rng.below(stretch as u64 + 1) as u32,
                    &[character],
                );
            }
        }
        // SRST: the end mostly after the start.
        4 => {
            insn[..4].copy_from_slice(&[0xB2, 0x5E, rng.byte(), s1 << 4 | s2]);
            case.gpr[usize::from(s2)] = a2;
            case.gpr[usize::from(s1)] = match rng.below(8) {
                0 => a1,
                1 => a2,
                _ => a2.wrapping_add(rng.below(700) as u32),
            };
            case.gpr[0] = gr0;
        }
        // CLCLE and MVCLE: the padding byte from a displacement, rarely
        // from a register too.
        5..=8 => {
            let compare = rng.below(2) == 0;
            let (l1, l3) = (data_length(rng), data_length(rng));
            insn[0] = if compare { 0xA9 } else { 0xA8 };
            insn[1] = p1 << 4 | p2;
            if rng.below(8) != 0 {
                insn[2] &= 0x0F;
            }
            set_pair(&mut case.gpr, p1, a1, l1);
            set_pair(
                &mut case.gpr,
                p2,
                a2,
                if rng.below(4) == 0 { l1 } else { l3 },
            );
            if compare && rng.below(4) != 0 {
                copy(&mut case.data, a1, a2, 0x200 + 3 * stretch);
            }
        }
        // CKSM: R1 any register, mostly not one of the pair.
        9 => {
            let r1 = if rng.below(8) == 0 {
                rng.byte() & 0xF
            } else {
                p2 | 1
            };
            insn[..4].copy_from_slice(&[0xB2, 0x41, rng.byte(), r1 << 4 | p1]);
            set_pair(&mut case.gpr, p1, a1, data_length(rng));
        }
        // TRE: the table mostly in the data area, the test byte one of
        // the operand's bytes or any.
        10 | 11 => {
            insn[..4].copy_from_slice(&[0xB2, 0xA5, rng.byte(), p1 << 4 | s2]);
            set_pair(&mut case.gpr, p1, a1, data_length(rng));
            if s2 != p1 && s2 != p1 | 1 {
                case.gpr[usize::from(s2)] = if rng.below(8) == 0 {
                    rng.next() as u32
                } else {
                    a2
                };
            }
            let test = case.data[((a1 & 0xFFFF) as usize + rng.below(40) as usize) % DATA_LEN];
            case.gpr[0] = (rng.next() as u32 & 0xFFFF_FF00)
                | u32::from(if rng.below(2) == 0 { test } else { character });
        }
        // CUUTF and CUTFU: text at the second operand, whose length ends
        // it, cuts its last character or is any; room for all of it, for
        // a part or for nothing.
        _ => {
            let to_utf8 = rng.below(2) == 0;
            let characters = rng.below(40) as usize;
            let text = if to_utf8 {
                unicode_like(rng, characters)
            } else {
                utf8_like(rng, characters)
            };
            insn[..4].copy_from_slice(&[
                0xB2,
                if to_utf8 { 0xA6 } else { 0xA7 },
                rng.byte(),
                p1 << 4 | p2,
            ]);
            place(&mut case.data, a2 & 0xFFFF, &text);
            let l2 = match rng.below(8) {
                0 => text.len().saturating_sub(1 + rng.below(3) as usize) as u32,
                1 => data_length(rng),
                _ => text.len() as u32,
            };
            let l1 = match rng.below(8) {
                0 => 0,
                1 | 2 => rng.below(2 * text.len() as u64 + 2) as u32,
                3 => data_length(rng),
                _ => 4 * text.len() as u32 + rng.below(8) as u32,
            };
            set_pair(&mut case.gpr, p1, a1, l1);
            set_pair(&mut case.gpr, p2, a2, l2);
        }
    }
    insn
}

/// A case of [`generate`] with one of [`storage_instruction`]'s nine
/// instructions in the place of its instruction, one in eight by
/// EXECUTE, and with the facilities beyond S/370 installed.
fn generate_x370_storage(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = storage_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: for
        // X'B2' that makes another instruction, so not there; for CLCLE
        // and MVCLE it changes the registers.
        let r1 = if insn[0] == 0xB2 || rng.below(2) == 0 {
            0
        } else {
            1 + rng.below(8) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// An address for an operand of extended-translation facility 2: in the
/// data area, often shortly before the multiple of 4K bytes in it,
/// where an execution ends; sometimes with ones in bits 0-7, which are
/// no part of an address.
fn etf2_address(rng: &mut Rng) -> u32 {
    let a = match rng.below(4) {
        0 => DATA + 0x1000 - 1 - rng.below(0x200) as u32,
        1 => DATA + 0x1000 * rng.below(2) as u32 + rng.below(8) as u32,
        _ => DATA + rng.below(DATA_LEN as u64 - 0x100) as u32,
    };
    if rng.below(4) == 0 {
        a | u32::from(rng.byte()) << 24
    } else {
        a
    }
}

/// A length for such an operand: mostly short, sometimes zero, as long
/// as the way to the multiple of 4K bytes, or very large.
fn etf2_length(rng: &mut Rng) -> u32 {
    match rng.below(10) {
        0 => 0,
        1 => rng.below(6) as u32,
        2 => 0x300 + rng.below(0x400) as u32,
        3 => [0xFFFF_FFFE, 0x8000_0000, 0x1000, 0x2000, 0xFFFF_FFFF][rng.below(5) as usize],
        _ => rng.below(400) as u32,
    }
}

/// One of the eleven instructions of extended-translation facility 2
/// with operands in the data area of `case`, whose registers and data it
/// sets: a table and a test character for the translates, pairs of
/// address and length with equal stretches for MVCLU and CLCLU, and
/// packed numbers for TP.
fn etf2_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let (p1, p2) = register_pairs(rng);
    let (a1, a2) = (etf2_address(rng), etf2_address(rng));
    let offset = |a: u32| ((a & 0xFFFF) - DATA) as usize;
    let base = |rng: &mut Rng| [10u8, 11, 12, 13][rng.below(4) as usize];
    match rng.below(16) {
        // The translates: R2 mostly a register that is none of the pair,
        // of general registers 0 and 1.
        0..=5 => {
            let k = rng.below(4) as u8;
            let (from_two, to_two) = (k & 2 == 0, k & 1 == 0);
            let r2 = if rng.below(16) == 0 {
                rng.byte() & 0xF
            } else {
                let others: Vec<u8> = (2..16).filter(|r| r & 0xE != p1 & 0xE).collect();
                others[rng.below(others.len() as u64) as usize]
            };
            let m3 = match rng.below(4) {
                0 => 1,
                1 => rng.byte() & 0xF,
                _ => 0,
            };
            insn[..4].copy_from_slice(&[
                0xB9,
                0x90 + k,
                m3 << 4 | (rng.byte() & 0xF),
                p1 << 4 | r2,
            ]);
            let mut length = etf2_length(rng);
            if from_two && rng.below(16) != 0 {
                length &= !1;
            }
            case.gpr[usize::from(p1)] = a1;
            case.gpr[usize::from(p1 | 1)] = length;
            case.gpr[usize::from(r2)] = a2;
            // The table in the data area, mostly on a doubleword
            // boundary.
            let table = DATA + (rng.below(DATA_LEN as u64 - 0x800) as u32 & !7);
            case.gpr[1] = match rng.below(16) {
                0 => rng.next() as u32,
                1 | 2 => table | rng.below(8) as u32 | u32::from(rng.byte()) << 24,
                _ => table,
            };
            // Arguments of two bytes mostly small, so that their function
            // characters are in the data area.
            if from_two && rng.below(4) != 0 {
                let from = offset(a2);
                for pair in case.data[from..(from + 0x600).min(DATA_LEN)]
                    .as_chunks_mut::<2>()
                    .0
                {
                    pair[0] = rng.below(2) as u8;
                }
            }
            // The test character: the function character of one of the
            // first arguments, or any.
            let at = offset(a2) + rng.below(40) as usize * if from_two { 2 } else { 1 };
            let argument = if at + 1 >= DATA_LEN {
                0
            } else if from_two {
                usize::from(u16::from_be_bytes([case.data[at], case.data[at + 1]]))
            } else {
                usize::from(case.data[at])
            };
            let entry = (table - DATA) as usize + argument * if to_two { 2 } else { 1 };
            case.gpr[0] = if rng.below(3) == 0 || entry + 1 >= DATA_LEN {
                rng.next() as u32
            } else {
                (rng.next() as u32 & 0xFFFF_0000)
                    | u32::from(u16::from_be_bytes([case.data[entry], case.data[entry + 1]]))
                        >> if to_two { 0 } else { 8 }
            };
        }
        // MVCLU and CLCLU: the padding character from a displacement,
        // rarely from a register too; lengths mostly even.
        6..=10 => {
            let compare = rng.below(2) == 0;
            let (mut l1, mut l3) = (etf2_length(rng), etf2_length(rng));
            if rng.below(16) != 0 {
                l1 &= !1;
                l3 &= !1;
            }
            insn[0] = 0xEB;
            insn[1] = p1 << 4 | p2;
            if rng.below(8) != 0 {
                insn[2] &= 0x0F;
            }
            if rng.below(4) != 0 {
                insn[4] = 0;
            }
            insn[5] = if compare { 0x8F } else { 0x8E };
            case.gpr[usize::from(p1)] = a1;
            case.gpr[usize::from(p1 | 1)] = l1;
            case.gpr[usize::from(p2)] = a2;
            case.gpr[usize::from(p2 | 1)] = if rng.below(4) == 0 { l1 } else { l3 };
            if compare && rng.below(4) != 0 {
                let (to, from) = (offset(a1), offset(a2));
                let n = (0x200 + rng.below(0x800) as usize)
                    .min(DATA_LEN - to)
                    .min(DATA_LEN - from);
                let bytes = case.data[from..from + n].to_vec();
                case.data[to..to + n].copy_from_slice(&bytes);
            }
            // The operands, or one of them, filled with the padding
            // character of a displacement alone: the comparison goes on
            // into the padding.
            if compare && insn[2] & 0xF0 == 0 && rng.below(3) == 0 {
                let pad = [insn[4] << 4 | insn[2] & 0xF, insn[3]];
                for a in [a1, a2] {
                    if rng.below(3) != 0 {
                        let from = offset(a);
                        for pair in case.data[from..(from + 0x300).min(DATA_LEN)]
                            .as_chunks_mut::<2>()
                            .0
                        {
                            *pair = pad;
                        }
                    }
                }
            }
        }
        // PKU, UNPKU, PKA and UNPKA: the length mostly one that the
        // instruction allows.
        k @ 11..=14 => {
            insn[0] = [0xE1, 0xE2, 0xE9, 0xEA][k as usize - 11];
            let unicode = insn[0] < 0xE8;
            insn[1] = match rng.below(8) {
                0 => rng.byte(),
                _ if unicode => rng.below(32) as u8 * 2 + 1,
                _ => rng.below(32) as u8,
            };
            if rng.below(8) != 0 {
                insn[2] = base(rng) << 4 | (rng.byte() & 0x01);
                insn[4] = base(rng) << 4 | (rng.byte() & 0x01);
            }
        }
        // TP: often a valid packed number at its operand.
        _ => {
            insn[0] = 0xEB;
            insn[5] = 0xC0;
            if rng.below(8) != 0 {
                insn[2] = base(rng) << 4 | (rng.byte() & 0x01);
            }
            if rng.below(2) == 0 {
                let b = usize::from(insn[2] >> 4);
                let d = u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]);
                let address = if b == 0 {
                    d
                } else {
                    case.gpr[b].wrapping_add(d)
                };
                let number = packed(rng, usize::from(insn[1] >> 4) + 1);
                place(&mut case.data, address & 0x00FF_FFFF, &number);
            }
        }
    }
    insn
}

/// A case of [`generate`] with one of the eleven instructions of
/// extended-translation facility 2 in the place of its instruction, one
/// in eight by EXECUTE, and with the facilities beyond S/370 installed.
fn generate_x370_etf2(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = etf2_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        // EXECUTE ORs a byte of R1 into the target's second byte: for
        // X'B9' that makes another instruction, so not there; for the
        // others it changes the registers or the length.
        let r1 = if insn[0] == 0xB9 || rng.below(2) == 0 {
            0
        } else {
            1 + rng.below(8) as u8
        };
        case.insn = [0x44, r1 << 4, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// The instruction of extended-translation facility 2 that a case
/// executes, by its operation code: the two bytes of the translates,
/// X'EB' with the sixth byte for MVCLU, CLCLU and TP, and the first byte
/// with zeros for PKU, UNPKU, PKA and UNPKA.
fn etf2_executed(case: &Case) -> Option<([u8; 6], u16)> {
    let t = executed(case)?;
    let op = match (t[0], t[1], t[5]) {
        (0xB9, 0x90..=0x93, _) => 0xB900 | u16::from(t[1]),
        (0xEB, _, 0x8E | 0x8F | 0xC0) => 0xEB00 | u16::from(t[5]),
        (0xE1 | 0xE2 | 0xE9 | 0xEA, _, _) => u16::from(t[0]) << 8,
        _ => return None,
    };
    (case.facilities == X370).then_some((t, op))
}

/// What the manual calls unpredictable for the instructions of
/// extended-translation facility 2, and operands where the two machines
/// differ of themselves; such cases are skipped.
///
/// - The translates with R1 the same register as R2 or its pair's
///   second, with R1 or R2 register 0, or with R2 register 1
///   (SA22-7832-12, p. 7-422).
/// - An operand in low storage may hold the interval timer.
fn etf2_deviation(case: &Case) -> bool {
    let Some((t, op)) = etf2_executed(case) else {
        return false;
    };
    let low = |r: usize| case.gpr[r] & 0x00FF_FFFF < 0x54;
    match op {
        0xB990..=0xB993 => {
            let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
            r1 == 0 || r2 < 2 || r2 == r1 || r2 == r1 | 1 || low(r1) || low(r2) || low(1)
        }
        0xEB8E | 0xEB8F => {
            let (r1, r3) = (usize::from(t[1] >> 4), usize::from(t[1] & 0xF));
            low(r1) || low(r3)
        }
        _ => false,
    }
}

/// A translate, MVCLU, CUUTF or CUTFU that Ferrite ends with condition
/// code 3 before a character whose access fails, after it has processed
/// others. None of them is interruptible, "each execution is considered
/// the execution of one unit of operation" (SA22-7201-08, p. 5-19), and
/// an exception that nullifies or suppresses leaves "all operand
/// parameters and result locations ... unchanged" (p. 5-17). Hercules
/// takes the interruption there with the characters before it stored,
/// and for the translates and the conversions with the registers
/// advanced, as if the instruction were interruptible (H58). Where the
/// exception terminates the operation, Ferrite does as Hercules does,
/// and the case is compared.
///
/// Found by what Ferrite leaves: condition code 3 where no amount of an
/// execution ends, which is a multiple of 4K bytes of an operand's
/// address for the translates and MVCLU, and 4096 characters for the
/// conversions.
fn ended_before_a_failing_access(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if case.facilities != X370 {
        return false;
    }
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).unwrap() > 0 {
        return false;
    }
    // Without PER, whose interruption would hide how the instruction
    // ended.
    if cpu.psw.ec {
        cpu.psw.system_mask &= !0x40;
    }
    let before = cpu.gpr.clone();
    if cpu.step(&mem) != Step::Executed || cpu.psw.cc != 3 {
        return false;
    }
    let after = cpu.gpr.clone();
    let at_4k = |r: u8, within: u32| after[usize::from(r)] & 0xFFF < within;
    let consumed = |r: u8| {
        let r = usize::from(r | 1);
        before[r].wrapping_sub(after[r])
    };
    match (t[0], t[1], t[5]) {
        (0xB9, 0x90..=0x93, _) => !at_4k(t[3] >> 4, 1) && !at_4k(t[3] & 0xF, 1),
        (0xEB, _, 0x8E) => !at_4k(t[1] >> 4, 2) && !at_4k(t[1] & 0xF, 2),
        (0xB2, 0xA6, _) => consumed(t[3] & 0xF) < 2 * 4096,
        (0xB2, 0xA7, _) => consumed(t[3] & 0xF) < 4096,
        // The conversions of extended-translation facility 3 end an
        // execution when 4096 bytes of the second operand are
        // processed.
        (0xB9, 0xB0..=0xB3, _) => consumed(t[3] & 0xF) < 4096,
        _ => false,
    }
}

/// A length for an operand of CUSE: mostly short, sometimes zero, long
/// enough to run through blocks of the data area, or negative.
fn substring_operand_length(rng: &mut Rng) -> u32 {
    match rng.below(12) {
        0 => 0,
        1 => 0x300 + rng.below(0x500) as u32,
        2 => [0x1000, 0x1800, 0x8000_0000, 0xFFFF_FFFF, 0x7FFF_FFFF][rng.below(5) as usize],
        _ => rng.below(64) as u32,
    }
}

/// One of the three interruptible instructions, UPDATE TREE, COMPARE
/// AND FORM CODEWORD and COMPARE UNTIL SUBSTRING EQUAL, with operands
/// in the data area of `case`, whose registers and data it sets: a tree
/// with nodes that are lower than, equal to or higher than the key on
/// the path from the index; two operands that are equal up to some
/// halfword; two operands with equal stretches.
fn interruptible_instruction(rng: &mut Rng, case: &mut Case) -> [u8; 6] {
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let offset = |a: u32| ((a & 0xFFFF) - DATA) as usize;
    // A value that should be a multiple of `of`, a power of two: rarely
    // it is none.
    let aligned = |rng: &mut Rng, value: u32, of: u32| {
        if rng.below(24) == 0 {
            value | (1 + rng.below(u64::from(of) - 1) as u32)
        } else {
            value & !(of - 1)
        }
    };
    let high = |rng: &mut Rng, value: u32| {
        if rng.below(4) == 0 {
            value | u32::from(rng.byte()) << 24
        } else {
            value
        }
    };
    match rng.below(16) {
        // UPT: the base in the data area; the index of a node in it,
        // rarely one beyond storage or with ones on the left of the
        // address.
        0..=4 => {
            insn[..2].copy_from_slice(&[0x01, 0x02]);
            let base = DATA + rng.below(0x1800) as u32;
            let base = aligned(rng, base, 8);
            let index = match rng.below(16) {
                0 => 0,
                1 => 0x0020_0000 | (8 * rng.below(0x100) as u32),
                2 => 0x8000_0000 | (8 * rng.below(0x100) as u32),
                _ => 8 * rng.below(0x100) as u32,
            };
            let mut key = interesting_value(rng);
            if rng.below(8) != 0 {
                key &= 0x7FFF_FFFF;
            }
            case.gpr[0] = key;
            case.gpr[4] = high(rng, base);
            case.gpr[5] = aligned(rng, index, 8);
            let mut i = index;
            loop {
                i = (i >> 1) & !4;
                if i & 0x00FF_FFF8 == 0 {
                    break;
                }
                let first = match rng.below(10) {
                    0..=3 => key.saturating_sub(1 + rng.below(4) as u32),
                    4..=6 => key.saturating_add(1 + rng.below(4) as u32),
                    7 => key,
                    8 => key | 0x8000_0000,
                    _ => continue,
                };
                place(
                    &mut case.data,
                    base.wrapping_add(i) & 0x00FF_FFFF,
                    &first.to_be_bytes(),
                );
            }
        }
        // CFC: the index limit and the operand-control bit mostly from a
        // displacement alone; the operands equal for some halfwords.
        5..=9 => {
            insn[..2].copy_from_slice(&[0xB2, 0x1A]);
            if rng.below(8) != 0 {
                insn[2] &= 0x0F;
                if rng.below(4) != 0 {
                    insn[2] = 0;
                }
            }
            let (a1, a3) = (
                DATA + rng.below(0x1F00) as u32,
                DATA + rng.below(0x1F00) as u32,
            );
            let (a1, a3) = (aligned(rng, a1, 2), aligned(rng, a3, 2));
            let index = match rng.below(8) {
                0 => rng.next() as u32,
                1 => u32::from(insn[3]) + 2,
                _ => 2 * rng.below(8) as u32,
            };
            case.gpr[1] = high(rng, a1);
            case.gpr[3] = high(rng, a3);
            case.gpr[2] = aligned(rng, index, 2);
            if rng.below(8) != 0 {
                let (to, from) = (offset(a1), offset(a3));
                let n = (2 * rng.below(0x90) as usize)
                    .min(DATA_LEN - to)
                    .min(DATA_LEN - from);
                let bytes = case.data[from..from + n].to_vec();
                case.data[to..to + n].copy_from_slice(&bytes);
            }
        }
        // CUSE: the lengths mostly the same, the substring length mostly
        // small, and stretches of the second operand in the first.
        _ => {
            let (p1, p2) = register_pairs(rng);
            insn[..2].copy_from_slice(&[0xB2, 0x57]);
            insn[3] = p1 << 4 | p2;
            let (a1, a2) = (etf2_address(rng), etf2_address(rng));
            let l1 = substring_operand_length(rng);
            let l2 = if rng.below(4) == 0 {
                substring_operand_length(rng)
            } else {
                l1
            };
            let substring = match rng.below(8) {
                0 => 0,
                1 => 255,
                2 => u32::from(rng.byte()),
                _ => 1 + rng.below(6) as u32,
            };
            case.gpr[0] = rng.next() as u32 & 0xFFFF_FF00 | substring;
            let (p1, p2) = (usize::from(p1), usize::from(p2));
            case.gpr[p1] = a1;
            case.gpr[p1 | 1] = l1;
            case.gpr[p2] = a2;
            case.gpr[p2 | 1] = l2;
            let (to, from) = (offset(a1), offset(a2));
            for _ in 0..rng.below(3) {
                let at = rng.below(u64::from(l1.min(l2).min(0x700)) + 1) as usize;
                let n = (1 + rng.below(12) as usize)
                    .min(DATA_LEN.saturating_sub(to + at))
                    .min(DATA_LEN.saturating_sub(from + at));
                if n != 0 {
                    let bytes = case.data[from + at..from + at + n].to_vec();
                    case.data[to + at..to + at + n].copy_from_slice(&bytes);
                }
            }
        }
    }
    insn
}

/// A case of [`generate`] with UPT, CFC or CUSE in the place of its
/// instruction, one in eight by EXECUTE, and with the facilities beyond
/// S/370 installed. EXECUTE's R1 is 0: a byte ORed into the second byte
/// of these makes another instruction.
fn generate_x370_interruptible(rng: &mut Rng) -> Case {
    let mut case = generate(rng);
    let insn = interruptible_instruction(rng, &mut case);
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// UPT, CFC or CUSE as a case executes it, by its operation code.
fn interruptible_executed(case: &Case) -> Option<([u8; 6], u16)> {
    let t = executed(case)?;
    let op = match (t[0], t[1]) {
        (0x01, 0x02) => 0x0102,
        (0xB2, 0x1A | 0x57) => 0xB200 | u16::from(t[1]),
        _ => return None,
    };
    (case.facilities == X370).then_some((t, op))
}

/// COMPARE UNTIL SUBSTRING EQUAL where the manual calls the results
/// unpredictable, and where Hercules does otherwise than the manual
/// says; such cases are skipped.
///
/// - R1 or R2 register 0: unpredictable (SA22-7201-08, p. 7-53).
/// - A negative length, which is treated as zero and remains: Hercules
///   takes it for a large unsigned one.
/// - Operands of different lengths, unless equal substrings are found
///   before the shorter operand ends: from its end on Hercules ends
///   with condition code 3 without progress, or with the registers
///   unchanged where the equal bytes are padding bytes.
/// - A substring length that is not less than the operands' length:
///   where the operands end with equal bytes, Hercules sets condition
///   code 1 and leaves the registers at the operands' first bytes, not
///   at the first of the equal ones; and it does not access every byte
///   that is to be compared, so that an access exception is another
///   one, or none.
/// - An operand that begins with a block of 2K bytes, with a substring
///   length of two or more: where the operands' first two bytes are
///   equal, Hercules accesses the byte before the operand, which is not
///   the operand's, and recognizes its access exception. Skipped
///   whatever the bytes are.
/// - An access exception that Ferrite takes with the registers placed
///   after the unequal bytes compared, for a byte that is more than 4K
///   bytes beyond the last byte processed: Hercules recognizes it with
///   no byte compared at any distance (H59).
fn substring_deviation(case: &Case) -> bool {
    let Some((t, 0xB257)) = interruptible_executed(case) else {
        return false;
    };
    let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
    if (r1 | r2) & 1 != 0 {
        return false;
    }
    let (l1, l2) = (case.gpr[r1 + 1], case.gpr[r2 + 1]);
    if r1 == 0 || r2 == 0 || (l1 | l2) & 0x8000_0000 != 0 {
        return true;
    }
    if r1 == r2 {
        return false;
    }
    let substring = case.gpr[0] & 0xFF;
    if l1 == l2 && l1 != 0 && substring >= l1 {
        return true;
    }
    if substring >= 2 && (case.gpr[r1] & 0x7FF == 0 || case.gpr[r2] & 0x7FF == 0) {
        return true;
    }
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).unwrap() > 0 {
        return false;
    }
    // Without PER, whose interruption would hide how the instruction
    // ended.
    if cpu.psw.ec {
        cpu.psw.system_mask &= !0x40;
    }
    let before = cpu.gpr.clone();
    if cpu.step(&mem) != Step::Executed {
        return l1 != l2 || cpu.gpr[r1 + 1] != l1 || cpu.gpr[r2 + 1] != l2;
    }
    let advanced = cpu.gpr[r1].wrapping_sub(before[r1] & 0x00FF_FFFF);
    l1 != l2 && !(cpu.psw.cc == 0 && advanced + substring <= l1.min(l2))
}

/// [`storage_instruction`]'s instruction that a case executes, by its
/// two bytes of operation code (the second zero for CLCLE and MVCLE).
fn storage_executed(case: &Case) -> Option<([u8; 6], u16)> {
    let t = executed(case)?;
    let op = match (t[0], t[1]) {
        (0xA8 | 0xA9, _) => u16::from(t[0]) << 8,
        (0xB2, 0x41 | 0x55 | 0x5D | 0x5E | 0xA5 | 0xA6 | 0xA7) => 0xB200 | u16::from(t[1]),
        _ => return None,
    };
    (case.facilities == X370).then_some((t, op))
}

/// The registers with the addresses of such an instruction's storage
/// operands (for SRST the second operand's alone: R1 has its end).
fn storage_address_registers(t: &[u8; 6], op: u16) -> Vec<usize> {
    let (h, l) = if op & 0xFF == 0 {
        (t[1] >> 4, t[1] & 0xF)
    } else {
        (t[3] >> 4, t[3] & 0xF)
    };
    match op {
        0xB241 | 0xB25E => vec![usize::from(l)],
        _ => vec![usize::from(h), usize::from(l)],
    }
}

/// Whether an access to the address in a register may fail, or the
/// address is one where the two machines differ of themselves: with DAT
/// on or a PSW key that is not zero, beyond main storage, or at or
/// before the interval timer in low storage.
fn doubtful_address(case: &Case, r: usize) -> bool {
    let a = u64::from(case.gpr[r] & 0x00FF_FFFF);
    case.dat.is_some() || case.psw[1] & 0xF0 != 0 || !(0x54..MAIN_SIZE).contains(&a)
}

/// Whether the storage area of PER has a byte of MVCLE's first operand
/// that this execution does not store: Hercules reports the
/// storage-alteration event for any byte of the whole operand (H51).
fn mvcle_area_beyond_the_execution(case: &Case, r1: usize, r3: usize) -> bool {
    let (a1, l1) = (case.gpr[r1] & 0x00FF_FFFF, case.gpr[r1 | 1]);
    let a3 = case.gpr[r3] & 0x00FF_FFFF;
    let stored = l1.min(0x1000 - (a1 & 0xFFF)).min(0x1000 - (a3 & 0xFFF));
    let rest = (l1 - stored).min(0x0100_0000);
    let from = (a1 + stored) & 0x00FF_FFFF;
    let (start, end) = (case.per[1] & 0x00FF_FFFF, case.per[2] & 0x00FF_FFFF);
    let in_area = if start <= end {
        (start..=end).contains(&from)
    } else {
        from >= start || from <= end
    };
    rest != 0 && (in_area || start.wrapping_sub(from) & 0x00FF_FFFF < rest)
}

/// Where Hercules does otherwise than the manuals for
/// [`storage_instruction`]'s instructions, and what the manuals call
/// unpredictable; such cases are skipped.
///
/// - PER: no general-register-alteration event for any of them (H50);
///   a storage-alteration event of MVST for bytes that it did not
///   store, and of MVCLE for any byte of the first operand, also one
///   that a later execution stores (H51).
/// - MVCLE translates the address and checks the key of the first byte
///   alone of each 4K that it moves in one execution (H52): with pages
///   of 2K, or with a PSW key that is not zero and blocks of different
///   keys, it stores or fetches where it may not, or in another page.
/// - CLCLE with the same pair of registers for both operands counts the
///   bytes compared twice in them when it ends with condition code 3
///   (H53, as CLCL's H4); and it accesses an operand of length zero when
///   the other has bytes (H54).
/// - CUTFU accesses an operand of length zero, and the byte after an
///   operand that ends (H54): skipped when an operand ends with its
///   block of 2K bytes.
/// - TRE with R1 or R2 zero, or R2 one of the pair R1, and CUUTF and
///   CUTFU with one pair for both operands: unpredictable.
/// - An operand in low storage may hold the interval timer.
fn storage_deviation(case: &Case) -> bool {
    let Some((t, op)) = storage_executed(case) else {
        return false;
    };
    let events = per_events(case);
    let keys_differ = case.keys.iter().any(|k| k & 0xF8 != case.keys[0] & 0xF8);
    let pages_2k = case
        .dat
        .as_ref()
        .is_some_and(|d| d.format >> 22 & 0x3 == 0b01);
    let registers = storage_address_registers(&t, op);
    let (h, l) = (registers[0], *registers.last().unwrap());
    let pairs = (h | l) & 1 == 0;
    let zero = |r: usize| case.gpr[r | 1] == 0 && doubtful_address(case, r);
    let ends_with_its_block = |r: usize| {
        case.gpr[r].wrapping_add(case.gpr[r | 1]) & 0x7FF == 0 && doubtful_address(case, r)
    };
    events & 0x1 != 0
        || events & 0x2 != 0
            && (op == 0xB255
                || op == 0xA800 && pairs && mvcle_area_beyond_the_execution(case, h, l))
        || op == 0xA800 && (pages_2k || case.psw[1] & 0xF0 != 0 && keys_differ)
        || op == 0xA900
            && (h == l
                || pairs
                    && (case.gpr[h | 1] == 0) != (case.gpr[l | 1] == 0)
                    && (zero(h) || zero(l)))
        || op == 0xB2A7
            && pairs
            && (zero(h) || zero(l) || ends_with_its_block(h) || ends_with_its_block(l))
        || op == 0xB2A5 && (h == 0 || l == 0 || l == h || l == h | 1)
        || matches!(op, 0xB2A6 | 0xB2A7) && h == l
        || registers.iter().any(|&r| case.gpr[r] & 0x00FF_FFFF < 0x54)
        || conversion_first_operand_exhausted(case, &t, op)
}

/// CUUTF and CUTFU with a first operand that has no byte left while the
/// second has, at the start or after characters: Hercules then sets
/// condition code 1 without a look at the second operand, where the
/// manual has 0 for a second operand without a whole character and
/// z/Architecture's 2 for an invalid one, and CUTFU accesses the first
/// operand's next byte all the same (H55). Found by what Ferrite leaves
/// in the registers.
fn conversion_first_operand_exhausted(case: &Case, t: &[u8; 6], op: u16) -> bool {
    if !matches!(op, 0xB2A6 | 0xB2A7) {
        return false;
    }
    let (r1, r2) = (usize::from(t[3] >> 4), usize::from(t[3] & 0xF));
    if (r1 | r2) & 1 != 0 {
        return false;
    }
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).unwrap() > 0 {
        return false;
    }
    cpu.step(&mem);
    cpu.gpr[r1 + 1] == 0 && cpu.gpr[r2 + 1] != 0
}

/// Real addresses of the translation tables.
const SEGMENT_TABLE: u32 = 0x10000;
const SECONDARY_SEGMENT_TABLE: u32 = 0x10400;
const PAGE_TABLES: u32 = 0x11000;

/// Translation tables of a case: CR0 bits 8-12, CR1, CR7 and the table
/// contents in real storage.
#[derive(Clone)]
struct DatSetup {
    format: u32,
    cr1: u32,
    cr7: u32,
    tables: Vec<(u64, Vec<u8>)>,
}

/// Random translation tables in one of the four formats. Segment 0 maps
/// the low addresses to the same real addresses, so that the code, the EX
/// target and the data area are mostly reachable; some of its pages are
/// invalid or mapped elsewhere. The other segments are invalid or map to
/// random frames. Table lengths, segment protection and format errors
/// vary.
fn dat_setup(rng: &mut Rng) -> DatSetup {
    let (page_4k, segment_1m) = match rng.below(6) {
        0 => (false, false),
        1 => (false, true),
        2 => (true, true),
        _ => (true, false),
    };
    let format = match (page_4k, segment_1m) {
        (false, false) => 0b01000,
        (false, true) => 0b01010,
        (true, false) => 0b10000,
        (true, true) => 0b10010,
    } << 19;
    let (page_bits, segment_bits) = (
        if page_4k { 12 } else { 11 },
        if segment_1m { 20 } else { 16 },
    );
    let pages = 1u32 << (segment_bits - page_bits);
    let units = rng.below(3) as u32;
    let segments = if segment_1m { 16 } else { 16 * (units + 1) };
    let pte = |real: u32, invalid: bool| -> u16 {
        let (frame, i) = if page_4k {
            ((real >> 12) << 4, 0x0008)
        } else {
            ((real >> 11) << 3, 0x0004)
        };
        frame as u16 | if invalid { i } else { 0 }
    };
    let mut tables = Vec::new();
    let mut next = PAGE_TABLES;
    let mut page_table = |rng: &mut Rng, segment: u32, alternate: bool| -> u32 {
        let mut t = Vec::with_capacity(2 * pages as usize);
        for p in 0..pages {
            let virt = (segment << segment_bits) | (p << page_bits);
            let data_page = (DATA..DATA + DATA_LEN as u32).contains(&virt);
            let random_frame = 0x40000 + ((rng.next() as u32) & 0xBFFFF & !((1 << page_bits) - 1));
            let real = if segment == 0 && !(data_page && (alternate || rng.below(8) == 0)) {
                virt
            } else if segment != 0 && rng.below(32) == 0 {
                0x0200_0000 | random_frame // outside storage
            } else {
                random_frame
            };
            let mut e = pte(real, rng.below(24) == 0);
            if rng.below(64) == 0 {
                e |= 0x0002; // format error (2K) or extended real address (4K)
            }
            t.extend_from_slice(&e.to_be_bytes());
        }
        let origin = next;
        next += (t.len() as u32).next_multiple_of(64);
        tables.push((u64::from(origin), t));
        origin
    };
    let mut segment_table = |rng: &mut Rng, alternate: bool| -> Vec<u8> {
        let mut st = Vec::with_capacity(4 * segments as usize);
        for segment in 0..segments {
            let valid = segment == 0 || rng.below(2) == 0;
            let mut ste = if valid {
                // Hercules checks page-table lengths against the wrong
                // address bits (H11), so the tables have their full length.
                let ptl = 15;
                (ptl << 28) | page_table(rng, segment, alternate)
            } else {
                1
            };
            if rng.below(8) == 0 {
                ste |= 0x4; // segment protection
            }
            if rng.below(40) == 0 {
                ste |= 0x0100_0000; // format error
            }
            st.extend_from_slice(&ste.to_be_bytes());
        }
        st
    };
    let primary = segment_table(rng, false);
    let secondary = (rng.below(2) == 0).then(|| segment_table(rng, true));
    tables.push((u64::from(SEGMENT_TABLE), primary));
    let stl = if segment_1m {
        rng.below(4) as u32
    } else {
        units
    };
    let cr1 = (stl << 24) | SEGMENT_TABLE;
    let cr7 = match secondary {
        Some(st) => {
            tables.push((u64::from(SECONDARY_SEGMENT_TABLE), st));
            (stl << 24) | SECONDARY_SEGMENT_TABLE
        }
        None => cr1,
    };
    DatSetup {
        format,
        cr1,
        cr7,
        tables,
    }
}

/// Floating-point instructions: mostly valid register numbers, and a
/// floating-point number as the storage operand.
fn float_operands(rng: &mut Rng, insn: &mut [u8; 6], gpr: &[u32; 16], data: &mut [u8]) {
    let op = insn[0];
    if !is_float(op) || rng.below(8) == 0 {
        return;
    }
    let register = |rng: &mut Rng, extended: bool| {
        if extended {
            4 * rng.below(2) as u8
        } else {
            2 * rng.below(4) as u8
        }
    };
    let (x1, x2) = extended_fields(op);
    let r1 = register(rng, x1);
    insn[1] = if op < 0x40 {
        (r1 << 4) | register(rng, x2)
    } else {
        (r1 << 4) | (insn[1] & 0x0F)
    };
    if op >= 0x60 {
        let (addr, _) = operand_windows(insn, gpr)[0];
        place(data, addr, &hfp_value(rng).to_be_bytes());
    }
}

/// MVCL, CLCL: mostly even registers, operands mostly in the data area with
/// lengths below 4K, sometimes overlapping, sometimes running past the end
/// of storage.
fn long_operands(rng: &mut Rng, insn: &mut [u8; 6], gpr: &mut [u32; 16]) {
    if rng.below(8) != 0 {
        insn[1] &= 0xEE;
    }
    let r1 = usize::from(insn[1] >> 4) & 0xE;
    let r2 = usize::from(insn[1] & 0xF) & 0xE;
    let address = |rng: &mut Rng| match rng.below(8) {
        0 => MAIN_SIZE as u32 - 0x1000 + rng.below(0x1000) as u32,
        1 => rng.next() as u32,
        _ => DATA + rng.below(DATA_LEN as u64) as u32,
    };
    let length = |rng: &mut Rng| match rng.below(8) {
        0 => 0,
        1 => rng.below(4) as u32,
        _ => rng.below(0x1000) as u32,
    };
    let top = |rng: &mut Rng| u32::from(rng.byte()) << 24;
    gpr[r1] = top(rng) | address(rng);
    gpr[r1 + 1] = top(rng) | length(rng);
    gpr[r2] = top(rng) | address(rng);
    gpr[r2 + 1] = top(rng) | length(rng);
    if rng.below(4) == 0 {
        // Overlapping operands, possibly destructive.
        let delta = rng.below(64) as u32;
        gpr[r2] = gpr[r1].wrapping_add(delta).wrapping_sub(32);
    }
}

/// A valid packed decimal number of `n` bytes, with a random number of
/// significant digits and mostly preferred signs.
fn packed(rng: &mut Rng, n: usize) -> Vec<u8> {
    packed_digits(rng, n, 2 * n - 1)
}

/// A valid packed decimal number of `n` bytes with at most `max`
/// significant digits.
fn packed_digits(rng: &mut Rng, n: usize, max: usize) -> Vec<u8> {
    let digits = 2 * n - 1;
    let significant = rng.below(max.min(digits) as u64 + 1) as usize;
    let mut nibbles = vec![0u8; 2 * n];
    for d in nibbles[digits - significant..digits].iter_mut() {
        *d = rng.below(10) as u8;
    }
    nibbles[digits] = match rng.below(8) {
        0..=2 => 0xC,
        3..=5 => 0xD,
        6 => 0xF,
        _ => [0xA, 0xB, 0xE][rng.below(3) as usize],
    };
    nibbles.chunks(2).map(|p| (p[0] << 4) | p[1]).collect()
}

/// An EDIT pattern of `n` bytes: a fill byte, then digit selectors,
/// significance starters, field separators and message bytes.
fn edit_pattern(rng: &mut Rng, n: usize) -> Vec<u8> {
    let mut p = Vec::with_capacity(n);
    p.push([0x40, 0x5C, 0xF0, 0x20, 0x21][rng.below(5) as usize]);
    while p.len() < n {
        p.push(match rng.below(20) {
            0..=9 => 0x20,
            10..=11 => 0x21,
            12 => 0x22,
            _ => [0x6B, 0x4B, 0xC3, 0xD9, 0x60][rng.below(5) as usize],
        });
    }
    p
}

/// Writes `bytes` at `addr` if they fit in the data area.
fn place(data: &mut [u8], addr: u32, bytes: &[u8]) {
    if addr >= DATA && (addr - DATA) as usize + bytes.len() <= data.len() {
        let o = (addr - DATA) as usize;
        data[o..o + bytes.len()].copy_from_slice(bytes);
    }
}

/// Decimal instructions: mostly valid packed operands, sometimes
/// overlapping operands.
fn decimal_operands(rng: &mut Rng, insn: &mut [u8; 6], gpr: &[u32; 16], data: &mut [u8]) {
    let op = insn[0];
    let decimal = DECIMAL_ARITHMETIC.contains(&op) || op == 0xF0 || is_edit(op);
    if !decimal || rng.below(8) == 0 {
        return;
    }
    // MP, DP: mostly valid lengths (L2 at most 7 and less than L1).
    if matches!(op, 0xFC | 0xFD) && rng.below(8) != 0 {
        let l1 = 1 + rng.below(15) as u8;
        let l2 = rng.below(u64::from(l1.min(8))) as u8;
        insn[1] = (l1 << 4) | l2;
    }
    let (n1, n2) = if is_edit(op) {
        (usize::from(insn[1]) + 1, usize::from(insn[1]) + 1)
    } else {
        (
            usize::from(insn[1] >> 4) + 1,
            usize::from(insn[1] & 0xF) + 1,
        )
    };
    if DECIMAL_ARITHMETIC.contains(&op) && rng.below(4) == 0 {
        // Second operand at the first operand's base: rightmost bytes
        // coincident, or a small offset.
        let d1 = (u32::from(insn[2] & 0xF) << 8) | u32::from(insn[3]);
        let d2 = if rng.below(2) == 0 {
            (d1 + n1 as u32).wrapping_sub(n2 as u32)
        } else {
            (d1 + rng.below(32) as u32).wrapping_sub(16)
        } & 0xFFF;
        insn[4] = (insn[2] & 0xF0) | (d2 >> 8) as u8;
        insn[5] = d2 as u8;
    }
    let windows = operand_windows(insn, gpr);
    let (a1, a2) = (windows[0].0, windows[1].0);
    if is_edit(op) {
        let mut source = Vec::new();
        while source.len() < n2 {
            let n = 1 + rng.below(4) as usize;
            source.extend(packed(rng, n));
        }
        place(data, a2, &source[..n2]);
        place(data, a1, &edit_pattern(rng, n1));
    } else {
        if op != 0xF0 {
            place(data, a2, &packed(rng, n2));
        }
        // MP: mostly a multiplicand with enough leading zeros.
        let first = if op == 0xFC && n2 < n1 && rng.below(4) != 0 {
            packed_digits(rng, n1, 2 * (n1 - n2) - 1)
        } else {
            packed(rng, n1)
        };
        place(data, a1, &first);
    }
}

fn setup(case: &Case) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(MAIN_SIZE);
    mem.write(CODE, &case.insn).unwrap();
    mem.write(EX_TARGET, &case.ex_target).unwrap();
    mem.write(u64::from(DATA), &case.data).unwrap();
    mem.write(0x68, &WAIT_PROGRAM).unwrap();
    mem.write(0x60, &WAIT_SVC).unwrap();
    let mut cpu = Cpu::new();
    for id in case.facilities {
        let f = S370_FACILITIES.iter().find(|f| f.id == *id).unwrap();
        cpu.facilities.insert(f.index);
    }
    cpu.psw = Psw::from_bytes(case.psw);
    cpu.gpr = case.gpr.into();
    cpu.cr[0] = case.cr0;
    cpu.cr[3] = case.cr3;
    if let Some(d) = &case.dat {
        cpu.cr[0] |= d.format;
        cpu.cr[1] = d.cr1;
        cpu.cr[7] = d.cr7;
        for (addr, bytes) in &d.tables {
            mem.write(*addr, bytes).unwrap();
        }
    }
    cpu.cr[8] = case.cr8;
    cpu.fpr = case.fpr;
    if let Some(afp) = &case.afp {
        cpu.afp = *afp;
        cpu.fpc = case.fpc;
        // What the oracle has in storage for them.
        mem.write(AFP_AREA, &afp_code()).unwrap();
        let numbers: Vec<u8> = afp.iter().flat_map(|n| n.to_be_bytes()).collect();
        mem.write(AFP_AREA + 0x100, &numbers).unwrap();
        mem.write(AFP_AREA + 0x160, &case.fpc.to_be_bytes())
            .unwrap();
    }
    cpu.cpu_id = ORACLE_CPU_ID;
    cpu.clock_comparator = case.clock_comparator;
    cpu.cr[9..=11].copy_from_slice(&case.per);
    // The oracle decrements the interval timer in real time (N2).
    cpu.interval_timer = false;
    for (i, &k) in case.keys.iter().enumerate() {
        mem.set_key(u64::from(DATA) + 2048 * i as u64, StorageKey::from_byte(k))
            .unwrap();
    }
    mem.reset_change_bits();
    (cpu, mem)
}

fn oracle_state(cpu: &Cpu) -> CpuState {
    let mut s = CpuState::new(Arch::S370);
    s.cpu_address = cpu.cpu_address;
    s.psw[..8].copy_from_slice(&cpu.psw.to_bytes());
    for i in 0..16 {
        s.gpr[i] = u64::from(cpu.gpr[i]);
        s.cr[i] = u64::from(cpu.cr[i]);
    }
    for (i, f) in cpu.fpr.iter().enumerate() {
        s.fpr[2 * i] = *f;
    }
    s.prefix = u64::from(cpu.prefix);
    s.cpu_timer = cpu.cpu_timer;
    s.clock_comparator = cpu.clock_comparator;
    s
}

fn describe(case: &Case) -> String {
    let text = disassemble(&S370_TABLES, &case.insn).unwrap_or_default();
    let len = ferrite_isa::length(case.insn[0]);
    let mut s = format!(
        "{text}  [{}]  psw {:02X?}  cr8 {:08X}  per {:08X?}\n    gpr {:08X?}\n    fpr {:016X?}",
        hex(&case.insn[..len]),
        case.psw,
        case.cr8,
        case.per,
        case.gpr,
        case.fpr
    );
    if let Some(afp) = &case.afp {
        s += &format!(
            "\n    afp {afp:016X?}  cr0 {:08X}  fpc {:08X}",
            case.cr0, case.fpc
        );
    }
    if execute_type(case) {
        let (addr, _) = operand_windows(&case.insn, &case.gpr)[0];
        let bytes: Vec<u8> = if u64::from(addr) == EX_TARGET {
            case.ex_target.to_vec()
        } else if (DATA..DATA + DATA_LEN as u32 - 6).contains(&addr) {
            let o = (addr - DATA) as usize;
            case.data[o..o + 6].to_vec()
        } else {
            vec![0; 6]
        };
        let mut t = [0u8; 6];
        t.copy_from_slice(&bytes);
        let r1 = usize::from(case.insn[1] >> 4);
        if r1 != 0 {
            t[1] |= case.gpr[r1] as u8;
        }
        let text =
            disassemble(&S370_TABLES, &t).unwrap_or_else(|| "(not an S/370 instruction)".into());
        s += &format!(
            "\n    EX target at {addr:06X}: [{}] -> modified {text}",
            hex(&bytes)
        );
    }
    s
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Known deviations of the oracle from the Principles of Operation. Such
/// cases are skipped, or compared with the deviating field masked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Deviation {
    None,
    /// Hercules: SLA with a shift amount of 32 or more gives a wrong
    /// result (GA22-7000-10, p. 7-33: the numeric bits are all shifted
    /// out); SLAK likewise (SA22-7832-12, p. 7-380, programming note 3).
    SlaShift,
    /// Hercules: a program or SVC interruption caused by an EX target
    /// stores the target's ILC instead of EX's ILC 2 (GA22-7000-10, p. 7-19);
    /// likewise for the target of EXECUTE RELATIVE LONG, whose ILC is 3
    /// (SA22-7832-12, p. 6-7).
    ExTargetIlc,
    /// Hercules: COMPARE LOGICAL LONG leaves bits 0-7 of the address
    /// register of an operand of length zero unchanged; they are set to
    /// zero on completion (GA22-7000-10, p. 7-16).
    ClclZeroLength,
    /// Hercules: COMPARE LOGICAL LONG with R1 = R2 ended by an access
    /// exception counts the progress twice in the common length register.
    ClclSamePair,
}

/// The EX target as modified by R1, if the target lies in the code or data
/// areas of the case.
fn ex_target(case: &Case) -> Option<[u8; 6]> {
    let (addr, _) = operand_windows(&case.insn, &case.gpr)[0];
    let mut t = [0u8; 6];
    if u64::from(addr) == EX_TARGET {
        t = case.ex_target;
    } else if (DATA..DATA + DATA_LEN as u32 - 6).contains(&addr) {
        let o = (addr - DATA) as usize;
        t.copy_from_slice(&case.data[o..o + 6]);
    } else {
        return None;
    }
    let r1 = usize::from(case.insn[1] >> 4);
    if r1 != 0 {
        t[1] |= case.gpr[r1] as u8;
    }
    Some(t)
}

fn deviation(case: &Case) -> Deviation {
    let rs_addr = |insn: &[u8; 6], gpr: &[u32; 16]| {
        let b = usize::from(insn[2] >> 4);
        let d = (u32::from(insn[2] & 0xF) << 8) | u32::from(insn[3]);
        (if b != 0 { gpr[b] } else { 0 }).wrapping_add(d) & 0x00FF_FFFF
    };
    // SLA, and SLAK of the distinct-operands facility (X'EBDD').
    let sla_bug = |insn: &[u8; 6]| {
        (insn[0] == 0x8B || (insn[0], insn[5]) == (0xEB, 0xDD))
            && rs_addr(insn, &case.gpr) & 63 >= 32
    };
    if sla_bug(&case.insn) || (execute_type(case) && ex_target(case).is_some_and(|t| sla_bug(&t))) {
        return Deviation::SlaShift;
    }
    if execute_type(case) {
        return Deviation::ExTargetIlc;
    }
    if case.insn[0] == 0x0F && case.insn[1] & 0x11 == 0 {
        if case.insn[1] >> 4 == case.insn[1] & 0xF {
            return Deviation::ClclSamePair;
        }
        if !clcl_zero_lengths(case).is_empty() {
            return Deviation::ClclZeroLength;
        }
    }
    Deviation::None
}

/// The instruction executed: the EX target as modified (EXECUTE
/// RELATIVE LONG's likewise), or the instruction itself.
fn executed(case: &Case) -> Option<[u8; 6]> {
    if execute_type(case) {
        ex_target(case)
    } else {
        Some(case.insn)
    }
}

/// The absolute addresses of the bytes stored by STORE CLOCK or STORE CPU
/// TIMER with DAT off: their values depend on the clocks, which are not
/// comparable (the prefix is zero).
fn clock_stores(case: &Case) -> Vec<u64> {
    let Some(t) = executed(case) else {
        return Vec::new();
    };
    if t[0] != 0xB2 || !matches!(t[1], 0x05 | 0x09) {
        return Vec::new();
    }
    let b = usize::from(t[2] >> 4);
    let base = if b == 0 { 0 } else { case.gpr[b] };
    let addr = base.wrapping_add(u32::from(t[2] & 0xF) << 8 | u32::from(t[3]));
    (0..8)
        .map(|i| u64::from(addr.wrapping_add(i) & 0x00FF_FFFF))
        .collect()
}

/// Hercules: MXDR places the low-order part of the product in register
/// R1 + 1 and leaves R1 + 2, where it belongs (GA22-7000-10, p. 9-13;
/// H6). Returns the two registers.
fn mxdr_low_part(case: &Case) -> Vec<usize> {
    let Some(t) = executed(case) else {
        return Vec::new();
    };
    let r1 = usize::from(t[1] >> 4);
    if t[0] == 0x27 && r1 & 0x2 == 0 {
        vec![r1 + 1, r1 + 2]
    } else {
        Vec::new()
    }
}

/// Floating-point register `r` of the sixteen before a case.
fn fp_before(case: &Case, r: usize) -> u64 {
    if r & 0x9 == 0 {
        return case.fpr[r / 2];
    }
    let i = AFP_REGISTERS
        .iter()
        .position(|&a| usize::from(a) == r)
        .unwrap();
    case.afp.map_or(0, |afp| afp[i])
}

/// Hercules: LRDR rounds by bit 71 of the extended operand (the rightmost
/// bit of the low-order characteristic) instead of bit 72, the first
/// fraction bit of the low-order part (GA22-7000-10, p. 9-12). Both give
/// the same result when the two bits are equal.
fn lrdr_rounding_differs(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    let r2 = usize::from(t[1] & 0xF);
    if t[0] != 0x25 || r2 & 0x2 != 0 {
        return false;
    }
    let low = fp_before(case, r2 + 2);
    (low >> 56) & 1 != (low >> 55) & 1
}

/// The address registers of the CLCL operands of length zero.
fn clcl_zero_lengths(case: &Case) -> Vec<usize> {
    [case.insn[1] >> 4, case.insn[1] & 0xF]
        .into_iter()
        .map(usize::from)
        .filter(|&r| case.gpr[r + 1] & 0x00FF_FFFF == 0)
        .collect()
}

/// Conservative windows of the storage operands of an instruction.
fn operand_windows(insn: &[u8; 6], gpr: &[u32; 16]) -> Vec<(u32, u32)> {
    let reg = |r: u8| if r != 0 { gpr[usize::from(r)] } else { 0 };
    let bd = |b: u8, hi: u8, lo: u8| {
        reg(b).wrapping_add((u32::from(hi & 0xF) << 8) | u32::from(lo)) & 0x00FF_FFFF
    };
    let len = ferrite_isa::length(insn[0]);
    let mut w = Vec::new();
    if is_long(insn[0]) {
        for r in [insn[1] >> 4, insn[1] & 0xF] {
            let r = usize::from(r & 0xE);
            w.push((gpr[r] & 0x00FF_FFFF, gpr[r + 1] & 0x00FF_FFFF));
        }
        return w;
    }
    match len {
        4 => {
            let x = if matches!(insn[0], 0x40..=0x7F) {
                reg(insn[1] & 0xF)
            } else {
                0
            };
            let ea = bd(insn[2] >> 4, insn[2], insn[3]).wrapping_add(x) & 0x00FF_FFFF;
            w.push((ea, 64));
        }
        // The instructions of X'E3' (RXY): base, index and the
        // displacement of 20 bits.
        6 if insn[0] == 0xE3 => {
            let ea = reg(insn[2] >> 4)
                .wrapping_add(reg(insn[1] & 0xF))
                .wrapping_add(ferrite_isa::long_displacement(insn) as u32);
            w.push((ea & 0x00FF_FFFF, 64));
        }
        // The general-instructions extension. The compare-and-branch
        // and compare-and-trap instructions of X'EC' have no storage
        // operand; an operand relative to the instruction, and the
        // target of EXECUTE RELATIVE LONG, are counted from [`CODE`];
        // X'E5' with an immediate operand has one operand; X'EB' with
        // one has it at a displacement of 20 bits. AHIK and ALHSIK of
        // X'EC' and the shifts of the distinct-operands facility have
        // no storage operand either.
        6 if insn[0] == 0xEC => {}
        6 if insn[0] == 0xEB && matches!(insn[5], 0xDC..=0xDF) => {}
        6 if matches!(insn[0], 0xC4 | 0xC6) => {
            let i2 = u32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
            w.push(((CODE as u32).wrapping_add(i2 << 1) & 0x00FF_FFFF, 8));
        }
        6 if insn[0] == 0xE5 && insn[1] >= 0x40 => {
            w.push((bd(insn[2] >> 4, insn[2], insn[3]), 8));
        }
        // The instructions of X'ED' (RXF): index, base and displacement
        // as an RX instruction has them.
        6 if insn[0] == 0xED => {
            let ea = bd(insn[2] >> 4, insn[2], insn[3]).wrapping_add(reg(insn[1] & 0xF));
            w.push((ea & 0x00FF_FFFF, 8));
        }
        // LOC and STOC have one operand of four bytes there too, and
        // so have LAA, LAAL, LAN, LAX and LAO.
        6 if insn[0] == 0xEB
            && (ADD_TO_STORAGE.contains(&insn[5])
                || matches!(insn[5], 0xF2 | 0xF3)
                || LOAD_AND_UPDATE.contains(&insn[5])) =>
        {
            let ea = reg(insn[2] >> 4).wrapping_add(ferrite_isa::long_displacement(insn) as u32);
            w.push((ea & 0x00FF_FFFF, 8));
        }
        // CSST has a parameter list of 32 bytes where general register
        // 1 says, beside its two operands.
        6 if (insn[0], insn[1] & 0xF) == (0xC8, 0x2) => {
            w.push((bd(insn[2] >> 4, insn[2], insn[3]), 8));
            w.push((bd(insn[4] >> 4, insn[4], insn[5]), 8));
            w.push((gpr[1] & 0x00FF_FFF0, 32));
        }
        6 => {
            w.push((bd(insn[2] >> 4, insn[2], insn[3]), 257));
            let a2 = bd(insn[4] >> 4, insn[4], insn[5]);
            // MVCIN: the second-operand address designates the rightmost
            // byte.
            if insn[0] == 0xE8 {
                w.push((a2.wrapping_sub(256) & 0x00FF_FFFF, 257));
            } else {
                w.push((a2, 257));
            }
        }
        _ => {}
    }
    w
}

/// Whether a case cannot be compared: EDIT with overlapping pattern and
/// source (unpredictable, GA22-7000-10, p. 8-3), an EX target from the
/// data area that is MOVE LONG or COMPARE LOGICAL LONG with random
/// registers or an instruction of [`hercules_extra`], SIGNAL PROCESSOR as
/// described at [`sigp_not_comparable`], LOAD CONTROL as described at
/// [`lctl_translation`], SET ADDRESS SPACE CONTROL as described at
/// [`sac_esa_mode`], or an I/O instruction as described at
/// [`printer_channel`].
fn unpredictable(case: &Case) -> bool {
    if is_edit(case.insn[0]) {
        let w = operand_windows(&case.insn, &case.gpr);
        let n = u32::from(case.insn[1]) + 1;
        let (a1, a2) = (w[0].0, w[1].0);
        return a2.wrapping_sub(a1) & 0x00FF_FFFF < n || a1.wrapping_sub(a2) & 0x00FF_FFFF < n;
    }
    // IPM and DXR are compared where their facility is installed
    // ([`generate_x370`]).
    let extra =
        |t: &[u8; 6]| hercules_extra(t) && (case.facilities.is_empty() || !x370_without_storage(t));
    if execute_type(case) && ex_target(case).is_some_and(|t| is_long(t[0]) || extra(&t)) {
        return true;
    }
    sigp_not_comparable(case)
        || lctl_translation(case)
        || sac_esa_mode(case)
        || printer_channel(case)
}

/// An I/O instruction (SIO to TCH, STIDC) for channel 2, where the oracle
/// has the printer of the lockstep programs (`tools/oracle/oracle.cnf`);
/// the fuzzed CPU has no channels.
fn printer_channel(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if !(matches!(t[0], 0x9C..=0x9F) || t[0] == 0xB2 && t[1] == 0x03) {
        return false;
    }
    let b = usize::from(t[2] >> 4);
    let base = if b == 0 { 0 } else { case.gpr[b] };
    let addr = base.wrapping_add(u32::from(t[2] & 0xF) << 8 | u32::from(t[3]));
    (addr >> 8) & 0xFF == 0x02
}

/// SET ADDRESS SPACE CONTROL with address bits 20-23 of 0010 or 0011:
/// Hercules applies the access-register and home-space modes of ESA/390
/// instead of the specification exception of S/370 (H14).
fn sac_esa_mode(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if t[0] != 0xB2 || t[1] != 0x19 {
        return false;
    }
    let b = usize::from(t[2] >> 4);
    let base = if b == 0 { 0 } else { case.gpr[b] };
    let addr = base.wrapping_add(u32::from(t[2] & 0xF) << 8 | u32::from(t[3]));
    matches!((addr >> 8) & 0xF, 2 | 3)
}

/// LOAD CONTROL of CR0 or CR1 with DAT on: Hercules goes on fetching
/// instructions through its instruction-address cache without translating
/// again, so a changed or invalid translation format is not noticed.
fn lctl_translation(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if t[0] != 0xB7 || case.dat.is_none() {
        return false;
    }
    let (r1, r3) = (usize::from(t[1] >> 4), usize::from(t[1] & 0xF));
    let n = (r3 + 16 - r1) % 16 + 1;
    (0..n).map(|i| (r1 + i) % 16).any(|r| r <= 1)
}

/// SIGNAL PROCESSOR to this CPU with one of the orders X'0D', X'0E', X'11'
/// and X'13', which Hercules accepts although they are not assigned in
/// S/370 (GA22-7000-10, p. 4-38); and order X'12', which Hercules rejects
/// as invalid even for a CPU that does not exist.
fn sigp_not_comparable(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if t[0] != 0xAE {
        return false;
    }
    let reg = |r: u8| if r != 0 { case.gpr[usize::from(r)] } else { 0 };
    let r3 = usize::from(t[1] & 0xF);
    let order = reg(t[2] >> 4).wrapping_add((u32::from(t[2] & 0xF) << 8) | u32::from(t[3])) & 0xFF;
    order == 0x12 || (case.gpr[r3] as u16 == 0 && matches!(order, 0x0D | 0x0E | 0x11 | 0x13))
}

/// Whether PER is enabled for a case, and for which events (CR9 bits 0-3).
fn per_events(case: &Case) -> u32 {
    if case.psw[1] & 0x08 != 0 && case.psw[0] & 0x40 != 0 {
        case.per[0] >> 28
    } else {
        0
    }
}

/// Hercules and PER (GA22-7000-10, pp. 4-15 to 4-23): SHIFT LEFT SINGLE
/// and SHIFT LEFT DOUBLE cause no general-register-alteration event, nor
/// do LOAD POSITIVE and LOAD COMPLEMENT that overflow, EDMK causes one
/// for GR1 even without a mark (H19); SUPERVISOR CALL is not followed
/// by the PER program interruption (H20); the PER address of a storage- or
/// register-alteration event of an EX target is that of the next
/// instruction (H21), and so it is for the target of EXECUTE RELATIVE
/// LONG; an event of SSM or STNSM that turns PER off, or of LCTL that
/// turns the event's mask in CR9 off, is not reported (H22); STORE
/// CONTROL's storage-alteration event goes by single bytes of the operand
/// (H229). Such cases are skipped.
fn per_deviation(case: &Case) -> bool {
    let events = per_events(case);
    let Some(t) = executed(case) else {
        return false;
    };
    let register = events & 0x1 != 0;
    // Of the instructions beyond S/370 Hercules reports the general-
    // register-alteration event for IPM only (H50).
    // Nor for those of N3 that place a value in a register: ALC, ALCR,
    // SLB, SLBR, ML, MLR, DL, DLR, LRV, LRVH, LRVR, RLL, EPSW, LARL and
    // BRASL. Nor for the translates of extended-translation facility 2,
    // MVCLU and CLCLU, nor for UPT, CFC and CUSE. Nor for the halfword
    // immediates of X'A5' and the fourteen instructions of the
    // long-displacement facility that place a value in a register (all
    // but STY, CVDY, CY, CLY and CHY). Nor for the fifteen of the
    // extended-immediate facility that do (all but CFI and CLFI). Nor
    // for the six of the general-instructions extension that do: LRL,
    // LHRL, LLHRL, MSFI, MFY and MHY. Nor for the thirteen of the
    // distinct-operands facility, nor for LOCR and LOC, nor for the six
    // of the interlocked-access facility 1, nor for CSST's R3. Nor for
    // the eight of extended-translation facility 3 and the
    // parsing-enhancement facility, nor for CFER, CFDR and CFXR of the
    // HFP-extensions facility, nor for the five of the message-security
    // assist.
    let beyond = case.facilities == X370
        && (matches!(t[0], 0x71 | 0x84 | 0x85 | 0xA5)
            || t[0] == 0xC2 && matches!(t[1] & 0xF, 0x5 | 0x9 | 0xB)
            || t[0] == 0xC0 && matches!(t[1] & 0xF, 0x7 | 0x9 | 0xB | 0xD | 0xF)
            || t[0] == 0xB9 && matches!(t[1], 0x26 | 0x27 | 0x94 | 0x95)
            || t[0] == 0xE3 && matches!(t[5], 0x12 | 0x94 | 0x95)
            || t[0] == 0xE3
                && matches!(
                    t[5],
                    0x06 | 0x51 | 0x54 | 0x56
                        ..=0x58 | 0x5A | 0x5B | 0x5E | 0x5F | 0x76 | 0x78 | 0x7A | 0x7B
                )
            || (t[0], t[1]) == (0x01, 0x02)
            || t[0] == 0xB2 && matches!(t[1], 0x1A | 0x57)
            || t[0] == 0xB9 && matches!(t[1], 0x90..=0x93)
            || t[0] == 0xEB && matches!(t[5], 0x8E | 0x8F)
            || t[0] == 0xA7 && matches!(t[1] & 0xF, 0x5 | 0x6 | 0x8 | 0xA | 0xC)
            || (t[0], t[1]) == (0xB2, 0x52)
            || t[0] == 0xB9 && matches!(t[1], 0x1F | 0x8D | 0x96..=0x99)
            || t[0] == 0xE3 && matches!(t[5], 0x1E | 0x1F | 0x96..=0x99)
            || (t[0], t[5]) == (0xEB, 0x1D)
            || t[0] == 0xC0 && matches!(t[1] & 0xF, 0x0 | 0x5)
            || t[0] == 0xC4 && matches!(t[1] & 0xF, 0x2 | 0x5 | 0xD)
            || t[0] == 0xC2 && t[1] & 0xF == 0x1
            || t[0] == 0xE3 && matches!(t[5], 0x5C | 0x7C)
            || t[0] == 0xB9 && DISTINCT_RRF.contains(&t[1])
            || t[0] == 0xEC && matches!(t[5], 0xD8 | 0xDA)
            || t[0] == 0xEB && matches!(t[5], 0xDC..=0xDF)
            || (t[0], t[1]) == (0xB9, 0xF2)
            || (t[0], t[5]) == (0xEB, 0xF2)
            || t[0] == 0xEB && LOAD_AND_UPDATE.contains(&t[5])
            || (t[0], t[1] & 0xF) == (0xC8, 0x4)
            || (t[0], t[1] & 0xF) == (0xC8, 0x2)
            || t[0] == 0xB9 && matches!(t[1], 0xB0..=0xB3 | 0xBD..=0xBF)
            || t[0] == 0xD0
            || t[0] == 0xB3 && matches!(t[1], 0xB8..=0xBA)
            || t[0] == 0xB3 && matches!(t[1], 0x8C | 0x98..=0x9A | 0x9C..=0x9E)
            || t[0] == 0xB9 && MSA.contains(&t[1]));
    events != 0
        && ((matches!(t[0], 0x8B | 0x8F | 0xDF) || beyond) && register
            || matches!(t[0], 0x0A | 0x80 | 0xAC)
            || t[0] == 0xB7 && events & !event_masks_after(case) != 0
            || register && load_overflow_without_event(case, &t)
            || t[0] == 0xB6 && events & 0x2 != 0 && stctl_past_the_first_byte(case, &t)
            || execute_type(case) && events & 0x3 != 0)
}

/// LOAD POSITIVE or LOAD COMPLEMENT of the maximum negative number, with
/// the fixed-point-overflow mask off and PER's general-register mask on for
/// R1. The number is placed in R1, which is the event (GA22-7000-10,
/// p. 4-20); Hercules reports none (H19).
fn load_overflow_without_event(case: &Case, t: &[u8; 6]) -> bool {
    let (r1, r2) = (t[1] >> 4, usize::from(t[1] & 0xF));
    matches!(t[0], 0x10 | 0x13)
        && case.gpr[r2] == 0x8000_0000
        && case.psw[2] & 0x08 == 0
        && case.per[0] & (0x8000 >> r1) != 0
}

/// STORE CONTROL that stores into PER's storage area, but neither the
/// operand's first byte nor the first one of the next block of 2K: the
/// storage-alteration event occurs when "all or part of an operand" is
/// stored within the area (GA22-7000-10, p. 4-19), and Hercules looks at
/// those two bytes alone (H229). Whether there is an event is found by what
/// Ferrite does; if none of the operand's bytes is in the area, the event
/// would be Ferrite's error, and the case is compared.
fn stctl_past_the_first_byte(case: &Case, t: &[u8; 6]) -> bool {
    let (mut cpu, mem) = setup(case);
    cpu.step(&mem);
    // The PER code at location 150, bit 2.
    if cpu.settle(&mem).is_err() || mem.read_u8(150).unwrap_or(0) & 0x20 == 0 {
        return false;
    }
    let in_area = |a: u32| in_per_area(case, a);
    let (first, _) = operand_windows(t, &case.gpr)[0];
    let registers = u32::from((t[1] & 0xF).wrapping_sub(t[1] >> 4) & 0xF) + 1;
    let block = (first + 4 * registers - 1) & 0x00FF_F800;
    !in_area(first)
        && (block == first & 0x00FF_F800 || !in_area(block))
        && (1..4 * registers).any(|i| in_area(first.wrapping_add(i) & 0x00FF_FFFF))
}

/// PER's event masks (CR9 bits 0-3) after a case's instruction.
fn event_masks_after(case: &Case) -> u32 {
    let (mut cpu, mem) = setup(case);
    cpu.step(&mem);
    cpu.cr[9] >> 28
}

/// The second parts of the operation codes of MULTIPLY AND ADD and
/// MULTIPLY AND SUBTRACT, behind X'B3' in the second byte and behind
/// X'ED' in the sixth: bit 3 is the long format, bit 7 the subtraction.
const MULTIPLY_ADD: [u8; 4] = [0x2E, 0x2F, 0x3E, 0x3F];

/// The second parts of the operation codes of MULTIPLY AND ADD
/// UNNORMALIZED and MULTIPLY UNNORMALIZED, in the same places: bit 7
/// is the multiplication alone; bits 5 and 6 are B'00' for the
/// low-order part, B'01' for both parts in a pair and B'10' for the
/// high-order part.
const MULTIPLY_UNNORMALIZED: std::ops::RangeInclusive<u8> = 0x38..=0x3D;

/// The second parts of the operation codes of the HFP-extensions
/// facility: behind X'B3' in the second byte (LDER, LXDR, LXER, SQXR,
/// MEER, LPXR, LNXR, LTXR, LCXR, LEXR, FIXR, CXR, FIER, FIDR, CEFR,
/// CDFR, CXFR, CFER, CFDR, CFXR), and behind X'ED' in the sixth (LDE,
/// LXD, LXE, SQE, SQD, MEE).
const HFPX_RR: [u8; 20] = [
    0x24, 0x25, 0x26, 0x36, 0x37, 0x60, 0x61, 0x62, 0x63, 0x66, 0x67, 0x69, 0x77, 0x7F, 0xB4, 0xB5,
    0xB6, 0xB8, 0xB9, 0xBA,
];
const HFPX_RX: [u8; 6] = [0x24, 0x25, 0x26, 0x34, 0x35, 0x37];

/// The registers of a floating-point instruction, with whether each is
/// of an extended operand: of S/370's own (X'20' to X'3F', X'60' to
/// X'7F'), of DXR, SQDR and SQER, of the multiply-and-add instructions,
/// of those that do not normalize and of the HFP extensions.
fn fp_operands(t: &[u8; 6]) -> Vec<(u8, bool)> {
    if is_float(t[0]) {
        let (x1, x2) = extended_fields(t[0]);
        let mut v = vec![(t[1] >> 4, x1)];
        if t[0] < 0x40 {
            v.push((t[1] & 0xF, x2));
        }
        v
    } else if t[0] == 0xB2 && matches!(t[1], 0x2D | 0x44 | 0x45) {
        let extended = t[1] == 0x2D;
        vec![(t[3] >> 4, extended), (t[3] & 0xF, extended)]
    } else if t[0] == 0xB3 && MULTIPLY_ADD.contains(&t[1]) {
        vec![(t[2] >> 4, false), (t[3] >> 4, false), (t[3] & 0xF, false)]
    } else if t[0] == 0xED && MULTIPLY_ADD.contains(&t[5]) {
        vec![(t[4] >> 4, false), (t[1] >> 4, false)]
    } else if t[0] == 0xB3 && MULTIPLY_UNNORMALIZED.contains(&t[1]) {
        // MYR's first operand must be a pair's lower register; MAYR's
        // may be either.
        vec![
            (t[2] >> 4, t[1] == 0x3B),
            (t[3] >> 4, false),
            (t[3] & 0xF, false),
        ]
    } else if t[0] == 0xED && MULTIPLY_UNNORMALIZED.contains(&t[5]) {
        vec![(t[4] >> 4, t[5] == 0x3B), (t[1] >> 4, false)]
    } else if t[0] == 0xB3 && HFPX_RR.contains(&t[1]) {
        // Of the conversions one operand is a general register.
        let (r1, r2) = (t[3] >> 4, t[3] & 0xF);
        match t[1] {
            0x60..=0x63 | 0x67 | 0x69 | 0x36 => vec![(r1, true), (r2, true)],
            0x66 => vec![(r1, false), (r2, true)],
            0x25 | 0x26 => vec![(r1, true), (r2, false)],
            0xB4 | 0xB5 => vec![(r1, false)],
            0xB6 => vec![(r1, true)],
            0xB8 | 0xB9 => vec![(r2, false)],
            0xBA => vec![(r2, true)],
            _ => vec![(r1, false), (r2, false)],
        }
    } else if t[0] == 0xED && HFPX_RX.contains(&t[5]) {
        vec![(t[1] >> 4, matches!(t[5], 0x25 | 0x26))]
    } else {
        Vec::new()
    }
}

/// A floating-point instruction with the basic floating-point
/// extensions that names an additional register without the
/// AFP-register-control bit, and a register that is no pair as an
/// extended operand: "If the conditions for both a data exception and
/// a specification exception exist, it is unpredictable which exception
/// is reported" (SA22-7201-08, p. 9-3). Ferrite has the specification
/// exception; the oracle has the one for some instructions and the
/// other for others (LRDR 3,2: the data exception).
fn specification_and_afp_register(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    let operands = fp_operands(&t);
    case.facilities == X370
        && case.cr0 & CR0_AFP == 0
        && operands.iter().any(|&(r, _)| r & 0x9 != 0)
        && operands
            .iter()
            .any(|&(r, extended)| extended && r & 0x2 != 0)
}

/// A floating-point register of a case, by its number.
fn case_fp(case: &Case, r: u8) -> u64 {
    let r = usize::from(r);
    if r & 0x9 == 0 {
        case.fpr[r / 2]
    } else {
        case.afp
            .map_or(0, |afp| afp[if r < 8 { r / 2 } else { r - 4 }])
    }
}

/// What a storage operand of a floating-point instruction is.
enum Loaded {
    /// The number, a short one in the left half.
    Number(u64),
    /// The operand cannot be fetched: an exception, and nothing is
    /// computed.
    Exception,
    /// The load ended some other way.
    Unknown,
}

/// The second operand of the storage form `t` of a case, with the
/// index and the base in the second and third byte as an RX
/// instruction has them: what a load of the same operand gives on
/// Ferrite, without program-event recording.
fn loaded_operand(case: &Case, t: &[u8; 6], long: bool) -> Loaded {
    let mut load = case.clone();
    load.insn = [
        if long { 0x68 } else { 0x78 },
        t[1] & 0x0F,
        t[2],
        t[3],
        0,
        0,
    ];
    if load.psw[1] & 0x08 != 0 {
        load.psw[0] &= !0x40;
    }
    let (mut cpu, mem) = setup(&load);
    if cpu.settle(&mem).is_err() {
        return Loaded::Unknown;
    }
    match cpu.step(&mem) {
        Step::Executed => Loaded::Number(cpu.fp_reg(0)),
        Step::ProgramInterruption(_) | Step::FetchException(_) => Loaded::Exception,
        _ => Loaded::Unknown,
    }
}

/// MULTIPLY followed by ADD NORMALIZED on numbers with fractions of
/// `digits` digits, as S/370's instructions compute them (GA22-7000-10,
/// pp. 9-6 and 9-13) but for the exponent exceptions of the product:
/// the product is normalized and truncated to the format, then the
/// first operand is added with one guard digit, and neither operand of
/// that addition is normalized before. The sign, the characteristic,
/// which may be outside 0 to 127, and the fraction; `None` is a zero.
///
/// SA22-7201-08's programming note on p. 18-20 says how MULTIPLY AND
/// ADD differs from this: "The product is maintained to full
/// precision", and it "maintains the entire intermediate sum".
fn multiply_then_add(
    first: (bool, i32, u64),
    second: (bool, i32, u64),
    third: (bool, i32, u64),
    digits: u32,
) -> Option<(bool, i32, u64)> {
    let mut product = u128::from(second.2) * u128::from(third.2);
    let mut a = if product == 0 {
        (false, 0, 0)
    } else {
        let mut characteristic = second.1 + third.1 - 64;
        while product >> (4 * (2 * digits - 1)) == 0 {
            product <<= 4;
            characteristic -= 1;
        }
        (
            second.0 != third.0,
            characteristic,
            product >> (4 * digits) << 4,
        )
    };
    let mut b = (first.0, first.1, u128::from(first.2) << 4);
    if a.1 < b.1 {
        std::mem::swap(&mut a, &mut b);
    }
    let shift = 4 * (a.1 - b.1) as u32;
    let aligned = if shift >= 128 { 0 } else { b.2 >> shift };
    let (negative, mut sum) = if a.0 == b.0 {
        (a.0, a.2 + aligned)
    } else if a.2 >= aligned {
        (a.0, a.2 - aligned)
    } else {
        (b.0, aligned - a.2)
    };
    if sum == 0 {
        return None;
    }
    let mut characteristic = a.1;
    if sum >> (4 * (digits + 1)) != 0 {
        sum >>= 4;
        characteristic += 1;
    } else {
        while sum >> (4 * digits) == 0 {
            sum <<= 4;
            characteristic -= 1;
        }
    }
    Some((negative, characteristic, (sum >> 4) as u64))
}

/// MULTIPLY AND ADD or MULTIPLY AND SUBTRACT whose result is not that
/// of MULTIPLY followed by ADD NORMALIZED, or whose product has a
/// characteristic beyond 127.
///
/// "The exponent and fraction of the intermediate product and
/// intermediate result are maintained exactly" (SA22-7201-08,
/// p. 18-20). The oracle computes the two steps as S/370's instructions
/// do: the product truncated to the format, the addition with one
/// guard digit (H68). And a product whose characteristic is beyond 127
/// is no HFP-exponent-overflow exception there: the characteristic's
/// leftmost bit is stored in the place of the sign (H69).
fn multiply_add_in_two_steps(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    let storage = t[0] == 0xED;
    let code = match t[0] {
        0xB3 => t[1],
        0xED => t[5],
        _ => return false,
    };
    if !MULTIPLY_ADD.contains(&code) || case.facilities != X370 {
        return false;
    }
    let long = code & 0x10 != 0;
    let (r1, r3) = if storage {
        (t[4] >> 4, t[1] >> 4)
    } else {
        (t[2] >> 4, t[3] >> 4)
    };
    let operands = fp_operands(&t);
    if case.cr0 & CR0_AFP == 0 && operands.iter().any(|&(r, _)| r & 0x9 != 0) {
        return false; // a data exception, and nothing is computed
    }
    let second = if storage {
        match loaded_operand(case, &t, long) {
            Loaded::Number(second) => second,
            Loaded::Exception => return false,
            Loaded::Unknown => return true,
        }
    } else {
        case_fp(case, t[3] & 0xF)
    };
    let digits = if long { 14 } else { 6 };
    let parts = |v: u64| {
        let fraction = if long {
            v & 0x00FF_FFFF_FFFF_FFFF
        } else {
            v >> 32 & 0x00FF_FFFF
        };
        (v >> 63 != 0, (v >> 56 & 0x7F) as i32, fraction)
    };
    let mut first = parts(case_fp(case, r1));
    first.0 ^= code & 0x01 != 0;
    let (second, third) = (parts(second), parts(case_fp(case, r3)));
    // The product's characteristic when it is normalized.
    let product = u128::from(second.2) * u128::from(third.2);
    if product != 0 {
        let zeros = (product.leading_zeros() - (128 - 8 * digits)) / 4;
        if second.1 + third.1 - 64 - zeros as i32 > 127 {
            return true;
        }
    }
    // The exact result, in the same form.
    let wide = |n: (bool, i32, u64)| {
        let fraction = if long { n.2 } else { n.2 << 32 };
        u64::from(n.0) << 63 | (n.1 as u64) << 56 | fraction
    };
    let (exact, range) =
        ferrite_arch::hfp::multiply_add_long(wide(first), wide(second), wide(third));
    let exact = if long {
        (exact, range)
    } else {
        let (short, range) = ferrite_arch::hfp::multiply_add_short(
            (wide(first) >> 32) as u32,
            (wide(second) >> 32) as u32,
            (wide(third) >> 32) as u32,
        );
        (u64::from(short) << 32, range)
    };
    let two_steps = match multiply_then_add(first, second, third, digits) {
        None => (0, ferrite_arch::hfp::Exponent::InRange),
        Some((negative, characteristic, fraction)) => (
            wide((negative, characteristic & 0x7F, fraction)),
            if characteristic > 127 {
                ferrite_arch::hfp::Exponent::Overflow
            } else if characteristic < 0 {
                ferrite_arch::hfp::Exponent::Underflow
            } else {
                ferrite_arch::hfp::Exponent::InRange
            },
        ),
    };
    exact != two_steps
}

/// MULTIPLY UNNORMALIZED and MULTIPLY AND ADD UNNORMALIZED where the
/// oracle does not compute what SA22-7832-12 says (pp. 18-20 to 18-23):
///
/// - MYHR whose R1 is the higher-numbered register of a pair is a
///   specification exception there, as MYR's is; the manual has that
///   exception for MY and MYR alone (H73).
/// - A high-order part whose characteristic, the sum of the factors'
///   less 64, is not in 0 to 127: "the high-order characteristic of
///   the intermediate extended result is set to the characteristic of
///   the intermediate product, modulo 128"; the oracle stores the
///   characteristic's eight bits, the leftmost in the sign (H70). The
///   low-order part is right there.
/// - A sum of terms with unlike signs that is 16^28 or more in units
///   of the product's last digit: of it "only those 28 hexadecimal
///   digits ... which are aligned with the 28 hexadecimal digits of
///   the intermediate-product fraction are used"; the oracle has up to
///   four more digits in the characteristic's place, or no first
///   operand at all (H71).
/// - A sum of terms with unlike signs whose first operand has digits
///   to the right of the 28 and is the greater by less than one unit
///   of the last of them: 28 zeros with the sign of the first operand;
///   the oracle has 28 digits F (H72).
fn multiply_unnormalized_differs(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    let storage = t[0] == 0xED;
    let code = match t[0] {
        0xB3 => t[1],
        0xED => t[5],
        _ => return false,
    };
    if !MULTIPLY_UNNORMALIZED.contains(&code) || case.facilities != X370 {
        return false;
    }
    let (r1, r3) = if storage {
        (t[4] >> 4, t[1] >> 4)
    } else {
        (t[2] >> 4, t[3] >> 4)
    };
    if !storage && code == 0x3D && r1 & 0x2 != 0 {
        return true;
    }
    let operands = fp_operands(&t);
    if operands.iter().any(|&(r, pair)| pair && r & 0x2 != 0)
        || case.cr0 & CR0_AFP == 0 && operands.iter().any(|&(r, _)| r & 0x9 != 0)
    {
        return false; // an exception, and nothing is computed
    }
    let second = if storage {
        match loaded_operand(case, &t, true) {
            Loaded::Number(second) => second,
            Loaded::Exception => return false,
            Loaded::Unknown => return true,
        }
    } else {
        case_fp(case, t[3] & 0xF)
    };
    let parts = |v: u64| {
        (
            v >> 63 != 0,
            (v >> 56 & 0x7F) as i32,
            u128::from(v & 0x00FF_FFFF_FFFF_FFFF),
        )
    };
    let (second, third) = (parts(second), parts(case_fp(case, r3)));
    let characteristic = second.1 + third.1 - 64;
    if code & 0x06 != 0 && !(0..=127).contains(&characteristic) {
        return true;
    }
    let first = parts(case_fp(case, r1));
    if code & 0x01 != 0 || first.0 == (second.0 != third.0) {
        return false; // the product alone, or like signs
    }
    let product = second.2 * third.2;
    // The first operand is its fraction times 16^shift in units of the
    // product's last digit.
    let shift = first.1 - characteristic + 14;
    if shift > 28 {
        first.2 != 0
    } else if shift >= 0 {
        let below = 4 * (28 - shift as u32);
        let (left, within) = (
            first.2 >> below,
            (first.2 & ((1 << below) - 1)) << (4 * shift as u32),
        );
        left > 1 || left == 1 && within >= product
    } else {
        let (within, right) = if shift > -14 {
            let bits = 4 * (-shift) as u32;
            (first.2 >> bits, first.2 & ((1 << bits) - 1))
        } else {
            (0, first.2)
        };
        right != 0 && within == product
    }
}

/// LOAD LENGTHENED from short to extended with registers (LXER,
/// X'B326') of a number whose fraction is not zero: "the source
/// characteristic is placed unchanged in the result high-order
/// characteristic, and the low-order characteristic is set to 14 less
/// than the high-order characteristic, modulo 128" (SA22-7832-12,
/// p. 18-15). The oracle's low-order characteristic is X'72' whatever
/// the source's is, 14 less than zero (H74); LXE, the form with
/// storage, has the manual's.
fn lxer_low_characteristic(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if case.facilities != X370 || (t[0], t[1]) != (0xB3, 0x26) {
        return false;
    }
    let (r1, r2) = (t[3] >> 4, t[3] & 0xF);
    if r1 & 0x2 != 0 || case.cr0 & CR0_AFP == 0 && (r1 & 0x9 != 0 || r2 & 0x9 != 0) {
        return false; // an exception, and nothing is loaded
    }
    case_fp(case, r2) >> 32 & 0x00FF_FFFF != 0
}

/// The binary floating point's operation codes behind X'B3'.
const BFP_RR: [u8; 58] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F,
    0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x53, 0x57,
    0x5B, 0x5F, 0x84, 0x8C, 0x94, 0x95, 0x96, 0x98, 0x99, 0x9A,
];

/// Those in the sixth byte behind X'ED'.
const BFP_RX: [u8; 26] = [
    0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x14,
    0x15, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F,
];

/// And the three behind X'B2': SRNM, STFPC, LFPC.
const BFP_S: [u8; 3] = [0x99, 0x9C, 0x9D];

/// The instructions behind X'B3' that the floating-point extension
/// changes or adds: LOAD ROUNDED, LOAD FP INTEGER, DIVIDE TO INTEGER,
/// SFPC, the conversions with a signed integer, and those with an
/// unsigned one, which are its own.
const FPX_RR: [u8; 21] = [
    0x44, 0x45, 0x46, 0x47, 0x57, 0x5F, 0x53, 0x5B, 0x84, 0x94, 0x95, 0x96, 0x98, 0x99, 0x9A, 0x90,
    0x91, 0x92, 0x9C, 0x9D, 0x9E,
];

/// The format of a binary floating-point instruction's operands: 0
/// short, 1 long, 2 extended.
fn bfp_source(t: &[u8; 6]) -> u8 {
    match (t[0], if t[0] == 0xED { t[5] } else { t[1] }) {
        (0xB3, 0x05 | 0x07 | 0x10..=0x13 | 0x15 | 0x18..=0x1F | 0x44 | 0x5B | 0x5F) => 1,
        (0xB3, 0x91 | 0x99 | 0x9D) => 1,
        (0xB3, 0x16 | 0x40..=0x43 | 0x45..=0x4D | 0x92 | 0x9A | 0x9E) => 2,
        (0xED, 0x05 | 0x07 | 0x11 | 0x15 | 0x18..=0x1F) => 1,
        (0xED, 0x12) => 2,
        _ => 0,
    }
}

/// A binary floating-point number of a format with `exponent` and
/// `fraction` bits: the classes and the ends of the range often.
fn bfp_number(rng: &mut Rng, exponent: u32, fraction: u32) -> u128 {
    let top = (1u128 << exponent) - 1;
    let sign = u128::from(rng.below(2)) << (exponent + fraction);
    let mut f = (u128::from(rng.next()) << 64 | u128::from(rng.next())) & ((1 << fraction) - 1);
    match rng.below(8) {
        0 => f &= !((1u128 << rng.below(u64::from(fraction))) - 1),
        1 => f |= (1u128 << rng.below(u64::from(fraction))) - 1,
        2 => f = 0,
        _ => {}
    }
    let e = match rng.below(16) {
        0 => 0,
        1 => top,
        2 => 1,
        3 => top - 1,
        4..=10 => (top >> 1) - 40 + u128::from(rng.below(80)),
        _ => u128::from(rng.below(top as u64)),
    };
    sign | e << fraction | f
}

/// A value of the floating-point-control register that SA22-7201-08
/// assigns: masks, flags, a data-exception code and a rounding mode.
fn bfp_control(rng: &mut Rng) -> u32 {
    let masks = match rng.below(8) {
        0..=2 => 0,
        3 => 0xF8,
        _ => (rng.below(32) as u32) << 3,
    };
    let flags = if rng.below(4) == 0 {
        (rng.below(32) as u32) << 3
    } else {
        0
    };
    let dxc = if rng.below(4) == 0 {
        u32::from(rng.byte())
    } else {
        0
    };
    masks << 24 | flags << 16 | dxc << 8 | rng.below(4) as u32
}

/// A value of the register as the floating-point extension has it
/// (SA22-7832-12): the quantum mask and flag beside the five, and a
/// rounding mode of three bits, of which 4 to 6 are none. Unless
/// `valid`, one in eight has a mode that is none or a bit that is not
/// assigned, for an instruction to refuse; of those bits not the
/// decimal rounding mode's, bits 25-27, which the oracle accepts
/// (N18).
fn fpx_control(rng: &mut Rng, valid: bool) -> u32 {
    let masks = match rng.below(8) {
        0..=2 => 0,
        3 => 0xFC,
        _ => (rng.below(64) as u32) << 2,
    };
    let flags = if rng.below(4) == 0 {
        (rng.below(64) as u32) << 2
    } else {
        0
    };
    let dxc = if rng.below(4) == 0 {
        u32::from(rng.byte())
    } else {
        0
    };
    let mode = [0u32, 1, 2, 3, 7, 7][rng.below(6) as usize];
    let word = masks << 24 | flags << 16 | dxc << 8 | mode;
    if valid || rng.below(8) != 0 {
        return word;
    }
    match rng.below(3) {
        0 => word & !7 | (4 + rng.below(3) as u32),
        1 => word | [0x0200_0000u32, 0x0100_0000, 0x0002_0000, 0x0001_0000][rng.below(4) as usize],
        _ => word | [0x80u32, 0x08][rng.below(2) as usize],
    }
}

/// A case of the binary floating point: one of its 87 instructions, with numbers of its
/// operands' format in all sixteen floating-point registers and in storage, the
/// AFP-register-control bit one in seven of eight, and a value in the
/// floating-point-control register. The additional registers and that
/// register are loaded and stored on the oracle by instructions
/// ([`Case::afp`], [`Case::fpc`]). What the oracle has as the
/// floating-point extension has them is not generated: the modifier 3,
/// ones in bits 20-23 of LOAD FP INTEGER and CONVERT TO FIXED and in
/// bits 16-23 of CONVERT FROM FIXED and LOAD ROUNDED, and the
/// register's bits that SA22-7201-08 does not assign. Where the oracle differs from the
/// manual the case is not compared ([`bfp_oracle_differs`]).
fn generate_x370_bfp(rng: &mut Rng) -> Case {
    generate_bfp(rng, false)
}

/// A case of the floating-point extension: as [`generate_x370_bfp`]'s,
/// and with what that leaves out. Half of the instructions are those
/// that the extension changes or adds ([`FPX_RR`]) or SRNMB; the
/// modifiers have the 3; the instructions with a modifier field have
/// any bits in their M4 field, of which bit 21 is the
/// IEEE-inexact-exception control; and the floating-point-control
/// register and the sources of LFPC and SFPC have the extension's form
/// ([`fpx_control`]). One case in sixty-four is LFAS or SFASR with a
/// source of that form, which the run of the IEEE-exception simulation
/// does not have.
fn generate_x370_fpx(rng: &mut Rng) -> Case {
    generate_bfp(rng, true)
}

fn generate_bfp(rng: &mut Rng, extension: bool) -> Case {
    let control = |rng: &mut Rng, valid: bool| {
        if extension {
            fpx_control(rng, valid)
        } else {
            bfp_control(rng)
        }
    };
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let allowed = rng.below(8) != 0;
    let modifier = |rng: &mut Rng| {
        if rng.below(16) == 0 {
            [2u8, 8, 9, 15][rng.below(4) as usize]
        } else if extension {
            [0u8, 1, 3, 3, 4, 5, 6, 7][rng.below(8) as usize]
        } else {
            [0u8, 1, 4, 5, 6, 7][rng.below(6) as usize]
        }
    };
    // The M4 field of an instruction with a modifier: zeros without the
    // extension, any bits with it.
    let control_bits = |rng: &mut Rng| {
        if extension { rng.below(16) as u8 } else { 0 }
    };
    let field = |rng: &mut Rng, pair: bool| {
        if pair {
            [0u8, 1, 4, 5, 8, 9, 12, 13][rng.below(8) as usize]
        } else {
            rng.below(16) as u8
        }
    };
    let base = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
    match rng.below(16) {
        0 if extension && rng.below(2) == 0 => {
            // SRNMB: the address's last byte is the mode, three in four
            // one that there is.
            (insn[0], insn[1]) = (0xB2, 0xB8);
            insn[2] = rng.below(16) as u8;
            if rng.below(4) != 0 {
                insn[3] = [0u8, 1, 2, 3, 7][rng.below(5) as usize];
            }
        }
        1 if extension && rng.below(4) == 0 => {
            // LFAS, or SFASR with one of the registers 2 to 8.
            if rng.below(2) == 0 {
                (insn[0], insn[1]) = (0xB2, 0xBD);
                insn[2] = base;
            } else {
                let r1 = 2 + rng.below(7) as u8;
                (insn[0], insn[1]) = (0xB3, 0x85);
                insn[3] = r1 << 4 | insn[3] & 0xF;
                case.gpr[usize::from(r1)] = control(rng, false);
            }
        }
        0 => {
            (insn[0], insn[1]) = (0xB2, BFP_S[rng.below(3) as usize]);
            insn[2] = base;
        }
        1..=4 => {
            insn[0] = 0xED;
            insn[5] = BFP_RX[rng.below(BFP_RX.len() as u64) as usize];
            let pair = allowed && matches!(insn[5], 0x05..=0x07 | 0x12);
            insn[1] = field(rng, pair) << 4;
            insn[2] = base;
        }
        _ => {
            (insn[0], insn[1]) = (0xB3, BFP_RR[rng.below(BFP_RR.len() as u64) as usize]);
            if extension && rng.below(2) == 0 {
                insn[1] = FPX_RR[rng.below(FPX_RR.len() as u64) as usize];
            }
            let code = insn[1];
            if allowed {
                let (first, second) = match code {
                    0x05..=0x07 | 0x92 | 0x96 => (true, false),
                    0x16 | 0x40..=0x43 | 0x45..=0x4D => (true, true),
                    0x9A | 0x9E => (false, true),
                    _ => (false, false),
                };
                insn[3] = field(rng, first) << 4 | field(rng, second);
            }
            match code {
                0x47 | 0x57 | 0x5F | 0x98..=0x9A | 0x9C..=0x9E => {
                    insn[2] = modifier(rng) << 4 | control_bits(rng);
                }
                0x44..=0x46 | 0x90..=0x92 | 0x94..=0x96 if extension => {
                    insn[2] = modifier(rng) << 4 | control_bits(rng);
                }
                0x44..=0x46 | 0x94..=0x96 => insn[2] = 0,
                0x53 | 0x5B => {
                    insn[2] = insn[2] & 0xF0 | modifier(rng);
                    while allowed
                        && (insn[2] >> 4 == insn[3] >> 4
                            || insn[2] >> 4 == insn[3] & 0xF
                            || insn[3] >> 4 == insn[3] & 0xF)
                    {
                        (insn[2], insn[3]) =
                            ((rng.below(16) as u8) << 4 | insn[2] & 0xF, rng.byte());
                    }
                }
                0x84 => {
                    let r1 = 2 + rng.below(7) as u8;
                    insn[3] = r1 << 4 | insn[3] & 0xF;
                    case.gpr[usize::from(r1)] = control(rng, false);
                }
                _ => {}
            }
        }
    }
    // Numbers of the operands' format, a quarter of them near one of
    // them, equal to it or its negative.
    let (exponent, fraction) = [(8, 23), (11, 52), (15, 112)][usize::from(bfp_source(&insn))];
    let one = bfp_number(rng, exponent, fraction);
    let number = |rng: &mut Rng| match rng.below(8) {
        0 => one,
        1 => one ^ 1 << (exponent + fraction),
        2 | 3 => {
            let top = (1u128 << exponent) - 1;
            let e = ((one >> fraction & top) + u128::from(rng.below(5))).saturating_sub(2);
            let near = bfp_number(rng, exponent, fraction);
            near & !(top << fraction) | e.min(top) << fraction
        }
        _ => bfp_number(rng, exponent, fraction),
    };
    let mut registers = [0u64; 16];
    for r in 0..16 {
        match fraction {
            23 => registers[r] = (number(rng) as u64) << 32 | rng.next() & 0xFFFF_FFFF,
            52 => registers[r] = number(rng) as u64,
            _ if r & 2 == 0 => {
                let x = number(rng);
                (registers[r], registers[r + 2]) = ((x >> 64) as u64, x as u64);
            }
            _ => {}
        }
    }
    let mut afp = [0u64; 12];
    for (r, value) in registers.into_iter().enumerate() {
        if r & 0x9 == 0 {
            case.fpr[r / 2] = value;
        } else {
            afp[if r < 8 { r / 2 } else { r - 4 }] = value;
        }
    }
    case.afp = Some(afp);
    // The operand in storage: a number, or LFPC's word. TEST DATA
    // CLASS has none.
    if insn[0] == 0xED && !matches!(insn[5], 0x10..=0x12) {
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        let x = number(rng);
        if fraction == 23 {
            place(&mut case.data, addr, &(x as u32).to_be_bytes());
        } else {
            place(&mut case.data, addr, &(x as u64).to_be_bytes());
        }
    } else if matches!((insn[0], insn[1]), (0xB2, 0x9D | 0xBD)) {
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        place(&mut case.data, addr, &control(rng, false).to_be_bytes());
    }
    if rng.below(8) != 0 {
        case.cr0 |= CR0_AFP;
    }
    case.fpc = control(rng, true);
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

/// Where the oracle does not do what SA22-7201-08 says of the binary
/// floating point (H75 to H83), told by what Ferrite does with the
/// case:
/// - an overflow without its mask and with the inexact mask: the code
///   08 for an infinity too, where the manual has 0C (H75);
/// - an overflow of a short result without its mask: an infinity in
///   every rounding mode, where the manual has the greatest number for
///   some (H76);
/// - a tiny and inexact result with the inexact mask, seen of DXBR
///   and MXBR: 08 or 0C by the value rounded to the precision, not by
///   the result (H77);
/// - MULTIPLY AND ADD/SUBTRACT with a tiny exact result and the
///   underflow mask, as a product of zero and a denormalized first
///   operand give: no interruption (H78);
/// - CONVERT TO FIXED of a denormalized number: zero and exact (H79);
///   with the inexact mask the code 0C whenever the rounding is to the
///   nearest (H80);
/// - DIVIDE TO INTEGER: a remainder of zero is +0 where the quotient's
///   exponent is reduced (H81); a tiny final remainder with the
///   underflow mask is no interruption (H82); the final quotient is
///   rounded twice (H83);
/// - an interruption for an overflow or an underflow sets the inexact
///   flag to zero (H84);
/// - MULTIPLY AND ADD/SUBTRACT with more than one NaN among its
///   operands: a signaling one of the first, the second, the third
///   operand, then a quiet one of the second, the third, the first,
///   where the manual has the third before the second before the first
///   for both kinds (H85);
/// - LOAD ROUNDED of a denormalized number with the underflow mask: the
///   source's fraction as it is, not normalized (H86);
/// - with the floating-point extension: LOAD ROUNDED with a modifier
///   that is none is executed (H87); a tiny extended result that is
///   not exact is truncated by the rounding to prepare for a shorter
///   precision (H89).
///
/// In the BC mode the data-exception code is not stored, and a data
/// exception of these instructions is not compared.
fn bfp_oracle_differs(case: &Case) -> bool {
    use ferrite_arch::bfp::{self, Format, Method, Rounding};
    let Some(t) = executed(case) else {
        return false;
    };
    let storage = t[0] == 0xED;
    let code = match t[0] {
        0xB3 if BFP_RR.contains(&t[1]) || FPX_RR.contains(&t[1]) => t[1],
        0xED if BFP_RX.contains(&t[5]) => t[5],
        _ => return false,
    };
    if case.facilities != X370 || case.cr0 & CR0_AFP == 0 {
        return false; // without the control bit nothing is computed
    }
    // LOAD ROUNDED with a modifier that is none (the floating-point
    // extension's field): the oracle executes it, where the manual has
    // a specification exception (H87).
    if !storage && matches!(code, 0x44..=0x46) && !matches!(t[2] >> 4, 0 | 1 | 3..=7) {
        return true;
    }
    let (mut cpu, mem) = setup(case);
    if cpu.settle(&mem).is_err() {
        return false;
    }
    let data = match cpu.step(&mem) {
        Step::Executed | Step::ProgramInterruption(ProgramException::Per) => false,
        Step::ProgramInterruption(ProgramException::Data) => true,
        _ => return false,
    };
    if data && case.psw[1] & 0x08 == 0 {
        return true;
    }
    let dxc = if data { (cpu.fpc >> 8) as u8 } else { 0 };
    if matches!(dxc & 0xF0, 0x10 | 0x20) && case.fpc & 0x0008_0000 != 0 {
        return true;
    }
    let multiply_add = matches!(code, 0x0E | 0x0F | 0x1E | 0x1F);
    if multiply_add {
        let long = code & 0x10 != 0;
        let nan = |x: u64| {
            if long {
                x << 1 > 0xFFE0_0000_0000_0000
            } else {
                x >> 32 << 33 > 0xFF00_0000_0000_0000
            }
        };
        let (second, third) = if storage {
            match loaded_operand(case, &t, long) {
                Loaded::Number(second) => (second, case_fp(case, t[1] >> 4)),
                Loaded::Exception => return false,
                Loaded::Unknown => return true,
            }
        } else {
            (case_fp(case, t[3] & 0xF), case_fp(case, t[3] >> 4))
        };
        let first = case_fp(case, if storage { t[4] >> 4 } else { t[2] >> 4 });
        if [first, second, third]
            .into_iter()
            .filter(|&x| nan(x))
            .count()
            > 1
        {
            return true;
        }
    }
    if !storage && matches!(code, 0x44..=0x46) && dxc & 0xF0 == 0x10 {
        // A denormalized source: no exponent.
        let source = case_fp(case, t[3] & 0xF);
        let exponent = if code == 0x44 { 0x7FF0 } else { 0x7FFF };
        if source >> 48 & exponent == 0 {
            return true;
        }
    }
    let r1 = usize::from(match (multiply_add, storage) {
        (true, false) => t[2] >> 4,
        (true, true) => t[4] >> 4,
        (false, true) => t[1] >> 4,
        (false, false) => t[3] >> 4,
    });
    if data && dxc == 0x0C && cpu.fpc & 0x0020_0000 != 0 {
        return true;
    }
    // The rounding to prepare for a shorter precision of a tiny
    // extended result that is not exact, MXBR's and DXBR's: the oracle
    // truncates it, where the manual has the neighbour with an odd last
    // bit (H89). Told by the underflow flag behind a result without an
    // exponent.
    if !storage
        && matches!(code, 0x4C | 0x4D)
        && case.fpc & 7 == 7
        && !data
        && cpu.fpc & 0x0010_0000 != 0
        && cpu.fp_reg(r1) >> 48 & 0x7FFF == 0
    {
        return true;
    }
    let short = matches!(code, 0x0A | 0x0B | 0x0D | 0x0E | 0x0F | 0x17)
        || !storage && matches!(code, 0x44 | 0x46);
    if short && (!data || dxc == 0x08) && cpu.fp_reg(r1) >> 32 & 0x7FFF_FFFF == 0x7F7F_FFFF {
        return true;
    }
    if matches!(dxc, 0x08 | 0x0C) && cpu.fpc & 0x0010_0000 != 0 {
        return true;
    }
    if multiply_add && dxc == 0x10 {
        return true;
    }
    if !storage && matches!(code, 0x98..=0x9A) {
        let r2 = t[3] & 0xF;
        let (high, low) = (case_fp(case, r2), case_fp(case, (r2 + 2) & 0xF));
        let denormalized = match code {
            0x98 => high >> 55 & 0xFF == 0 && high >> 32 & 0x7F_FFFF != 0,
            0x99 => high >> 52 & 0x7FF == 0 && high << 12 != 0,
            _ => high >> 48 & 0x7FFF == 0 && (high << 16 != 0 || low != 0),
        };
        return denormalized || matches!(dxc, 0x08 | 0x0C);
    }
    // CONVERT TO LOGICAL of a number below zero whose integer is below
    // zero, with the inexact mask and without the invalid one: the
    // manual has the code 08, and the oracle 0C where the rounding
    // went away from zero, other than toward minus infinity (H90).
    if !storage && matches!(code, 0x9C..=0x9E) && dxc == 0x08 {
        let r2 = t[3] & 0xF;
        let (high, low) = (case_fp(case, r2), case_fp(case, (r2 + 2) & 0xF));
        let (format, bits) = match code {
            0x9C => (Format::Short, u128::from(high >> 32)),
            0x9D => (Format::Long, u128::from(high)),
            _ => (Format::Extended, u128::from(high) << 64 | u128::from(low)),
        };
        if bits & format.sign() != 0
            && let Some(rounding) = Rounding::of_modifier(t[2] >> 4, case.fpc, true)
            && bfp::convert_to_logical(bits, format, Method::of(rounding), 0).cc == Some(3)
        {
            return true;
        }
    }
    if !storage && matches!(code, 0x53 | 0x5B) {
        if data {
            return dxc & 0xF0 == 0x10 || matches!(dxc, 0x08 | 0x0C);
        }
        // A divisor that is a denormalized number, and partial results
        // by the manual: the oracle judges the quotient's size without
        // the leading zeros of the divisor's fraction, and has final
        // results where the quotient has only so many bits more than
        // the precision (H91).
        let divisor = case_fp(case, t[3] & 0xF);
        let denormalized = if code == 0x53 {
            divisor >> 55 & 0xFF == 0
        } else {
            divisor >> 52 & 0x7FF == 0
        };
        if cpu.psw.cc == 2 && denormalized {
            return true;
        }
        let (r3, r2) = (usize::from(t[2] >> 4), t[3] & 0xF);
        let (format, shift) = if code == 0x53 {
            (Format::Short, 32)
        } else {
            (Format::Long, 0)
        };
        let operand = |x: u64| u128::from(x >> shift);
        let (remainder, quotient) = (operand(cpu.fp_reg(r1)), operand(cpu.fp_reg(r3)));
        if cpu.psw.cc == 1 && remainder & !format.sign() == 0 {
            return true;
        }
        if cpu.psw.cc == 0
            && let Some(rounding) = Rounding::of_modifier(t[2] & 0xF, case.fpc, true)
        {
            // The quotient as a division's result, rounded, and that
            // rounded to an integer: not what the manual's is.
            let (a, b) = (operand(case_fp(case, r1 as u8)), operand(case_fp(case, r2)));
            for control in [case.fpc & 3, 0] {
                let twice = bfp::divide(a, b, format, control)
                    .result
                    .and_then(|q| bfp::load_fp_integer(q, format, Method::of(rounding), 0).result);
                if twice.is_some_and(|twice| twice != quotient) {
                    return true;
                }
            }
        }
    }
    false
}

/// LOAD FPC AND SIGNAL and SET FPC AND SIGNAL with the floating-point
/// extension's quantum flag of before and its mask in the source, and
/// no flag before it in Figure 9-21's order that signals: the manual
/// has the simulated quantum exception, the data-exception code 07,
/// and the oracle no interruption (H88). Told by what Ferrite does
/// with the case: a data exception, and none without the quantum flag
/// of before. (The code itself is not looked at: in the BC mode it is
/// stored nowhere.)
fn quantum_signal(case: &Case) -> bool {
    const FLAG_QUANTUM: u32 = 0x0004_0000;
    let Some(t) = executed(case) else {
        return false;
    };
    if !matches!((t[0], t[1]), (0xB2, 0xBD) | (0xB3, 0x85))
        || case.facilities != X370
        || case.fpc & FLAG_QUANTUM == 0
    {
        return false;
    }
    let data = |case: &Case| {
        let (mut cpu, mem) = setup(case);
        cpu.settle(&mem).is_ok()
            && cpu.step(&mem) == Step::ProgramInterruption(ProgramException::Data)
    };
    let mut without = case.clone();
    without.fpc &= !FLAG_QUANTUM;
    data(case) && !data(&without)
}

/// BRANCH AND LINK (X'45') as the target of EXECUTE RELATIVE LONG: the
/// link information has the instruction-length code 3, as everything
/// that EXECUTE RELATIVE LONG executes (SA22-7832-12, p. 6-7); the
/// oracle places 2 there, and 3 for BALR (H62).
fn bal_by_exrl(case: &Case) -> bool {
    is_exrl(case) && ex_target(case).is_some_and(|t| t[0] == 0x45)
}

/// Hercules: SET PREFIX uses bits 1-19 of the operand, as in ESA/390,
/// instead of bits 8-19 (GA22-7000-10, p. 10-40). Cases are skipped when
/// bits 1-7 of the operand may be nonzero.
fn spx_high_bits(case: &Case) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    if (t[0], t[1]) != (0xB2, 0x10) {
        return false;
    }
    let base = usize::from(t[2] >> 4);
    let addr = (if base != 0 { case.gpr[base] } else { 0 })
        .wrapping_add((u32::from(t[2] & 0xF) << 8) | u32::from(t[3]))
        & 0x00FF_FFFF;
    if !(DATA..DATA + DATA_LEN as u32 - 4).contains(&addr) {
        return true;
    }
    let o = (addr - DATA) as usize;
    case.data[o] & 0x7F != 0
}

/// Whether an operand of `insn`, the case's instruction or EXECUTE's
/// target, may touch the S/370 interval timer at location 80, which the
/// oracle decrements in real time (N2).
fn touches_interval_timer(case: &Case, insn: &[u8; 6]) -> bool {
    // What looks like a base and a displacement is an immediate.
    if !case.facilities.is_empty() && x370_without_storage(insn) {
        return false;
    }
    operand_windows(insn, &case.gpr).iter().any(|&(a, n)| {
        0x50u32.wrapping_sub(a) & 0x00FF_FFFF < n || a.wrapping_sub(0x50) & 0x00FF_FFFF < 4
    })
}

/// Clears the BC-mode ILC bits of a PSW.
fn mask_ilc(psw: &mut [u8]) {
    psw[4] &= 0x3F;
}

/// How a case ended, by its low core.
struct Ended {
    /// The access exception, if there was one: its interruption code, and
    /// the address of a translation exception.
    access: Option<(u16, u32)>,
    /// Whether PER's storage-alteration event was indicated.
    stored: bool,
    /// Whether there was a program interruption.
    interrupted: bool,
}

impl Ended {
    /// By the first X'98' bytes of storage, which were zero there before.
    fn from_low_core(case: &Case, low: &[u8]) -> Self {
        let at = if case.psw[1] & 0x08 != 0 { 0x8E } else { 0x2A };
        let code = u16::from_be_bytes([low[at], low[at + 1]]);
        let address = u32::from_be_bytes([low[0x90], low[0x91], low[0x92], low[0x93]]);
        Ended {
            access: match code & 0x7F {
                c @ (0x04 | 0x05 | 0x12) => Some((c, 0)),
                c @ (0x10 | 0x11) => Some((c, address)),
                _ => None,
            },
            stored: low[0x96] & 0x20 != 0,
            interrupted: code != 0,
        }
    }

    fn on_ferrite(case: &Case) -> Self {
        let (mut cpu, mem) = setup(case);
        cpu.step(&mem);
        let _ = cpu.settle(&mem);
        let mut low = [0u8; 0x98];
        mem.read(0, &mut low).unwrap();
        Self::from_low_core(case, &low)
    }
}

/// Whether a difference that [`compare`] found is one that the manuals
/// allow, or a known one of Hercules, which is seen by how it ended the
/// case. `what` is the difference. Asked after it, so that all other cases
/// are compared; what a case has beside its explanation is compared in one
/// like it without that.
fn explained_difference(oracle: &mut Client, case: &Case, what: &str) -> bool {
    let Some(t) = executed(case) else {
        return false;
    };
    // Ferrite ended without a result, and the oracle was not asked.
    if what.starts_with("Ferrite: ") {
        return what.contains("interruption loop") && loop_by_a_stored_psw(oracle, case);
    }
    if touches_interval_timer(case, &t) {
        return same_beside_the_interval_timer(oracle, case, &t);
    }
    let ours = Ended::on_ferrite(case);
    let theirs = Ended::from_low_core(case, &oracle.read_storage(0, 0x98).unwrap());
    other_access_exception(case, &t, &ours, &theirs)
        || clm_decided_before_the_exception(oracle, case, &t, &ours, &theirs)
        || conversion_alters_storage(oracle, case, &t, &ours, &theirs)
        || xts_block_too_long(case, &t, &ours, &theirs)
}

/// EXECUTE of an instruction with an operand at the interval timer: with
/// the displacements that lead there 512 higher, the case has to be the same
/// on both. Not compared, but taken as explained: an instruction of one byte
/// of operation code below X'40', and those of X'B2', X'B3' and X'B9', most
/// of which have no displacement.
fn same_beside_the_interval_timer(oracle: &mut Client, case: &Case, t: &[u8; 6]) -> bool {
    if t[0] < 0x40 || matches!(t[0], 0xB2 | 0xB3 | 0xB9) {
        return true;
    }
    let (target, _) = operand_windows(&case.insn, &case.gpr)[0];
    // The first displacement, the second one of the SS format, or both.
    [&[2][..], &[4], &[2, 4]].into_iter().any(|fields| {
        let mut beside = case.clone();
        for &at in fields {
            let byte = if u64::from(target) == EX_TARGET {
                &mut beside.ex_target[at]
            } else {
                &mut beside.data[(target - DATA) as usize + at]
            };
            *byte = *byte & 0xF0 | byte.wrapping_add(2) & 0x0F;
        }
        executed(&beside).is_some_and(|moved| !touches_interval_timer(&beside, &moved))
            && compare(oracle, &beside).is_none()
    })
}

/// An instruction that stores over the program new PSW and has a PER
/// event: the interruption takes the PSW stored, and if that is invalid,
/// its specification exception takes it again, without an end. The event is
/// looked for in what the instruction does without PER, and there the case
/// has to be the same on both, the PSW stored among it. Not covered: an
/// instruction that also has a program exception of its own, and the fetch
/// event of an EXECUTE target in the data area.
fn loop_by_a_stored_psw(oracle: &mut Client, case: &Case) -> bool {
    if per_events(case) == 0 {
        return false;
    }
    let mut quiet = case.clone();
    quiet.psw[0] &= !0x40;
    let (mut cpu, mem) = setup(&quiet);
    let read = |at: u32, n: usize| {
        let mut bytes = vec![0u8; n];
        mem.read(u64::from(at), &mut bytes).unwrap();
        bytes
    };
    let areas = [(0, 0x1000), (DATA, DATA_LEN)];
    let before = areas.map(|(at, n)| read(at, n));
    let registers: Vec<u32> = (0..16).map(|r| cpu.gpr[r]).collect();
    cpu.step(&mem);
    let stored = areas.iter().zip(&before).any(|(&(at, n), before)| {
        let after = read(at, n);
        (0..n).any(|i| after[i] != before[i] && in_per_area(case, at + i as u32))
    });
    let altered = (0..16).any(|r| cpu.gpr[r] != registers[r] && case.per[0] & 0x8000 >> r != 0);
    let next = CODE as u32 + ferrite_isa::length(case.insn[0]) as u32;
    let fetched =
        in_per_area(case, CODE as u32) || execute_type(case) && in_per_area(case, EX_TARGET as u32);
    let events = per_events(case);
    let event = events & 0x8 != 0 && cpu.psw.address != next
        || events & 0x4 != 0 && fetched
        || events & 0x2 != 0 && stored
        || events & 0x1 != 0 && altered;
    event && read(0x68, 8) != WAIT_PROGRAM && compare(oracle, &quiet).is_none()
}

/// Hercules ended the case with another of the access exceptions that its
/// operands have than Ferrite: of two it is unpredictable which is
/// indicated (GA22-7000-10, p. 6-30). For the instructions of the SS format
/// that move, combine, compare or pack bytes, and the decimal ones. The
/// exceptions are those that Ferrite has for each operand alone, in each
/// block of 2K.
fn other_access_exception(case: &Case, t: &[u8; 6], ours: &Ended, theirs: &Ended) -> bool {
    let (Some(ours), Some(theirs)) = (ours.access, theirs.access) else {
        return false;
    };
    let (n1, n2) = match t[0] {
        0xD1..=0xD7 => (u32::from(t[1]) + 1, u32::from(t[1]) + 1),
        0xF1..=0xF3 | 0xF8..=0xFD => (u32::from(t[1] >> 4) + 1, u32::from(t[1] & 0xF) + 1),
        _ => return false,
    };
    let windows = operand_windows(t, &case.gpr);
    let mut found = Vec::new();
    for (i, n) in [n1, n2].into_iter().enumerate() {
        let (mut at, mut left) = (windows[i].0, n);
        while left > 0 {
            let part = left.min(0x800 - (at & 0x7FF));
            // MVC or CLC of the part with itself.
            let stores = i == 0 && !matches!(t[0], 0xD5 | 0xF9);
            let mut alone = case.clone();
            let op = if stores { 0xD2 } else { 0xD5 };
            alone.insn = [op, (part - 1) as u8, 0x10, 0, 0x10, 0];
            alone.gpr[1] = at;
            found.extend(Ended::on_ferrite(&alone).access);
            at = (at + part) & 0x00FF_FFFF;
            left -= part;
        }
    }
    ours != theirs && found.contains(&ours) && found.contains(&theirs)
}

/// COMPARE LOGICAL CHARACTERS UNDER MASK whose operand crosses a block of
/// 2K, with an access exception for the bytes after it and unequal bytes
/// before: "Access exceptions may or may not be recognized for the portion
/// of a storage operand to the right of the first unequal byte"
/// (GA22-7000-10, p. 7-15). Hercules completes the instruction, which has
/// to give the PSW of the comparison of the bytes before.
/// Not covered: a case that has a PER event as well.
fn clm_decided_before_the_exception(
    oracle: &mut Client,
    case: &Case,
    t: &[u8; 6],
    ours: &Ended,
    theirs: &Ended,
) -> bool {
    if t[0] != 0xBD || ours.access.is_none() || theirs.interrupted {
        return false;
    }
    let (address, _) = operand_windows(t, &case.gpr)[0];
    let mask = t[1] & 0xF;
    let before = 0x800 - (address & 0x7FF);
    if before >= mask.count_ones() {
        return false;
    }
    // The first bytes of the mask, as many as there are in the block.
    let mut first = 0u8;
    for bit in [8, 4, 2, 1] {
        if mask & bit != 0 && first.count_ones() < before {
            first |= bit;
        }
    }
    let mut alone = case.clone();
    alone.insn = *t;
    alone.insn[1] = t[1] & 0xF0 | first;
    let (mut cpu, mem) = setup(&alone);
    if cpu.step(&mem) != Step::Executed || cpu.psw.cc == 0 {
        return false;
    }
    // CLM may be the target of an EXECUTE that is longer.
    cpu.psw.address = CODE as u32 + ferrite_isa::length(case.insn[0]) as u32;
    let mut expected = cpu.psw.to_bytes();
    let mut psw = oracle.get_state().unwrap().psw;
    if case.psw[1] & 0x08 == 0 {
        mask_ilc(&mut expected);
        mask_ilc(&mut psw);
    }
    psw[..8] == expected && compare(oracle, &alone).is_none()
}

/// CU14 or CUTFU with PER's storage-alteration event, which is for any byte
/// stored within the area (GA22-7000-10, p. 4-19). Hercules reports it for
/// the first operand's first byte and a few others at a boundary of 2K, and
/// for that first byte also when nothing is stored (H230). Whether there is
/// an event is found by the bytes that Ferrite stores, from R1's address
/// before to the one after. With the event masked off the case has to be the
/// same on both.
fn conversion_alters_storage(
    oracle: &mut Client,
    case: &Case,
    t: &[u8; 6],
    ours: &Ended,
    theirs: &Ended,
) -> bool {
    if !matches!((t[0], t[1]), (0xB9, 0xB0) | (0xB2, 0xA7)) || ours.stored == theirs.stored {
        return false;
    }
    let r1 = usize::from(t[3] >> 4);
    let first = case.gpr[r1] & 0x00FF_FFFF;
    let (mut cpu, mem) = setup(case);
    cpu.step(&mem);
    let stored = cpu.gpr[r1].wrapping_sub(first) & 0x00FF_FFFF;
    let event = (0..stored).any(|i| in_per_area(case, first.wrapping_add(i) & 0x00FF_FFFF));
    let known = if ours.stored {
        event && !in_per_area(case, first)
    } else {
        stored == 0 && in_per_area(case, first)
    };
    let mut masked = case.clone();
    masked.per[0] &= !0x2000_0000;
    known && compare(oracle, &masked).is_none()
}

/// PCC's Compute XTS Parameter: Hercules accesses 16 bytes after the
/// parameter block, and has their access exception (H231). Not covered: a
/// case in which Ferrite has a PER event other than for storage.
fn xts_block_too_long(case: &Case, t: &[u8; 6], ours: &Ended, theirs: &Ended) -> bool {
    let code = case.gpr[0] & 0x7F;
    if (t[0], t[1]) != (0xB9, PCC)
        || !matches!(code, 50 | 52 | 58 | 60)
        || ours.interrupted && !ours.stored
        || ours.access.is_some()
        || theirs.access.is_none()
    {
        return false;
    }
    // The key, with its verification pattern for 58 and 60, and four
    // fields of 16 bytes.
    let length = msa_key_bytes(code) + 4 * 16;
    // The exception has to be the one of the bytes after the block.
    let mut after = case.clone();
    after.insn = [0xD2, 15, 0x10, 0, 0x10, 0];
    after.gpr[1] = case.gpr[1].wrapping_add(length) & 0x00FF_FFFF;
    Ended::on_ferrite(&after).access == theirs.access
}

/// Whether an address is in the area of PER's control registers 10 and 11.
fn in_per_area(case: &Case, address: u32) -> bool {
    let (start, end) = (case.per[1] & 0x00FF_FFFF, case.per[2] & 0x00FF_FFFF);
    if start <= end {
        (start..=end).contains(&address)
    } else {
        address >= start || address <= end
    }
}

/// Compares one case; returns a description of the first difference.
fn compare(oracle: &mut Client, case: &Case) -> Option<String> {
    let (mut cpu, mem) = setup(case);
    oracle.reset(Arch::S370, true).expect("reset");
    oracle.load(CODE, &case.insn).unwrap();
    oracle.load(EX_TARGET, &case.ex_target).unwrap();
    oracle.load(u64::from(DATA), &case.data).unwrap();
    oracle.load(0x68, &WAIT_PROGRAM).unwrap();
    oracle.load(0x60, &WAIT_SVC).unwrap();
    for (i, &k) in case.keys.iter().enumerate() {
        oracle
            .set_keys(u64::from(DATA) + 2048 * i as u64, &[k])
            .unwrap();
    }
    if let Some(d) = &case.dat {
        for (addr, bytes) in &d.tables {
            oracle.load(*addr, bytes).unwrap();
        }
    }
    // The additional floating-point registers, loaded by instructions:
    // SET_STATE leaves them. The loads leave a reference bit.
    let afp_state = |at: u64| {
        let mut s = CpuState::new(Arch::S370);
        s.psw[5..8].copy_from_slice(&at.to_be_bytes()[5..]);
        s.cr[0] = u64::from(CR0_AFP);
        s.gpr[1] = AFP_AREA + 0x100;
        s
    };
    if let Some(afp) = &case.afp {
        oracle.load(AFP_AREA, &afp_code()).unwrap();
        let numbers: Vec<u8> = afp.iter().flat_map(|n| n.to_be_bytes()).collect();
        oracle.load(AFP_AREA + 0x100, &numbers).unwrap();
        oracle
            .load(AFP_AREA + 0x160, &case.fpc.to_be_bytes())
            .unwrap();
        oracle.set_state(&afp_state(AFP_AREA)).unwrap();
        let r = oracle
            .step(AFP_STEPS, Duration::from_secs(5))
            .expect("oracle step");
        assert_eq!(
            r.executed, AFP_STEPS,
            "the loads of the additional registers"
        );
        oracle.set_keys(AFP_AREA, &[0]).unwrap();
    }
    oracle.set_state(&oracle_state(&cpu)).unwrap();
    oracle.changed_pages(true).unwrap();

    // A case whose first instruction cannot be fetched compares only the
    // initial state of the oracle (H11 aside, Hercules then advances the
    // address of a nullified fetch).
    if cpu.settle(&mem).unwrap() > 0 {
        return None;
    }
    let step = cpu.step(&mem);
    if let Step::Unimplemented(what) = &step {
        if execute_type(case) {
            return None; // an EX target outside the implemented set
        }
        return Some(format!("Ferrite: unimplemented: {what}"));
    }
    if let Err(what) = cpu.settle(&mem) {
        return Some(format!("Ferrite: {what}"));
    }
    // Hercules stores result bytes of EDIT before a segment- or
    // page-translation exception for the source, which nullifies (H12).
    let nullified = matches!(
        step,
        Step::ProgramInterruption(
            ProgramException::SegmentTranslation | ProgramException::PageTranslation
        )
    );
    if nullified && executed(case).is_some_and(|t| is_edit(t[0])) {
        return None;
    }
    // The CPU timer and STCK values; also when PER alone ends the
    // instruction.
    let clock_bytes = if matches!(
        step,
        Step::Executed | Step::ProgramInterruption(ProgramException::Per)
    ) {
        clock_stores(case)
    } else {
        Vec::new()
    };
    if case.dat.is_some() && !clock_bytes.is_empty() {
        return None; // the stored clock value is at a translated address
    }
    // Hercules reports no general-register-alteration event for an
    // instruction completed with an exception (H19), and no
    // storage-alteration event for a terminated EDIT, for a translate
    // of extended-translation facility 2 that an exception terminates
    // after it has stored characters, for an UPDATE TREE that an
    // exception ends after units of operation that stored, or for an
    // instruction of the message-security assist that an exception
    // terminates after it has processed blocks (H23); nor any event of
    // the completed units of MOVE LONG and COMPARE LOGICAL LONG that an
    // exception ends (H23).
    if let Step::ProgramInterruption(e) = step {
        use ProgramException as P;
        let completed = matches!(
            e,
            P::FixedPointOverflow
                | P::DecimalOverflow
                | P::ExponentOverflow
                | P::ExponentUnderflow
                | P::Significance
        );
        let events = per_events(case);
        let edit = executed(case).is_some_and(|t| {
            is_edit(t[0])
                || case.facilities == X370
                    && (t[0] == 0xB9 && matches!(t[1], 0x90..=0x93)
                        || (t[0], t[1]) == (0x01, 0x02)
                        || t[0] == 0xB9 && MSA.contains(&t[1]))
        });
        let long = executed(case).is_some_and(|t| matches!(t[0], 0x0E | 0x0F));
        if completed && events & 0x1 != 0
            || edit && e != P::Per && events & 0x2 != 0
            || long && e != P::Per && events & 0x3 != 0
        {
            return None;
        }
    }
    let r = oracle.step(1, Duration::from_secs(5)).expect("oracle step");

    // The CPU timer runs in real time on the oracle.
    let mut theirs = r.state.clone();
    theirs.cpu_timer = 0;
    let mut ours = oracle_state(&cpu);
    ours.cpu_timer = 0;
    let ex_ilc = deviation(case) == Deviation::ExTargetIlc
        && matches!(step, Step::ProgramInterruption(_) | Step::SupervisorCall(_));
    if ex_ilc {
        mask_ilc(&mut ours.psw);
        mask_ilc(&mut theirs.psw);
    }
    let dev = deviation(case);
    if matches!(dev, Deviation::ClclZeroLength | Deviation::ClclSamePair) {
        for r in clcl_zero_lengths(case) {
            ours.gpr[r] &= 0x00FF_FFFF;
            theirs.gpr[r] &= 0x00FF_FFFF;
        }
    }
    if dev == Deviation::ClclSamePair && matches!(step, Step::ProgramInterruption(_)) {
        let r = usize::from(case.insn[1] >> 4) + 1;
        ours.gpr[r] = 0;
        theirs.gpr[r] = 0;
    }
    // EDMK ended by an access or data exception: GR1 is a result field of
    // a terminated operation, and Hercules does not set it consistently.
    if executed(case).is_some_and(|t| t[0] == 0xDF)
        && matches!(
            step,
            Step::ProgramInterruption(
                ProgramException::Protection
                    | ProgramException::Addressing
                    | ProgramException::Data
            )
        )
    {
        ours.gpr[1] = 0;
        theirs.gpr[1] = 0;
    }
    for r in mxdr_low_part(case) {
        ours.fpr[r] = 0;
        theirs.fpr[r] = 0;
    }
    // MONITOR CALL in BC mode, also as EXECUTE's target: Hercules stores
    // neither the monitor class nor the monitor code (H5).
    let monitor_bc = case.psw[1] & 0x08 == 0
        && executed(case).is_some_and(|t| t[0] == 0xAF)
        && step == Step::ProgramInterruption(ProgramException::MonitorEvent);
    if ours != theirs {
        let mut diff = String::new();
        if ours.psw != theirs.psw {
            diff += &format!(
                "\n    PSW    ferrite {} oracle {}",
                hex(&ours.psw[..8]),
                hex(&theirs.psw[..8])
            );
        }
        for i in 0..16 {
            if ours.gpr[i] != theirs.gpr[i] {
                diff += &format!(
                    "\n    GPR{i:<2}  ferrite {:08X} oracle {:08X}",
                    ours.gpr[i], theirs.gpr[i]
                );
            }
        }
        for i in 0..16 {
            if ours.cr[i] != theirs.cr[i] {
                diff += &format!(
                    "\n    CR{i:<3}  ferrite {:08X} oracle {:08X}",
                    ours.cr[i], theirs.cr[i]
                );
            }
        }
        if (ours.prefix, ours.clock_comparator) != (theirs.prefix, theirs.clock_comparator) {
            diff += &format!(
                "\n    prefix/clock comparator ferrite {:X}/{:X} oracle {:X}/{:X}",
                ours.prefix, ours.clock_comparator, theirs.prefix, theirs.clock_comparator
            );
        }
        for i in (0..8).step_by(2) {
            if ours.fpr[i] != theirs.fpr[i] {
                diff += &format!(
                    "\n    FPR{i}   ferrite {:016X} oracle {:016X}",
                    ours.fpr[i], theirs.fpr[i]
                );
            }
        }
        return Some(format!("{step:?}; state differs:{diff}"));
    }
    // Hercules sets the change bit when it checks a store operand, even if
    // an exception then prevents the store; the architecture sets it only
    // on a store. Extra oracle pages are accepted if their contents agree.
    let oracle_pages = oracle.changed_pages(false).unwrap();
    let ferrite_pages = mem.changed_pages();
    if !ferrite_pages.iter().all(|p| oracle_pages.contains(p)) {
        return Some(format!(
            "{step:?}; changed pages differ: ferrite {ferrite_pages:X?} oracle {oracle_pages:X?}"
        ));
    }
    for page in oracle_pages {
        let mut ours = vec![0u8; PAGE as usize];
        mem.read(page, &mut ours).unwrap();
        let mut theirs = oracle.read_storage(page, PAGE as u32).unwrap();
        if page == 0 {
            // The interval timer at location 80, and the CPU timer stored
            // by store status at 216, run in real time on the oracle (N2).
            for range in [0x50..0x54, 216..224] {
                ours[range.clone()].fill(0);
                theirs[range].fill(0);
            }
            if monitor_bc {
                // Monitor class and code.
                ours[148..160].fill(0);
                theirs[148..160].fill(0);
            }
            if ex_ilc {
                // SVC and program old PSW at X'20' and X'28' (BC mode),
                // and the ILC bytes of the EC-mode identifications.
                for at in [0x20, 0x28] {
                    mask_ilc(&mut ours[at..at + 8]);
                    mask_ilc(&mut theirs[at..at + 8]);
                }
                for at in [0x89, 0x8D] {
                    ours[at] = 0;
                    theirs[at] = 0;
                }
            }
        }
        for &a in &clock_bytes {
            if (page..page + PAGE).contains(&a) {
                ours[(a - page) as usize] = 0;
                theirs[(a - page) as usize] = 0;
            }
        }
        if let Some(i) = (0..ours.len()).find(|&i| ours[i] != theirs[i]) {
            let end = (i + 8).min(ours.len());
            return Some(format!(
                "{step:?}; storage differs at {:#x}: ferrite {} oracle {}",
                page + i as u64,
                hex(&ours[i..end]),
                hex(&theirs[i..end])
            ));
        }
    }
    // The additional floating-point registers, stored by instructions:
    // not when the case stored into what stores them.
    if case.afp.is_some() && !ferrite_pages.contains(&(AFP_AREA & !(PAGE - 1))) {
        oracle.set_state(&afp_state(AFP_AREA + 0x40)).unwrap();
        let r = oracle
            .step(AFP_STEPS, Duration::from_secs(5))
            .expect("oracle step");
        assert_eq!(
            r.executed, AFP_STEPS,
            "the stores of the additional registers"
        );
        let stored = oracle.read_storage(AFP_AREA + 0x200, 100).unwrap();
        let theirs = u32::from_be_bytes(stored[96..100].try_into().unwrap());
        if cpu.fpc != theirs {
            return Some(format!(
                "{step:?}; fpc: ferrite {:08X} oracle {theirs:08X}",
                cpu.fpc
            ));
        }
        let masked = mxdr_low_part(case);
        for (i, r) in AFP_REGISTERS.iter().enumerate() {
            let theirs = u64::from_be_bytes(stored[8 * i..8 * i + 8].try_into().unwrap());
            if cpu.afp[i] != theirs && !masked.contains(&usize::from(*r)) {
                return Some(format!(
                    "{step:?}; fpr {r}: ferrite {:016X} oracle {theirs:016X}",
                    cpu.afp[i]
                ));
            }
        }
    }
    None
}

/// Prints the storage operands of a case before execution, and after
/// execution on Ferrite and on the oracle.
fn dump(oracle: &mut Client, case: &Case) {
    eprintln!("{}", describe(case));
    let windows = operand_windows(&case.insn, &case.gpr);
    let before: Vec<Vec<u8>> = windows
        .iter()
        .map(|&(a, n)| {
            let (_, mem) = setup(case);
            let mut b = vec![0u8; n.min(272) as usize];
            mem.read(u64::from(a), &mut b).ok();
            b
        })
        .collect();
    compare(oracle, case);
    let (mut cpu, mem) = setup(case);
    cpu.settle(&mem).ok();
    cpu.step(&mem);
    if let Some(d) = &case.dat {
        eprintln!(
            "  DAT format {:02X} cr0 {:08X} cr1 {:08X} cr7 {:08X}",
            d.format >> 19,
            cpu.cr[0],
            d.cr1,
            d.cr7
        );
    }
    if let Some(d) = &case.dat {
        for (addr, bytes) in &d.tables {
            let n = bytes.len().min(64);
            eprintln!(
                "  table {addr:06X} ({} bytes): {}",
                bytes.len(),
                hex(&bytes[..n])
            );
        }
    }
    for (a, n) in [(0x20u64, 16u32), (0x88, 16)] {
        let mut ours = vec![0u8; n as usize];
        mem.read(a, &mut ours).ok();
        let theirs = oracle.read_storage(a, n).unwrap_or_default();
        eprintln!(
            "  low core {a:03X}: ferrite {} oracle {}",
            hex(&ours),
            hex(&theirs)
        );
    }
    for (i, &(a, n)) in windows.iter().enumerate() {
        let n = n.min(272);
        let mut ours = vec![0u8; n as usize];
        mem.read(u64::from(a), &mut ours).ok();
        let theirs = oracle.read_storage(u64::from(a), n).unwrap_or_default();
        eprintln!("  operand {} at {a:06X}", i + 1);
        eprintln!("    before  {}", hex(&before[i]));
        eprintln!("    ferrite {}", hex(&ours));
        eprintln!("    oracle  {}", hex(&theirs));
    }
}

/// `FERRITE_FUZZ_SEED`, decimal or hexadecimal with `0x`; unset or empty,
/// the fixed seed. Anything else is an error: the run would compare other
/// cases than the ones asked for.
fn seed() -> u64 {
    let value = std::env::var("FERRITE_FUZZ_SEED").unwrap_or_default();
    parse_seed(&value).unwrap_or_else(|| panic!("FERRITE_FUZZ_SEED={value} is not a number"))
}

fn parse_seed(value: &str) -> Option<u64> {
    match value.strip_prefix("0x") {
        _ if value.is_empty() => Some(0x5EED_0370),
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => value.parse().ok(),
    }
}

#[test]
fn a_seed_is_decimal_or_hexadecimal() {
    // CI's run for a pull request gives the empty value.
    assert_eq!(parse_seed(""), Some(0x5EED_0370));
    assert_eq!(parse_seed("0x5EED0370"), Some(0x5EED_0370));
    assert_eq!(parse_seed("188"), Some(188));
    assert_eq!(parse_seed("5EED0370"), None);
    assert_eq!(parse_seed("0x"), None);
}

/// A run of `generate`'s cases on Ferrite alone: no panics, no
/// unimplemented instructions.
fn smoke(generate: fn(&mut Rng) -> Case) {
    let mut rng = Rng(seed());
    for _ in 0..2000 {
        let case = generate(&mut rng);
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        if let Step::Unimplemented(what) = cpu.step(&mem) {
            // An EX target outside the implemented set is not an error.
            if !execute_type(&case) && !unpredictable(&case) {
                panic!("unimplemented: {what}\n{}", describe(&case));
            }
        }
        if let Err(what) = cpu.settle(&mem) {
            panic!("{what}\n{}", describe(&case));
        }
    }
}

#[test]
fn ferrite_smoke() {
    smoke(generate);
}

#[test]
fn x370_smoke() {
    smoke(generate_x370);
    smoke(generate_ipm_dxr);
    // Every one of the twenty is generated, alone and by EXECUTE.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..6000 {
        let case = generate_x370(&mut rng);
        let t = if case.insn[0] == 0x44 {
            case.ex_target
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        if let Some(i) = S370_TABLES.lookup_for(t[0], t[1], &installed) {
            seen.insert((i.mnemonic, case.insn[0] == 0x44));
        }
    }
    assert_eq!(seen.len(), 40, "{seen:?}");
}

#[test]
fn x370_n3_smoke() {
    smoke(generate_x370_n3);
    // Every one of the eighteen is generated, alone and by EXECUTE.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..6000 {
        let case = generate_x370_n3(&mut rng);
        let t = if case.insn[0] == 0x44 {
            case.ex_target
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(i.facility.id, "n3-instructions");
        seen.insert((i.mnemonic, case.insn[0] == 0x44));
    }
    assert_eq!(seen.len(), 36, "{seen:?}");
}

#[test]
fn x370_z_smoke() {
    smoke(generate_x370_z);
    // Every one of the 27 is generated, alone and by EXECUTE.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..8000 {
        let case = generate_x370_z(&mut rng);
        let t = if case.insn[0] == 0x44 {
            case.ex_target
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert!(
            matches!(
                i.facility.id,
                "long-displacement" | "hercules-halfword-immediates"
            ),
            "{}",
            i.mnemonic
        );
        seen.insert((i.mnemonic, case.insn[0] == 0x44));
    }
    assert_eq!(seen.len(), 54, "{seen:?}");
}

#[test]
fn x370_extimm_smoke() {
    smoke(generate_x370_extimm);
    // Every one of the seventeen is generated, alone and by EXECUTE.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..8000 {
        let case = generate_x370_extimm(&mut rng);
        let t = if case.insn[0] == 0x44 {
            case.ex_target
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(i.facility.id, "extended-immediate", "{}", i.mnemonic);
        seen.insert((i.mnemonic, case.insn[0] == 0x44));
    }
    assert_eq!(seen.len(), 34, "{seen:?}");
}

#[test]
fn x370_distinct_smoke() {
    smoke(generate_x370_distinct);
    // Every one of the thirteen is generated, alone and by EXECUTE.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..8000 {
        let case = generate_x370_distinct(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let t = if by_execute {
            ex_target(&case).expect("a target")
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(i.facility.id, "distinct-operands", "{}", i.mnemonic);
        seen.insert((i.mnemonic, by_execute));
    }
    assert_eq!(seen.len(), 26, "{seen:?}");
}

#[test]
fn x370_onc_smoke() {
    smoke(generate_x370_onc);
    // Each of the three is generated, alone and by EXECUTE, with the
    // condition met and not met.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..4000 {
        let case = generate_x370_onc(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let t = if by_execute {
            ex_target(&case).expect("a target")
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(i.facility.id, "load-store-on-condition-1", "{}", i.mnemonic);
        let m3 = if t[0] == 0xB9 { t[2] >> 4 } else { t[1] & 0xF };
        let cc = if case.psw[1] & 0x08 != 0 {
            case.psw[2] >> 4 & 3
        } else {
            case.psw[4] >> 4 & 3
        };
        seen.insert((i.mnemonic, by_execute, m3 & (8 >> cc) != 0));
    }
    assert_eq!(seen.len(), 12, "{seen:?}");
}

#[test]
fn x370_interlocked_smoke() {
    smoke(generate_x370_interlocked);
    // Each of the six is generated, alone and by EXECUTE, with its
    // operands on a word boundary and not.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut skipped = 0;
    for _ in 0..4000 {
        let case = generate_x370_interlocked(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let t = if by_execute {
            ex_target(&case).expect("a target")
        } else {
            case.insn
        };
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(i.facility.id, "interlocked-access-1", "{}", i.mnemonic);
        let aligned = operand_windows(&t, &case.gpr)
            .iter()
            .all(|(address, _)| address & 3 == 0);
        seen.insert((i.mnemonic, by_execute, aligned));
        // What Hercules has otherwise (H63) is LPD's alone.
        if lpd_off_a_word_boundary(&case) {
            assert_eq!((i.mnemonic, aligned), ("LPD", false));
            skipped += 1;
        }
    }
    assert_eq!(seen.len(), 24, "{seen:?}");
    assert!((40..400).contains(&skipped), "{skipped}");
}

#[test]
fn x370_csst_smoke() {
    smoke(generate_x370_csst);
    // CSST is generated alone and by EXECUTE, with the function code 0
    // and others, each store characteristic, and with the first operand
    // equal to R3 and not.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut skipped_1, mut skipped_events) = (0, 0);
    for _ in 0..4000 {
        let case = generate_x370_csst(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let t = csst(&case).expect("CSST");
        let installed = setup(&case).0.facilities;
        let i = S370_TABLES
            .lookup_for(t[0], S370_TABLES.second_byte(&t), &installed)
            .expect("an instruction of the catalogue");
        assert_eq!(
            (i.mnemonic, i.facility.id),
            ("CSST", "compare-and-swap-and-store")
        );
        let (first, _) = operand_windows(&t, &case.gpr)[0];
        let equal = (DATA..DATA + DATA_LEN as u32 - 4).contains(&first) && {
            let o = (first - DATA) as usize;
            case.data[o..o + 4] == case.gpr[usize::from(t[1] >> 4)].to_be_bytes()
        };
        let function = (case.gpr[0] as u8).min(3);
        let characteristic = ((case.gpr[0] >> 8) as u8).min(5);
        seen.insert((by_execute, function, characteristic, equal));
        skipped_1 += usize::from(csst_function_code_1(&case));
        skipped_events += usize::from(csst_unequal_with_storage_events(&case));
    }
    // The function code 0 with each characteristic, equal and not,
    // alone and by EXECUTE.
    for by_execute in [false, true] {
        for characteristic in 0..5 {
            for equal in [false, true] {
                assert!(
                    seen.contains(&(by_execute, 0, characteristic, equal)),
                    "{by_execute} {characteristic} {equal}"
                );
            }
        }
    }
    assert!(seen.iter().any(|s| s.1 == 1) && seen.iter().any(|s| s.1 >= 2));
    assert!((100..600).contains(&skipped_1), "{skipped_1}");
    assert!((20..1200).contains(&skipped_events), "{skipped_events}");
}

#[test]
fn x370_gie_smoke() {
    smoke(generate_x370_gie);
    // Every one of the thirty-nine and EXECUTE RELATIVE LONG is
    // generated, alone and by EXECUTE, and each of the forty as the
    // target of EXECUTE RELATIVE LONG.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut targets = std::collections::BTreeSet::new();
    for _ in 0..40_000 {
        let case = generate_x370_gie(&mut rng);
        let installed = setup(&case).0.facilities;
        let name = |t: &[u8; 6]| {
            S370_TABLES
                .lookup_for(t[0], S370_TABLES.second_byte(t), &installed)
                .filter(|i| {
                    ["general-instructions-extension", "execute-extensions"]
                        .contains(&i.facility.id)
                })
                .map(|i| i.mnemonic)
        };
        let t = if case.insn[0] == 0x44 {
            case.ex_target
        } else {
            case.insn
        };
        seen.insert((name(&t).expect("one of the forty"), case.insn[0] == 0x44));
        if is_exrl(&case)
            && ex_target(&case).is_some()
            && let Some(target) = name(&case.ex_target)
        {
            targets.insert(target);
        }
    }
    assert_eq!(seen.len(), 80, "{seen:?}");
    assert_eq!(targets.len(), 40, "{targets:?}");
}

#[test]
fn x370_storage_smoke() {
    smoke(generate_x370_storage);
    // Every one of the nine is generated, alone and by EXECUTE, and
    // every condition code of each that has it.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut ends = std::collections::BTreeSet::new();
    for _ in 0..20000 {
        let case = generate_x370_storage(&mut rng);
        let Some((_, op)) = storage_executed(&case) else {
            continue;
        };
        seen.insert((op, case.insn[0] == 0x44));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        if cpu.step(&mem) == Step::Executed {
            ends.insert((op, cpu.psw.cc));
        }
    }
    assert_eq!(seen.len(), 18, "{seen:X?}");
    let expected: Vec<(u16, u8)> = [
        (0xA800, vec![0, 1, 2, 3]),
        (0xA900, vec![0, 1, 2, 3]),
        (0xB241, vec![0, 3]),
        (0xB255, vec![1, 3]),
        (0xB25D, vec![0, 1, 2, 3]),
        (0xB25E, vec![1, 2, 3]),
        (0xB2A5, vec![0, 1, 3]),
        (0xB2A6, vec![0, 1]),
        (0xB2A7, vec![0, 1, 2]),
    ]
    .into_iter()
    .flat_map(|(op, ccs)| ccs.into_iter().map(move |cc| (op, cc)))
    .collect();
    for e in &expected {
        assert!(ends.contains(e), "no case of {e:X?}: {ends:X?}");
    }
}

#[test]
fn x370_sqrt_smoke() {
    smoke(generate_x370_sqrt);
    // Both are generated, alone and by EXECUTE, with a root, with a
    // zero, with the exception and with a register that S/370 has not,
    // which control register 0 does not allow in these cases.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut additional = 0;
    for _ in 0..8000 {
        let case = generate_x370_sqrt(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let before = cpu.fpr;
        let step = cpu.step(&mem);
        // The instruction as it was executed: by EXECUTE with R1's byte.
        let mut t = executed(&case).expect("an instruction");
        if by_execute && case.insn[1] >> 4 != 0 {
            t[1] |= case.gpr[usize::from(case.insn[1] >> 4)] as u8;
        }
        if (t[0], t[1] & 0xFE) != (0xB2, 0x44) {
            continue; // EXECUTE itself failed
        }
        additional += usize::from(t[3] & 0x99 != 0);
        let end = match step {
            Step::Executed if cpu.fpr == before => "as it was",
            Step::Executed => "a root",
            Step::ProgramInterruption(ProgramException::SquareRoot) => "less than zero",
            Step::ProgramInterruption(ProgramException::Data) => "no register",
            _ => continue,
        };
        seen.insert((t[1], by_execute, end));
    }
    for op in [0x44u8, 0x45] {
        for by_execute in [false, true] {
            for end in ["a root", "less than zero", "no register"] {
                assert!(
                    seen.contains(&(op, by_execute, end)),
                    "{op:02X} {by_execute} {end}"
                );
            }
        }
    }
    // The registers that S/370 has not are one case in eight.
    assert!((500..1500).contains(&additional), "{additional}");
}

#[test]
fn x370_fps_smoke() {
    smoke(generate_x370_fps);
    // Each of the four is generated, alone and by EXECUTE, executed
    // with an additional register and refused with one.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..8000 {
        let case = generate_x370_fps(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        if (t[0], t[1] & 0xFC) != (0xB3, 0x70) {
            continue; // EXECUTE itself failed
        }
        let fields = if t[1] == 0x72 {
            t[2] >> 4 | t[3] | t[3] >> 4
        } else {
            t[3] | t[3] >> 4
        };
        let end = match step {
            Step::Executed if fields & 0x9 != 0 => "an additional register",
            Step::Executed => "one of the four",
            Step::ProgramInterruption(ProgramException::Data) => "not allowed",
            _ => continue,
        };
        seen.insert((t[1], by_execute, end));
    }
    for op in 0x70u8..=0x73 {
        for by_execute in [false, true] {
            for end in ["an additional register", "one of the four", "not allowed"] {
                assert!(
                    seen.contains(&(op, by_execute, end)),
                    "{op:02X} {by_execute} {end}"
                );
            }
        }
    }
}

#[test]
fn x370_bfpe_smoke() {
    smoke(generate_x370_bfpe);
    // Each kind of instruction is generated with an additional register
    // that the control bit allows, with one that it does not, and with
    // a register that is no pair; some have both conditions, which are
    // not compared.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut both, mut by_execute) = (0, 0);
    for _ in 0..8000 {
        let case = generate_x370_bfpe(&mut rng);
        assert!(case.afp.is_some());
        both += usize::from(specification_and_afp_register(&case));
        by_execute += usize::from(case.insn[0] == 0x44);
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        let operands = fp_operands(&t);
        if !operands.iter().any(|&(r, _)| r & 0x9 != 0) {
            continue;
        }
        let kind = match t[0] {
            0xB2 => "RRE",
            0x20..=0x3F => "RR",
            _ => "RX",
        };
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) if case.cr0 & CR0_AFP == 0 => {
                "not allowed"
            }
            Step::ProgramInterruption(ProgramException::Specification) => "no pair",
            _ => continue,
        };
        seen.insert((kind, end));
    }
    for kind in ["RRE", "RR", "RX"] {
        for end in ["executed", "not allowed", "no pair"] {
            assert!(seen.contains(&(kind, end)), "{kind} {end}");
        }
    }
    assert!((20..800).contains(&both), "{both}");
    assert!((500..1500).contains(&by_execute), "{by_execute}");
}

#[test]
fn x370_etf3_smoke() {
    smoke(generate_x370_etf3);
    // Every one of the eight is generated, alone and by EXECUTE, and
    // every condition code of each that sets it.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut ends = std::collections::BTreeSet::new();
    let mut skipped = 0;
    for _ in 0..20000 {
        let case = generate_x370_etf3(&mut rng);
        let Some((_, op)) = etf3_executed(&case) else {
            continue;
        };
        seen.insert((op, case.insn[0] == 0x44));
        skipped += usize::from(etf3_deviation(&case));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        if cpu.step(&mem) == Step::Executed {
            ends.insert((op, cpu.psw.cc));
        }
    }
    assert_eq!(seen.len(), 16, "{seen:X?}");
    let expected: Vec<(u8, u8)> = [
        (0xB0, vec![0, 1, 2]),
        (0xB1, vec![0, 1]),
        (0xB2, vec![0, 1, 2]),
        (0xB3, vec![0, 1, 2]),
        (0xBE, vec![1, 2]),
        (0xD0, vec![0, 1, 2]),
        (0xBF, vec![0, 1, 3]),
        (0xBD, vec![0, 1, 3]),
    ]
    .into_iter()
    .flat_map(|(op, ccs)| ccs.into_iter().map(move |cc| (op, cc)))
    .collect();
    for e in &expected {
        assert!(ends.contains(e), "no case of {e:X?}: {ends:X?}");
    }
    // The oracle's own differences leave most cases to compare.
    assert!(skipped < 5000, "{skipped}");
}

#[test]
fn x370_msa_smoke() {
    smoke(generate_x370_msa);
    // Each of the eleven, alone and by EXECUTE, with each condition code
    // that it sets, and the special conditions; the oracle's own
    // differences leave most cases to compare.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut ends = std::collections::BTreeSet::new();
    let mut codes = std::collections::BTreeSet::new();
    let mut skipped = 0;
    for _ in 0..20000 {
        let case = generate_x370_msa(&mut rng);
        let Some(t) = executed(&case) else {
            continue;
        };
        seen.insert((t[1], case.insn[0] == 0x44));
        skipped += usize::from(msa_deviation(&case));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        match cpu.step(&mem) {
            Step::Executed => {
                ends.insert((t[1], cpu.psw.cc));
                codes.insert((t[1], case.gpr[0] & 0x7F));
            }
            Step::ProgramInterruption(ProgramException::Specification) => {
                ends.insert((t[1], 6));
            }
            _ => {}
        }
    }
    assert_eq!(seen.len(), 22, "{seen:X?}");
    // Extension 2's, 3's and 4's functions are executed, and PCKMO's
    // and PCC's.
    for code in [
        (0x2E, 19),
        (0x2E, 20),
        (0x2F, 19),
        (0x2F, 20),
        (0x3E, 3),
        (0x3F, 3),
        (0x2E, 9),
        (0x2E, 28),
        (0x2F, 11),
        (0x2F, 26),
        (0x1E, 10),
        (PCKMO, 0),
        (PCKMO, 1),
        (PCKMO, 20),
        (KMF, 18),
        (KMF, 9),
        (0x2B, 26),
        (KMCTR, 1),
        (KMCTR, 0),
        (0x2E, 50),
        (0x2E, 60),
        (0x3E, 65),
        (0x1E, 18),
        (0x1E, 28),
        (PCC, 0),
        (PCC, 1),
        (PCC, 52),
        (PCC, 26),
        (PRNO, 0),
        (PRNO, 3),
        (PRNO, 112),
        (PRNO, 114),
    ] {
        assert!(codes.contains(&code), "no case of {code:X?}: {codes:X?}");
    }
    for op in MSA {
        for end in [0, 3, 6] {
            assert!(
                ends.contains(&(op, end)),
                "no case of {op:X} {end}: {ends:X?}"
            );
        }
    }
    for end in [0, 1, 2, 6] {
        assert!(
            ends.contains(&(PCC, end)),
            "no case of PCC {end}: {ends:X?}"
        );
    }
    for end in [0, 6] {
        assert!(
            ends.contains(&(PRNO, end)),
            "no case of PRNO {end}: {ends:X?}"
        );
    }
    assert!(skipped < 5000, "{skipped}");
}

#[test]
fn x370_etf2_smoke() {
    smoke(generate_x370_etf2);
    // Every one of the eleven is generated, alone and by EXECUTE, and
    // every condition code of each that sets it.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut ends = std::collections::BTreeSet::new();
    for _ in 0..20000 {
        let case = generate_x370_etf2(&mut rng);
        let Some((_, op)) = etf2_executed(&case) else {
            continue;
        };
        seen.insert((op, case.insn[0] == 0x44));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        if cpu.step(&mem) == Step::Executed {
            ends.insert((op, cpu.psw.cc));
        }
    }
    assert_eq!(seen.len(), 22, "{seen:X?}");
    let expected: Vec<(u16, u8)> = [
        (0xB990, vec![0, 1, 3]),
        (0xB991, vec![0, 1, 3]),
        (0xB992, vec![0, 1, 3]),
        (0xB993, vec![0, 1, 3]),
        (0xEB8E, vec![0, 1, 2, 3]),
        (0xEB8F, vec![0, 1, 2, 3]),
        (0xE200, vec![0, 1, 3]),
        (0xEA00, vec![0, 1, 3]),
        (0xEBC0, vec![0, 1, 2, 3]),
    ]
    .into_iter()
    .flat_map(|(op, ccs)| ccs.into_iter().map(move |cc| (op, cc)))
    .collect();
    for e in &expected {
        assert!(ends.contains(e), "no case of {e:X?}: {ends:X?}");
    }
}

#[test]
fn x370_interruptible_smoke() {
    smoke(generate_x370_interruptible);
    // Each of the three is generated, alone and by EXECUTE, and every
    // condition code of each: COMPARE UNTIL SUBSTRING EQUAL never ends
    // with 3 here.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let mut ends = std::collections::BTreeSet::new();
    for _ in 0..20000 {
        let case = generate_x370_interruptible(&mut rng);
        let Some((_, op)) = interruptible_executed(&case) else {
            continue;
        };
        seen.insert((op, case.insn[0] == 0x44));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        if cpu.step(&mem) == Step::Executed {
            ends.insert((op, cpu.psw.cc));
        }
    }
    assert_eq!(seen.len(), 6, "{seen:X?}");
    let expected = [
        (0x0102, 0),
        (0x0102, 1),
        (0x0102, 3),
        (0xB21A, 0),
        (0xB21A, 1),
        (0xB21A, 2),
        (0xB257, 0),
        (0xB257, 1),
        (0xB257, 2),
    ];
    assert_eq!(ends.into_iter().collect::<Vec<_>>(), expected);
}

/// The mnemonic of a case's instruction, for the report.
fn mnemonic(case: &Case) -> String {
    let installed = setup(case).0.facilities;
    S370_TABLES
        .lookup_for(
            case.insn[0],
            S370_TABLES.second_byte(&case.insn),
            &installed,
        )
        .map_or("?", |i| i.mnemonic)
        .to_string()
}

/// Cases of `generate` on Ferrite and on the oracle at `addr`:
/// `FERRITE_FUZZ_CASES` of them, divided by `share` for a generator of few
/// instructions.
/// The cases of one test that may differ once and then not (D116).
const UNSTEADY_LIMIT: usize = 3;

/// Ferrite's answer to a case, run alone: how the step ended, the PSW,
/// the registers and the interruption information at X'80' to X'9F'.
fn ferrite_answer(case: &Case) -> String {
    let (mut cpu, mem) = setup(case);
    let _ = cpu.settle(&mem);
    let step = cpu.step(&mem);
    let _ = cpu.settle(&mem);
    let gpr: Vec<u32> = (0..16).map(|i| cpu.gpr[i]).collect();
    let mut low = [0u8; 32];
    mem.read(0x80, &mut low).unwrap();
    format!(
        "{step:?} {:02X?} {gpr:08X?} {:08X?} {:016X?} {low:02X?}",
        cpu.psw.to_bytes(),
        cpu.cr,
        cpu.fpr
    )
}

/// `share` of the cases of `FERRITE_FUZZ_CASES` from `generate` against
/// the oracle at `addr`, live, recorded or replayed (D120;
/// `ferrite_oracle::Client::open`), as the test `suite`.
fn fuzz(suite: &str, addr: &str, generate: fn(&mut Rng) -> Case, share: usize) {
    let all: usize = std::env::var("FERRITE_FUZZ_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let cases = all / share;
    let seed = seed();
    // First, so that it is with every failure, a lost oracle's too.
    eprintln!(
        "{cases} cases of seed {seed}; to repeat them: FERRITE_FUZZ_SEED={seed} \
         FERRITE_FUZZ_CASES={all} cargo test -p ferrite-arch-s370 --test fuzz -- {suite} --exact \
         (tools/oracle/README.md; FERRITE_FUZZ_ONLY=n for case n alone)"
    );
    let recorded = Recorded::new(
        suite,
        &[("seed", format!("{seed:#X}")), ("cases", cases.to_string())],
    );
    let (mut oracle, _) = Client::open(addr, &recorded).expect("connect to oracle");
    let mut rng = Rng(seed);
    // Count and the first few failures per mnemonic
    // (`FERRITE_FUZZ_EXAMPLES`, default 1).
    let examples: usize = std::env::var("FERRITE_FUZZ_EXAMPLES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut failures: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut skipped = 0;
    // The cases whose difference the oracle did not give again.
    let mut unsteady: Vec<usize> = Vec::new();
    // `FERRITE_FUZZ_ONLY=n` compares case n only and dumps its operands.
    let only: Option<usize> = std::env::var("FERRITE_FUZZ_ONLY")
        .ok()
        .and_then(|s| s.parse().ok());
    for n in 0..cases {
        let case = generate(&mut rng);
        if only.is_some_and(|k| k != n) {
            continue;
        }
        if only.is_some() {
            dump(&mut oracle, &case);
        }
        if deviation(&case) == Deviation::SlaShift
            || lrdr_rounding_differs(&case)
            || spx_high_bits(&case)
            || per_deviation(&case)
            || specification_and_afp_register(&case)
            || multiply_add_in_two_steps(&case)
            || multiply_unnormalized_differs(&case)
            || lxer_low_characteristic(&case)
            || bfp_oracle_differs(&case)
            || quantum_signal(&case)
            || bal_by_exrl(&case)
            || lpd_off_a_word_boundary(&case)
            || csst_function_code_1(&case)
            || csst_at_the_interval_timer(&case)
            || csst_unequal_with_storage_events(&case)
            || storage_deviation(&case)
            || etf2_deviation(&case)
            || etf3_deviation(&case)
            || ended_before_a_failing_access(&case)
            || msa_deviation(&case)
            || cmpsc_deviation(&case)
            || substring_deviation(&case)
            || epsw_second_operand(&case)
            || prohibited_fetch_in_the_area(&case)
            || touches_interval_timer(&case, &case.insn)
            || unpredictable(&case)
        {
            skipped += 1;
            continue;
        }
        oracle.case(n);
        if let Some(mut what) = compare(&mut oracle, &case) {
            // A difference counts when the oracle gives it again: the case
            // is asked once more, from a reset (D116; H116). Ferrite's
            // answer must be the same both times, which is checked. A
            // replayed run asks again where the recorded one did (D120).
            if oracle.again().expect("the recording") {
                let ferrite = ferrite_answer(&case);
                let second = compare(&mut oracle, &case);
                if second.is_none() {
                    assert_eq!(
                        ferrite,
                        ferrite_answer(&case),
                        "case {n}: Ferrite's answer changed between two runs"
                    );
                    eprintln!(
                        "case {n}: the oracle's first answer differed, its second is Ferrite's: \
                         {}\n    {what}",
                        describe(&case)
                    );
                    unsteady.push(n);
                    continue;
                }
                what = second.unwrap_or(what);
            }
            if explained_difference(&mut oracle, &case, &what) {
                skipped += 1;
                continue;
            }
            let entry = failures.entry(mnemonic(&case)).or_default();
            if entry.0 < examples {
                entry.1 += &format!("\n  case {n}: {}\n    {what}", describe(&case));
            }
            entry.0 += 1;
        }
    }
    // A recording takes its name when the session ends after the checks
    // (D120), so that it is one of a run that passed. On replay the
    // session ends before a failure is told: BYE checks the whole chain,
    // and a recording that does not fit is told as such.
    let passed = unsteady.len() <= UNSTEADY_LIMIT && failures.is_empty();
    let replayed = oracle.replaying();
    if passed || replayed {
        oracle.bye().expect("the end of the session");
    }
    // More than a few such cases in one test is no chance (D116).
    assert!(
        unsteady.len() <= UNSTEADY_LIMIT,
        "{} cases whose oracle answered differently the second time: {unsteady:?}",
        unsteady.len()
    );
    if !failures.is_empty() {
        let mut report = format!("{} mnemonics differ in {cases} cases:\n", failures.len());
        for (m, (count, first)) in &failures {
            report += &format!("\n{m}: {count} cases:{first}\n");
        }
        if replayed {
            report += "\n(replayed from a recording that fits to its end: the oracle's answers \
                       are those of the recorded run)\n";
        }
        panic!("{report}");
    }
    let again = if unsteady.is_empty() {
        String::new()
    } else {
        format!(
            " ({} after the oracle's second answer: {unsteady:?})",
            unsteady.len()
        )
    };
    eprintln!(
        "{} cases identical, {skipped} skipped (known oracle deviations, interval timer, \
         unpredictable results){again}",
        cases - skipped
    );
}

#[test]
fn fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_ADDR") else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping fuzzing");
        return;
    };
    fuzz("fuzz_against_hercules", &addr, generate, 1);
}

/// IPM and DXR against the same oracle: Hercules has the two without its
/// option, as 370-XA defines them.
#[test]
fn ipm_dxr_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_ADDR") else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping the fuzzing of IPM and DXR");
        return;
    };
    fuzz("ipm_dxr_fuzz_against_hercules", &addr, generate_ipm_dxr, 4);
}

/// The instructions beyond S/370 against the oracle with Hercules'
/// S/370 instruction extension on (`tools/oracle/oracle-x370.cnf`).
#[test]
fn x370_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!("FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing beyond S/370");
        return;
    };
    fuzz("x370_fuzz_against_hercules", &addr, generate_x370, 2);
}

/// The N3 instructions against the same oracle.
#[test]
fn x370_n3_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!("FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the N3 instructions");
        return;
    };
    fuzz("x370_n3_fuzz_against_hercules", &addr, generate_x370_n3, 2);
}

/// Extended-translation facility 2 against the same oracle.
#[test]
fn x370_etf2_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of extended-translation facility 2"
        );
        return;
    };
    fuzz(
        "x370_etf2_fuzz_against_hercules",
        &addr,
        generate_x370_etf2,
        2,
    );
}

/// UPDATE TREE, COMPARE AND FORM CODEWORD and COMPARE UNTIL SUBSTRING
/// EQUAL against the same oracle.
#[test]
fn x370_interruptible_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!("FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of UPT, CFC and CUSE");
        return;
    };
    fuzz(
        "x370_interruptible_fuzz_against_hercules",
        &addr,
        generate_x370_interruptible,
        2,
    );
}

/// The halfword immediates of X'A5' and the instructions of the
/// long-displacement facility against the same oracle.
#[test]
fn x370_z_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the halfword immediates and the long displacement"
        );
        return;
    };
    fuzz("x370_z_fuzz_against_hercules", &addr, generate_x370_z, 2);
}

/// The instructions of the extended-immediate facility against the
/// same oracle.
#[test]
fn x370_extimm_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the extended-immediate facility"
        );
        return;
    };
    fuzz(
        "x370_extimm_fuzz_against_hercules",
        &addr,
        generate_x370_extimm,
        2,
    );
}

/// The instructions of the distinct-operands facility against the
/// same oracle.
#[test]
fn x370_distinct_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the distinct-operands facility"
        );
        return;
    };
    fuzz(
        "x370_distinct_fuzz_against_hercules",
        &addr,
        generate_x370_distinct,
        2,
    );
}

/// The instructions of the load/store-on-condition facility 1
/// against the same oracle.
#[test]
fn x370_onc_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the load/store-on-condition facility 1"
        );
        return;
    };
    fuzz(
        "x370_onc_fuzz_against_hercules",
        &addr,
        generate_x370_onc,
        2,
    );
}

/// The instructions of the interlocked-access facility 1 against the
/// same oracle.
#[test]
fn x370_interlocked_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the interlocked-access facility 1"
        );
        return;
    };
    fuzz(
        "x370_interlocked_fuzz_against_hercules",
        &addr,
        generate_x370_interlocked,
        2,
    );
}

/// COMPARE AND SWAP AND STORE against the same oracle.
#[test]
fn x370_csst_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of COMPARE AND SWAP AND STORE"
        );
        return;
    };
    fuzz(
        "x370_csst_fuzz_against_hercules",
        &addr,
        generate_x370_csst,
        2,
    );
}

/// The instructions of the general-instructions extension and EXECUTE
/// RELATIVE LONG against the same oracle.
#[test]
fn x370_gie_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the general-instructions extension"
        );
        return;
    };
    fuzz(
        "x370_gie_fuzz_against_hercules",
        &addr,
        generate_x370_gie,
        2,
    );
}

/// Extended-translation facility 3 and the parsing-enhancement
/// facility against the same oracle. The message-security assist's
/// base and DEA facility against the same oracle.
#[test]
fn x370_msa_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the message-security assist"
        );
        return;
    };
    fuzz(
        "x370_msa_fuzz_against_hercules",
        &addr,
        generate_x370_msa,
        2,
    );
}

#[test]
fn x370_cmpsc_smoke() {
    smoke(generate_x370_cmpsc);
    // Each end: condition codes 0 and 1, the specification and data
    // exceptions, an access exception; the oracle's differences leave
    // most cases to compare.
    let mut rng = Rng(seed());
    let mut ends = std::collections::BTreeSet::new();
    let mut skipped = 0;
    for _ in 0..10000 {
        let case = generate_x370_cmpsc(&mut rng);
        skipped += usize::from(cmpsc_deviation(&case));
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        match cpu.step(&mem) {
            Step::Executed => {
                ends.insert(format!("cc {}", cpu.psw.cc));
            }
            Step::ProgramInterruption(e) => {
                ends.insert(format!("{e:?}"));
            }
            _ => {}
        }
    }
    for e in ["cc 0", "cc 1", "Specification", "Data"] {
        assert!(ends.contains(e), "no case of {e}: {ends:?}");
    }
    assert!(skipped < 3000, "{skipped}");
}

#[test]
fn x370_cmpsc_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!("FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of COMPRESSION CALL");
        return;
    };
    fuzz(
        "x370_cmpsc_fuzz_against_hercules",
        &addr,
        generate_x370_cmpsc,
        2,
    );
}

#[test]
fn x370_etf3_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of extended-translation facility 3"
        );
        return;
    };
    fuzz(
        "x370_etf3_fuzz_against_hercules",
        &addr,
        generate_x370_etf3,
        2,
    );
}

/// The square-root facility against the same oracle.
#[test]
fn x370_sqrt_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the square-root facility"
        );
        return;
    };
    fuzz(
        "x370_sqrt_fuzz_against_hercules",
        &addr,
        generate_x370_sqrt,
        2,
    );
}

/// The floating-point instructions with the sixteen registers of the
/// basic floating-point extensions against the same oracle.
#[test]
fn x370_bfpe_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the basic floating-point extensions"
        );
        return;
    };
    fuzz(
        "x370_bfpe_fuzz_against_hercules",
        &addr,
        generate_x370_bfpe,
        2,
    );
}

/// The floating-point-support sign-handling facility
/// against the same oracle.
#[test]
fn x370_fps_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the floating-point-support sign handling"
        );
        return;
    };
    fuzz(
        "x370_fps_fuzz_against_hercules",
        &addr,
        generate_x370_fps,
        2,
    );
}

#[test]
fn x370_hfpma_smoke() {
    smoke(generate_x370_hfpma);
    // Each of the eight is generated, alone and by EXECUTE, executed,
    // refused with an additional register, and ended by each of the
    // exponent exceptions. Of those that compute something, some are
    // compared and some are not.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut computed, mut two_steps) = (0, 0);
    for _ in 0..8000 {
        let case = generate_x370_hfpma(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        let code = match t[0] {
            0xB3 => t[1],
            0xED => t[5],
            _ => continue, // EXECUTE itself failed
        };
        assert!(MULTIPLY_ADD.contains(&code));
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) => "not allowed",
            Step::ProgramInterruption(ProgramException::ExponentOverflow) => "overflow",
            Step::ProgramInterruption(ProgramException::ExponentUnderflow) => "underflow",
            _ => continue,
        };
        if end != "not allowed" {
            computed += 1;
            two_steps += usize::from(multiply_add_in_two_steps(&case));
        } else {
            assert!(!multiply_add_in_two_steps(&case));
        }
        seen.insert((t[0], code, by_execute, end));
    }
    for first in [0xB3, 0xED] {
        for code in MULTIPLY_ADD {
            for by_execute in [false, true] {
                assert!(
                    seen.contains(&(first, code, by_execute, "executed")),
                    "{first:02X}{code:02X} {by_execute}"
                );
            }
            for end in ["not allowed", "overflow", "underflow"] {
                assert!(
                    seen.contains(&(first, code, false, end)),
                    "{first:02X}{code:02X} {end}"
                );
            }
        }
    }
    eprintln!("{two_steps} of {computed} are not compared");
    assert!(
        two_steps > computed / 10 && two_steps < computed / 2,
        "{two_steps} of {computed}"
    );
}

/// The HFP multiply-add/subtract facility against the same oracle.
#[test]
fn x370_hfpma_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the HFP multiply-add/subtract facility"
        );
        return;
    };
    fuzz(
        "x370_hfpma_fuzz_against_hercules",
        &addr,
        generate_x370_hfpma,
        2,
    );
}

#[test]
fn x370_hfpu_smoke() {
    smoke(generate_x370_hfpu);
    // Each of the twelve is generated, alone and by EXECUTE, executed,
    // and refused with an additional register; MY and MYR with a pair
    // that is none. Of those that compute something, some are compared
    // and some are not.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut computed, mut differ) = (0, 0);
    for _ in 0..12000 {
        let case = generate_x370_hfpu(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        let code = match t[0] {
            0xB3 => t[1],
            0xED => t[5],
            _ => continue, // EXECUTE itself failed
        };
        assert!(MULTIPLY_UNNORMALIZED.contains(&code));
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) => "not allowed",
            Step::ProgramInterruption(ProgramException::Specification) => "no pair",
            _ => continue,
        };
        if end == "executed" {
            computed += 1;
            differ += usize::from(multiply_unnormalized_differs(&case));
        } else {
            // Nothing is computed, so nothing differs, but MYHR's
            // pair, which the oracle asks for.
            assert_eq!(
                multiply_unnormalized_differs(&case),
                t[0] == 0xB3 && code == 0x3D && t[2] & 0x20 != 0
            );
        }
        seen.insert((t[0], code, by_execute, end));
    }
    for first in [0xB3, 0xED] {
        for code in MULTIPLY_UNNORMALIZED {
            for by_execute in [false, true] {
                assert!(
                    seen.contains(&(first, code, by_execute, "executed")),
                    "{first:02X}{code:02X} {by_execute}"
                );
            }
            assert!(
                seen.contains(&(first, code, false, "not allowed")),
                "{first:02X}{code:02X}"
            );
            // The specification exception is MY's and MYR's alone.
            assert_eq!(
                seen.contains(&(first, code, false, "no pair")),
                code == 0x3B,
                "{first:02X}{code:02X}"
            );
        }
    }
    eprintln!("{differ} of {computed} are not compared");
    assert!(
        differ > computed / 20 && differ < computed / 2,
        "{differ} of {computed}"
    );
}

/// The HFP-unnormalized-extensions facility against the same
/// oracle.
#[test]
fn x370_hfpu_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the HFP-unnormalized-extensions facility"
        );
        return;
    };
    fuzz(
        "x370_hfpu_fuzz_against_hercules",
        &addr,
        generate_x370_hfpu,
        2,
    );
}

#[test]
fn x370_hfpx_smoke() {
    smoke(generate_x370_hfpx);
    // Each of the 26 is generated, alone and by EXECUTE, and executed;
    // each is refused with an additional register; those with an
    // extended operand or a modifier with a specification exception;
    // the square roots, the multiplications and LEXR end in their
    // exceptions. LXER is not compared when it loads a number.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut loaded, mut skipped) = (0, 0);
    for _ in 0..40000 {
        let case = generate_x370_hfpx(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        let code = match t[0] {
            0xB3 => t[1],
            0xED => t[5],
            _ => continue, // EXECUTE itself failed
        };
        assert!(if t[0] == 0xB3 {
            HFPX_RR.contains(&code)
        } else {
            HFPX_RX.contains(&code)
        });
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) => "not allowed",
            Step::ProgramInterruption(ProgramException::Specification) => "specification",
            Step::ProgramInterruption(ProgramException::SquareRoot) => "square root",
            Step::ProgramInterruption(ProgramException::ExponentOverflow) => "overflow",
            Step::ProgramInterruption(ProgramException::ExponentUnderflow) => "underflow",
            _ => continue,
        };
        if (t[0], code) == (0xB3, 0x26) {
            if end == "executed" {
                loaded += 1;
                skipped += usize::from(lxer_low_characteristic(&case));
            } else {
                assert!(!lxer_low_characteristic(&case));
            }
        } else {
            assert!(!lxer_low_characteristic(&case));
        }
        seen.insert((t[0], code, by_execute, end));
    }
    let all = HFPX_RR
        .iter()
        .map(|&code| (0xB3u8, code))
        .chain(HFPX_RX.iter().map(|&code| (0xEDu8, code)));
    for (first, code) in all {
        for by_execute in [false, true] {
            assert!(
                seen.contains(&(first, code, by_execute, "executed")),
                "{first:02X}{code:02X} {by_execute}"
            );
        }
        assert!(
            seen.contains(&(first, code, false, "not allowed")),
            "{first:02X}{code:02X}"
        );
        // A pair that is none, or a modifier that is none.
        let pair = match first {
            0xB3 => matches!(
                code,
                0x60..=0x63 | 0x66 | 0x67 | 0x69 | 0x25 | 0x26 | 0x36 | 0xB6 | 0xB8..=0xBA
            ),
            _ => matches!(code, 0x25 | 0x26),
        };
        assert_eq!(
            seen.contains(&(first, code, false, "specification")),
            pair,
            "{first:02X}{code:02X}"
        );
        let root = matches!((first, code), (0xB3, 0x36) | (0xED, 0x34 | 0x35));
        assert_eq!(
            seen.contains(&(first, code, false, "square root")),
            root,
            "{first:02X}{code:02X}"
        );
        let product = code == 0x37;
        assert_eq!(
            seen.contains(&(first, code, false, "overflow")),
            product || (first, code) == (0xB3, 0x66),
            "{first:02X}{code:02X}"
        );
        assert_eq!(
            seen.contains(&(first, code, false, "underflow")),
            product,
            "{first:02X}{code:02X}"
        );
    }
    eprintln!("LXER: {skipped} of {loaded} are not compared");
    assert!(
        skipped > loaded / 2 && skipped < loaded,
        "{skipped} of {loaded}"
    );
}

/// The HFP-extensions facility against the same oracle.
#[test]
fn x370_hfpx_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the HFP-extensions facility"
        );
        return;
    };
    fuzz(
        "x370_hfpx_fuzz_against_hercules",
        &addr,
        generate_x370_hfpx,
        2,
    );
}

#[test]
fn x370_bfp_smoke() {
    smoke(generate_x370_bfp);
    // Each of the 87 is generated, alone and by EXECUTE, and executed;
    // each but the three of X'B2', which have no register to name
    // wrongly, ends in a specification exception or in the data
    // exception without the control bit.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    let (mut cases, mut skipped) = (0, 0);
    for _ in 0..60000 {
        let case = generate_x370_bfp(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        let code = match t[0] {
            0xB2 => t[1],
            0xB3 => t[1],
            0xED => t[5],
            _ => continue, // EXECUTE itself failed
        };
        assert!(match t[0] {
            0xB2 => BFP_S.contains(&code),
            0xB3 => BFP_RR.contains(&code),
            _ => BFP_RX.contains(&code),
        });
        cases += 1;
        skipped += usize::from(bfp_oracle_differs(&case));
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) => "data",
            Step::ProgramInterruption(ProgramException::Specification) => "specification",
            _ => continue,
        };
        seen.insert((t[0], code, by_execute, end));
    }
    for (first, codes) in [(0xB2, &BFP_S[..]), (0xB3, &BFP_RR[..]), (0xED, &BFP_RX[..])] {
        for &code in codes {
            for by_execute in [false, true] {
                for end in ["executed", "data"] {
                    assert!(
                        seen.contains(&(first, code, by_execute, end)),
                        "{first:02X} {code:02X} {by_execute} {end}"
                    );
                }
            }
        }
    }
    // Those not compared are a small part.
    assert!(skipped > 0 && skipped < cases / 8, "{skipped} of {cases}");
}

/// A case of the IEEE-exception simulation: LOAD FPC AND SIGNAL with
/// its operand in the data area, or SET FPC AND SIGNAL with one of
/// the general registers 2 to 8. The floating-point-control register
/// has flags in three of four cases, and the source has masks that
/// meet them in a quarter, any masks in a half and none in a quarter,
/// with flags, a code and a mode of its own. One source in sixteen
/// has a bit that the register does not assign, of those that the
/// oracle refuses too: what it accepts as the later facilities have
/// it is not generated (the sixth mask and flag, the mode 7 and the
/// decimal mode's bits, N18). Seven of eight have the
/// AFP-register-control bit; one in eight is by EXECUTE. The register
/// is loaded and stored on the oracle by instructions
/// ([`Case::fpc`]).
fn generate_x370_ixs(rng: &mut Rng) -> Case {
    const REFUSED: [u32; 6] = [
        0x0200_0000,
        0x0100_0000,
        0x0002_0000,
        0x0001_0000,
        0x0000_0080,
        0x0000_0008,
    ];
    let mut case = generate(rng);
    let mut insn = [0u8; 6];
    for b in insn.iter_mut() {
        *b = rng.byte();
    }
    let flags = if rng.below(4) == 0 {
        0
    } else {
        (rng.below(32) as u32) << 19
    };
    case.fpc = bfp_control(rng) & !0x00F8_0000 | flags;
    let any = (rng.below(32) as u32) << 27;
    let masks = match rng.below(4) {
        0 => 0,
        1 => flags << 8 & any,
        _ => any,
    };
    let mut source = bfp_control(rng) & 0x00F8_FF03 | masks;
    if rng.below(16) == 0 {
        source |= REFUSED[rng.below(REFUSED.len() as u64) as usize];
    }
    if rng.below(2) == 0 {
        (insn[0], insn[1]) = (0xB3, 0x85);
        let r1 = 2 + rng.below(7) as u8;
        insn[3] = r1 << 4 | insn[3] & 0xF;
        case.gpr[usize::from(r1)] = source;
    } else {
        (insn[0], insn[1]) = (0xB2, 0xBD);
        insn[2] = (10 + rng.below(4) as u8) << 4 | rng.below(8) as u8;
        let (addr, _) = operand_windows(&insn, &case.gpr)[0];
        place(&mut case.data, addr, &source.to_be_bytes());
    }
    let mut afp = [0u64; 12];
    for f in afp.iter_mut() {
        *f = rng.next();
    }
    case.afp = Some(afp);
    if rng.below(8) != 0 {
        case.cr0 |= CR0_AFP;
    }
    if rng.below(8) == 0 {
        case.insn = [0x44, 0x00, 0x90, 0x00, rng.byte(), rng.byte()];
        case.gpr[9] = EX_TARGET as u32;
        case.ex_target = insn;
    } else {
        case.insn = insn;
    }
    case.facilities = X370;
    case
}

#[test]
fn x370_ixs_smoke() {
    smoke(generate_x370_ixs);
    // Both are generated, alone and by EXECUTE, and each ends without
    // an interruption, in a data exception with the code of a simulated
    // exception or the code 3, and in a specification exception.
    let mut rng = Rng(seed());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..20000 {
        let case = generate_x370_ixs(&mut rng);
        let by_execute = case.insn[0] == 0x44;
        let (mut cpu, mem) = setup(&case);
        cpu.settle(&mem).unwrap();
        let step = cpu.step(&mem);
        let Some(t) = executed(&case) else { continue };
        if !matches!((t[0], t[1]), (0xB2, 0xBD) | (0xB3, 0x85)) {
            continue; // EXECUTE itself failed
        }
        let end = match step {
            Step::Executed => "executed",
            Step::ProgramInterruption(ProgramException::Data) => {
                if case.cr0 & CR0_AFP == 0 {
                    "no control bit"
                } else {
                    "signal"
                }
            }
            Step::ProgramInterruption(ProgramException::Specification) => "specification",
            _ => continue,
        };
        seen.insert((t[0], by_execute, end));
    }
    for first in [0xB2, 0xB3] {
        for by_execute in [false, true] {
            for end in ["executed", "no control bit", "signal", "specification"] {
                assert!(
                    seen.contains(&(first, by_execute, end)),
                    "{first:02X} {by_execute} {end}"
                );
            }
        }
    }
}

/// The floating-point extension against the same oracle.
#[test]
fn x370_fpx_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the floating-point extension"
        );
        return;
    };
    fuzz(
        "x370_fpx_fuzz_against_hercules",
        &addr,
        generate_x370_fpx,
        2,
    );
}

#[test]
fn x370_fpx_smoke() {
    smoke(generate_x370_fpx);
}

/// The IEEE-exception simulation against the same oracle.
#[test]
fn x370_ixs_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the IEEE-exception simulation"
        );
        return;
    };
    fuzz(
        "x370_ixs_fuzz_against_hercules",
        &addr,
        generate_x370_ixs,
        2,
    );
}

/// The binary floating point against the same oracle.
#[test]
fn x370_bfp_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of the binary floating point"
        );
        return;
    };
    fuzz(
        "x370_bfp_fuzz_against_hercules",
        &addr,
        generate_x370_bfp,
        2,
    );
}

/// The instructions beyond S/370 with storage operands of any length
/// against the same oracle.
#[test]
fn x370_storage_fuzz_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!(
            "FERRITE_ORACLE_X370_ADDR not set; skipping the fuzzing of storage operands of any length"
        );
        return;
    };
    fuzz(
        "x370_storage_fuzz_against_hercules",
        &addr,
        generate_x370_storage,
        2,
    );
}
