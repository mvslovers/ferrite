//! Loops of instructions, for measuring the interpreter:
//!
//! ```text
//! cargo run --release -p ferrite-arch-s370 --example speed [steps] [dat] [loop] [step]
//! ```
//!
//! Each loop is a few instructions and BCT 8 back, at X'1000', with R6 at
//! data at X'8000' and R11 at the loop, with DAT off, or with `dat` on
//! through a segment and page table that map the first 64K one to one (4K
//! pages, 64K segments). With `step`, the instructions are executed one by
//! one (`Cpu::step`), not in runs. Prints the instructions per second. The
//! loops:
//!
//! - `mix` (default): LR, LA, L, ST, A, AR, CR, BCT;
//! - `lr`, `la`, `l`, `bc` (not taken), `tm`, `cli`, `mvi`, `oi`, `sth`,
//!   `stm`: seven of the instruction, and BCT; `st`: seven ST into the
//!   line of the loop;
//! - `icm`: seven ICM with mask 1100; `clm`, `clm7`, `clma`: seven CLM
//!   with mask 1111, 0111 or 1010; each of the word at X'8000'; `stcm`:
//!   seven STCM with mask 0111 into the word at X'8010';
//! - `bcy`: seven BC taken, each over a halfword to the next BC;
//! - `far`: BC to the next 2K block and BCT back, each into another block;
//! - `keep`, `lose`: seven LR and a branch to seven more in another
//!   block, and back; the other block has a place of its own in the
//!   instruction cache (`keep`) or the first block's (`lose`);
//! - `cross`, `along`: seven LR, an LA and a branch back, the LA across
//!   two 2K blocks or before their boundary;
//! - `switch`: a BC whose mask the loop writes each time round;
//! - `shortmix`, `midmix`, `longmix`: 16, 600 or 4,000 instructions in a
//!   row, each one of twelve with registers only (LR, AR, SR, NR, OR, XR,
//!   LTR, CR, ALR, SLR, LA, LCR) chosen at random, and BCT; `midlr`,
//!   `longlr`: as many LR. What the long row of one instruction takes
//!   more than the short one is the kept instructions that the host's
//!   first cache does not hold; what the mixed row takes more than that
//!   is the calls of the handlers that the host does not predict;
//! - `jobmid`, `jobmix`: 600 or 4,000 instructions in a row, taken at
//!   random as often as MVS executes them in a job (BC 21 %, L 12 %, TM
//!   7 %, ST 6 %, ... 43 instructions), with operands in storage;
//! - `mr`, `srdl`, `adr`: seven MR, SRDL or ADR;
//! - `ex`: seven EXECUTE of LR; `stck`: seven STORE CLOCK;
//! - `cs`, `cds`: seven COMPARE AND SWAP or COMPARE DOUBLE AND SWAP;
//! - `spka`, `stnsm`, `lra`, `ipk`, `mc`: seven of an instruction of the
//!   supervisor that a run executes and goes on after;
//! - `stosm`: seven STOSM that turn on no bit of the system mask, after
//!   each of which a run goes on (D126); `lpsw`: LPSW of a PSW that
//!   designates it, a run of one instruction each;
//! - `stctl`, `stctl2`, `lctl`, `lctl2`: seven STCTL or LCTL of control
//!   register 2, or of 2 and 3, at X'50'(6), the LCTL of the values the
//!   registers have: a run goes on after each;
//! - `lctlm`: MVS's STCTL 0,0, NI, LCTL 0,0 with the external-call,
//!   clock-comparator and CPU-timer masks off, OI, LCTL 0,0 with them on
//!   again, enabled for external interruptions: a run goes on after
//!   each;
//! - `stosmm`: MVS's STNSM X'FC' and STOSM X'03', three times, which turn
//!   the masks of I/O (in the BC mode, of channels 6 and up) and of
//!   external interruptions off and on again, enabled for both: a run goes
//!   on after each (D126);
//! - `keys`: SPKA to key 8, LR, SPKA to key 0, LR, three times: the
//!   block is fetched from with the two keys in turn;
//! - `keysl`: as `keys` with L in the place of LR: storage is accessed
//!   with the two keys in turn;
//! - `mvc`, `clc`, `xc`: seven of 250 bytes, operands not aligned alike
//!   (CLC of equal operands); `mvca`, `clca`, `xca` aligned alike; `xcz`
//!   XC of a field with itself; `mvc10`, `mvc100`, `clc10`, `clc100`,
//!   `xc10`, `xc100` of 10 and 100 bytes; `mvc1` MVC of 250 bytes one to
//!   the right of its source, propagating a byte; `mvcin`, `mvcin10`:
//!   MVCIN of 100 and 10 bytes;
//! - `mvcl`: MVCL of 4K, aligned alike, and of 4K padded, reloading the
//!   registers with LM; `mvclc`, `mvclp`, `mvclp1`: one MVCL and its LM,
//!   of 4K aligned alike, of 4K padded, and of 1K padded.
//! - `fler`, `fldr`, `flter`, `fltdr`, `flcer`, `flcdr`, `flper`,
//!   `flnder`, `fher`, `fhdr`, `flrer`, `flrdr`, `faer`, `fadr`, `fser`,
//!   `fsdr`, `faur`, `fawr`, `fsur`, `fswr`, `fmer`, `fmdr`, `fder`,
//!   `fddr`, `fcer`, `fcdr`, `faxr`: seven of a floating-point instruction
//!   of the RR format, R1 0 and R2 2 (4 for an extended second operand),
//!   with 1.0 in registers 0 and 2 and an extended number in 4 and 6;
//! - `fae`, `fad`, `fse`, `fsd`, `fau`, `faw`, `fme`, `fmd`, `fde`, `fdd`,
//!   `fce`, `fcd`: seven of one of the RX format, R1 0 and the second
//!   operand 1.0 at X'70'(6).
//!
//! Under callgrind (`valgrind --tool=callgrind`), the host instructions per
//! instruction are exact; the time varies by some 10 % from run to run.

use std::time::Instant;

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, Step};
use ferrite_mem::MainStorage;

/// Seven of an instruction, and BCT 8,0(0,11).
fn seven(insn: &[u8]) -> Vec<u8> {
    let mut v = insn.repeat(7);
    v.extend([0x46, 0x80, 0xB0, 0x00]);
    v
}

fn program(name: &str) -> Vec<u8> {
    match name {
        "lr" => seven(&[0x18, 0x12]),              // LR   1,2
        "la" => seven(&[0x41, 0x20, 0x01, 0x23]),  // LA   2,X'123'
        "l" => seven(&[0x58, 0x50, 0x60, 0x00]),   // L    5,0(0,6)
        "bc" => seven(&[0x47, 0x70, 0xB0, 0x40]),  // BC   7,X'40'(0,11), cc 0
        "tm" => seven(&[0x91, 0x01, 0xB0, 0x40]),  // TM   X'40'(11),1
        "cli" => seven(&[0x95, 0x01, 0xB0, 0x40]), // CLI  X'40'(11),1
        "mvi" => seven(&[0x92, 0x01, 0xB0, 0x40]), // MVI  X'40'(11),1
        "oi" => seven(&[0x96, 0x01, 0xB0, 0x40]),  // OI   X'40'(11),1
        "sth" => seven(&[0x40, 0x50, 0xB0, 0x40]), // STH  5,X'40'(0,11)
        "stm" => seven(&[0x90, 0x27, 0xB0, 0x40]), // STM  2,7,X'40'(11)
        "st" => seven(&[0x50, 0x50, 0xB0, 0x20]),  // ST   5,X'20'(0,11)
        // ICM and CLM of the word at X'8000', STCM into the one at X'8010'.
        "icm" => seven(&[0xBF, 0x2C, 0x60, 0x00]), // ICM 2,B'1100',0(6)
        "clm" => seven(&[0xBD, 0x2F, 0x60, 0x00]), // CLM 2,B'1111',0(6)
        "clm7" => seven(&[0xBD, 0x27, 0x60, 0x00]), // CLM 2,B'0111',0(6)
        "clma" => seven(&[0xBD, 0x2A, 0x60, 0x00]), // CLM 2,B'1010',0(6)
        "stcm" => seven(&[0xBE, 0x27, 0x60, 0x10]), // STCM 2,B'0111',X'10'(6)
        // BC 15 over a halfword, seven times.
        "bcy" => {
            let mut v: Vec<u8> = (1..=7)
                .flat_map(|k| [0x47, 0xF0, 0xB0, 6 * k, 0x07, 0x00])
                .collect();
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        "far" => vec![0x47, 0xF0, 0xB8, 0x00], // BC   15,X'800'(0,11)
        // To a loop of seven LR, an LA and a branch back, at the end of
        // the block: the LA lies across the blocks ("cross") or before
        // the boundary ("along"); the branch back is in the next block.
        "cross" => vec![0x47, 0xF0, 0xB7, 0xF0], // BC 15,X'7F0'(0,11)
        "along" => vec![0x47, 0xF0, 0xB7, 0xEE], // BC 15,X'7EE'(0,11)
        // An instruction that the loop writes each time round (D87): the
        // mask of a BC that does not branch.
        "switch" => vec![
            0x92, 0x00, 0xB0, 0x09, // MVI  9(11),0
            0x18, 0x12, //             LR   1,2
            0x18, 0x12, //             LR   1,2
            0x47, 0x00, 0x00, 0x00, // BC   0,0
            0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
        ],
        // Seven LR and a branch to as many in another block, and back
        // (R9): a block whose place in the instruction cache is the
        // first block's too ("lose": 1,024 blocks on), or another's
        // ("keep").
        "lose" | "keep" => {
            let mut v = [0x18, 0x12].repeat(7);
            v.extend([0x47, 0xF0, 0x90, 0x00]); // BC 15,0(0,9)
            v
        }
        // A row of instructions with registers 1 to 5 only, by a fixed
        // sequence of random numbers, and BCT.
        "longlr" | "longmix" | "midlr" | "midmix" | "shortmix" => {
            let n = match name {
                "shortmix" => 16,
                "midlr" | "midmix" => 600,
                _ => 4000,
            };
            let mut v = Vec::new();
            let mut x = 0x2545_F491u32;
            for _ in 0..n {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let (r1, r2) = (1 + (x >> 8) % 5, 1 + (x >> 12) % 5);
                let rr = (r1 << 4 | r2) as u8;
                match if name.ends_with("lr") { 0 } else { x % 12 } {
                    0 => v.extend([0x18, rr]),                           // LR
                    1 => v.extend([0x1A, rr]),                           // AR
                    2 => v.extend([0x1B, rr]),                           // SR
                    3 => v.extend([0x14, rr]),                           // NR
                    4 => v.extend([0x16, rr]),                           // OR
                    5 => v.extend([0x17, rr]),                           // XR
                    6 => v.extend([0x12, rr]),                           // LTR
                    7 => v.extend([0x19, rr]),                           // CR
                    8 => v.extend([0x1E, rr]),                           // ALR
                    9 => v.extend([0x1F, rr]),                           // SLR
                    10 => v.extend([0x41, (r1 << 4) as u8, 0x01, 0x23]), // LA r1,X'123'
                    _ => v.extend([0x13, rr]),                           // LCR
                }
            }
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        // A row as "longmix", of the instructions that MVS executes in
        // a job, as often in a thousand as a run of two jobs counted
        // them; operands in storage at X'8000' to X'87FF', and the
        // branches to the next instruction or not taken.
        "jobmix" | "jobmid" => {
            const WEIGHTS: [(u8, u32); 43] = [
                (0x47, 208),
                (0x58, 118),
                (0x91, 74),
                (0x50, 56),
                (0x18, 47),
                (0x41, 42),
                (0x07, 33),
                (0x95, 28),
                (0x94, 23),
                (0x12, 22),
                (0x48, 20),
                (0x1B, 18),
                (0xD2, 18),
                (0x43, 17),
                (0x05, 16),
                (0x45, 16),
                (0x96, 16),
                (0x98, 15),
                (0x54, 11),
                (0x90, 10),
                (0x92, 10),
                (0x59, 9),
                (0x40, 9),
                (0x1F, 9),
                (0x89, 8),
                (0x49, 8),
                (0xD5, 7),
                (0x4A, 7),
                (0x1A, 9),
                (0x16, 9),
                (0x17, 9),
                (0x14, 9),
                (0x19, 9),
                (0x1E, 8),
                (0x13, 8),
                (0x5A, 8),
                (0x5B, 8),
                (0x56, 8),
                (0x57, 8),
                (0x55, 8),
                (0x42, 8),
                (0x97, 8),
                (0x88, 8),
            ];
            let n = if name == "jobmid" { 600 } else { 4000 };
            let total: u32 = WEIGHTS.iter().map(|w| w.1).sum();
            let mut v: Vec<u8> = Vec::new();
            let mut x = 0x2545_F491u32;
            for _ in 0..n {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let mut pick = (x >> 4) % total;
                let op = WEIGHTS
                    .iter()
                    .find(|w| {
                        let hit = pick < w.1;
                        pick = pick.wrapping_sub(w.1);
                        hit
                    })
                    .map_or(0x18, |w| w.0);
                let (r1, r2) = ((1 + (x >> 8) % 5) as u8, (1 + (x >> 12) % 5) as u8);
                // An operand in storage: a word at X'8000' to X'87FC'.
                let d = ((x >> 16) & 0x7FC) as u16;
                let (dh, dl) = (0x60 | (d >> 8) as u8, d as u8);
                // Where the next instruction is, by one of the bases
                // R11 to R15 (X'1000' to X'5000').
                let next = 0x1000 + v.len() as u32 + 4;
                let (bh, bl) = (
                    ((10 + (next >> 12)) << 4) as u8 | (next >> 8 & 0xF) as u8,
                    next as u8,
                );
                match op {
                    0x47 => v.extend([0x47, if x & 1 == 0 { 0xF0 } else { 0x00 }, bh, bl]),
                    0x45 => v.extend([0x45, r1 << 4, bh, bl]),
                    0x07 => v.extend([0x07, 0xF0]),
                    0x05 => v.extend([0x05, r1 << 4]),
                    0x41 => v.extend([0x41, r1 << 4, 0x01, 0x23]),
                    0x88 | 0x89 => v.extend([op, r1 << 4, 0x00, 0x01]),
                    0x90 | 0x98 => v.extend([op, 0x15, dh, dl]),
                    0x91 | 0x92 | 0x94 | 0x95 | 0x96 | 0x97 => v.extend([op, x as u8 | 1, dh, dl]),
                    0xD2 | 0xD5 => v.extend([op, 0x07, dh, dl, dh ^ 0x04, dl]),
                    _ if op < 0x40 => v.extend([op, r1 << 4 | r2]),
                    _ => v.extend([op, r1 << 4, dh, dl]),
                }
            }
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        "mr" => seven(&[0x1C, 0x23]),                // MR   2,3
        "srdl" => seven(&[0x8C, 0x20, 0x00, 0x01]),  // SRDL 2,1
        "adr" => seven(&[0x2A, 0x02]),               // ADR  0,2
        "fadr" => seven(&[0x2A, 0x02]),              // ADR  0,2
        "faer" => seven(&[0x3A, 0x02]),              // AER  0,2
        "fawr" => seven(&[0x2E, 0x02]),              // AWR  0,2
        "faur" => seven(&[0x3E, 0x02]),              // AUR  0,2
        "flrer" => seven(&[0x35, 0x02]),             // LRER 0,2
        "flrdr" => seven(&[0x25, 0x04]),             // LRDR 0,4
        "fler" => seven(&[0x38, 0x02]),              // LER  0,2
        "fldr" => seven(&[0x28, 0x02]),              // LDR  0,2
        "flter" => seven(&[0x32, 0x02]),             // LTER 0,2
        "fltdr" => seven(&[0x22, 0x02]),             // LTDR 0,2
        "fser" => seven(&[0x3B, 0x02]),              // SER  0,2
        "fsdr" => seven(&[0x2B, 0x02]),              // SDR  0,2
        "fsur" => seven(&[0x3F, 0x02]),              // SUR  0,2
        "fswr" => seven(&[0x2F, 0x02]),              // SWR  0,2
        "fmer" => seven(&[0x3C, 0x02]),              // MER  0,2
        "fmdr" => seven(&[0x2C, 0x02]),              // MDR  0,2
        "fder" => seven(&[0x3D, 0x02]),              // DER  0,2
        "fddr" => seven(&[0x2D, 0x02]),              // DDR  0,2
        "fcer" => seven(&[0x39, 0x02]),              // CER  0,2
        "fcdr" => seven(&[0x29, 0x02]),              // CDR  0,2
        "flcer" => seven(&[0x33, 0x02]),             // LCER 0,2
        "flcdr" => seven(&[0x23, 0x02]),             // LCDR 0,2
        "flper" => seven(&[0x30, 0x02]),             // LPER 0,2
        "flnder" => seven(&[0x21, 0x02]),            // LNDR 0,2
        "fhdr" => seven(&[0x24, 0x02]),              // HDR  0,2
        "faxr" => seven(&[0x36, 0x04]),              // AXR  0,4
        "fher" => seven(&[0x34, 0x02]),              // HER  0,2
        "fae" => seven(&[0x7A, 0x00, 0x60, 0x70]),   // AE   0,X'70'(0,6)
        "fad" => seven(&[0x6A, 0x00, 0x60, 0x70]),   // AD   0,X'70'(0,6)
        "fse" => seven(&[0x7B, 0x00, 0x60, 0x70]),   // SE   0,X'70'(0,6)
        "fsd" => seven(&[0x6B, 0x00, 0x60, 0x70]),   // SD   0,X'70'(0,6)
        "fau" => seven(&[0x7E, 0x00, 0x60, 0x70]),   // AU   0,X'70'(0,6)
        "faw" => seven(&[0x6E, 0x00, 0x60, 0x70]),   // AW   0,X'70'(0,6)
        "fme" => seven(&[0x7C, 0x00, 0x60, 0x70]),   // ME   0,X'70'(0,6)
        "fmd" => seven(&[0x6C, 0x00, 0x60, 0x70]),   // MD   0,X'70'(0,6)
        "fde" => seven(&[0x7D, 0x00, 0x60, 0x70]),   // DE   0,X'70'(0,6)
        "fdd" => seven(&[0x6D, 0x00, 0x60, 0x70]),   // DD   0,X'70'(0,6)
        "fce" => seven(&[0x79, 0x00, 0x60, 0x70]),   // CE   0,X'70'(0,6)
        "fcd" => seven(&[0x69, 0x00, 0x60, 0x70]),   // CD   0,X'70'(0,6)
        "ex" => seven(&[0x44, 0x00, 0x60, 0x40]),    // EX   0,X'40'(0,6)
        "cs" => seven(&[0xBA, 0x12, 0x60, 0x40]),    // CS   1,2,X'40'(6)
        "cds" => seven(&[0xBB, 0x24, 0x60, 0x40]),   // CDS  2,4,X'40'(6)
        "stck" => seven(&[0xB2, 0x05, 0x60, 0x48]),  // STCK X'48'(6)
        "spka" => seven(&[0xB2, 0x0A, 0x00, 0x00]),  // SPKA 0
        "stnsm" => seven(&[0xAC, 0xFF, 0x60, 0x50]), // STNSM X'50'(6),X'FF'
        "lra" => seven(&[0xB1, 0x50, 0x60, 0x00]),   // LRA  5,0(0,6)
        "ipk" => seven(&[0xB2, 0x0B, 0x00, 0x00]),   // IPK
        "stosm" => seven(&[0xAD, 0x00, 0x60, 0x50]), // STOSM X'50'(6),X'00'
        "lpsw" => vec![0x82, 0x00, 0x60, 0x60],      // LPSW X'60'(6)
        "mc" => seven(&[0xAF, 0x00, 0x00, 0x00]),    // MC   0,0
        // STCTL and LCTL of CR2, and of CR2 and CR3.
        "stctl" => seven(&[0xB6, 0x22, 0x60, 0x50]), // STCTL 2,2,X'50'(6)
        "stctl2" => seven(&[0xB6, 0x23, 0x60, 0x50]), // STCTL 2,3,X'50'(6)
        "lctl" => seven(&[0xB7, 0x22, 0x60, 0x50]),  // LCTL 2,2,X'50'(6)
        "lctl2" => seven(&[0xB7, 0x23, 0x60, 0x50]), // LCTL 2,3,X'50'(6)
        "lctlm" => vec![
            0xB6, 0x00, 0x60, 0x50, // STCTL 0,0,X'50'(6)
            0x94, 0xD3, 0x60, 0x52, // NI    X'52'(6),X'D3'
            0xB7, 0x00, 0x60, 0x50, // LCTL  0,0,X'50'(6)
            0x96, 0x2C, 0x60, 0x52, // OI    X'52'(6),X'2C'
            0xB7, 0x00, 0x60, 0x50, // LCTL  0,0,X'50'(6)
            0x46, 0x80, 0xB0, 0x00, // BCT   8,0(0,11)
        ],
        "stosmm" => {
            // STNSM X'50'(6),X'FC'; STOSM X'50'(6),X'03'
            let mut v = [0xAC, 0xFC, 0x60, 0x50, 0xAD, 0x03, 0x60, 0x50].repeat(3);
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        "keysl" => {
            // SPKA X'80'; L 5,0(0,6); SPKA 0; L 5,0(0,6)
            let mut v = [
                0xB2, 0x0A, 0x00, 0x80, 0x58, 0x50, 0x60, 0x00, 0xB2, 0x0A, 0x00, 0x00, 0x58, 0x50,
                0x60, 0x00,
            ]
            .repeat(3);
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        "keys" => {
            // SPKA X'80'; LR 1,2; SPKA 0; LR 1,2
            let mut v = [
                0xB2, 0x0A, 0x00, 0x80, 0x18, 0x12, 0xB2, 0x0A, 0x00, 0x00, 0x18, 0x12,
            ]
            .repeat(3);
            v.extend([0x46, 0x80, 0xB0, 0x00]);
            v
        }
        "mvc" => seven(&[0xD2, 0xF9, 0x60, 0x03, 0x61, 0x00]), // MVC 3(250,6),256(6)
        "clc" => seven(&[0xD5, 0xF9, 0x60, 0x03, 0x61, 0x00]), // CLC 3(250,6),256(6)
        "xc" => seven(&[0xD7, 0xF9, 0x60, 0x03, 0x61, 0x00]),  // XC 3(250,6),256(6)
        "mvcin" => seven(&[0xE8, 0x63, 0x60, 0x03, 0x61, 0x63]), // MVCIN 3(100,6),355(6)
        // Operands aligned alike (both on doublewords).
        "mvca" => seven(&[0xD2, 0xF9, 0x60, 0x08, 0x61, 0x08]), // MVC 8(250,6),264(6)
        "clca" => seven(&[0xD5, 0xF9, 0x60, 0x08, 0x61, 0x08]), // CLC 8(250,6),264(6)
        "xca" => seven(&[0xD7, 0xF9, 0x60, 0x08, 0x61, 0x08]),  // XC 8(250,6),264(6)
        // XC of a field with itself: clearing it.
        "xcz" => seven(&[0xD7, 0xF9, 0x60, 0x03, 0x60, 0x03]), // XC 3(250,6),3(6)
        // Of 10 and 100 bytes, operands not aligned alike.
        "mvc10" => seven(&[0xD2, 0x09, 0x60, 0x03, 0x61, 0x00]), // MVC 3(10,6),256(6)
        "mvc100" => seven(&[0xD2, 0x63, 0x60, 0x03, 0x61, 0x00]), // MVC 3(100,6),256(6)
        "clc10" => seven(&[0xD5, 0x09, 0x60, 0x03, 0x61, 0x00]), // CLC 3(10,6),256(6)
        "clc100" => seven(&[0xD5, 0x63, 0x60, 0x03, 0x61, 0x00]), // CLC 3(100,6),256(6)
        "xc10" => seven(&[0xD7, 0x09, 0x60, 0x03, 0x61, 0x00]),  // XC 3(10,6),256(6)
        "xc100" => seven(&[0xD7, 0x63, 0x60, 0x03, 0x61, 0x00]), // XC 3(100,6),256(6)
        "mvcin10" => seven(&[0xE8, 0x09, 0x60, 0x03, 0x61, 0x09]), // MVCIN 3(10,6),265(6)
        // MVC of a byte to the next 250: propagating it.
        "mvc1" => seven(&[0xD2, 0xF9, 0x60, 0x04, 0x60, 0x03]), // MVC 4(250,6),3(6)
        "mvcl" => vec![
            0x98, 0x25, 0x60, 0x10, // LM   2,5,16(6)
            0x0E, 0x24, //             MVCL 2,4
            0x98, 0x25, 0x60, 0x20, // LM   2,5,32(6)
            0x0E, 0x24, //             MVCL 2,4
            0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
        ],
        // One MVCL of 4K or 1K, a copy or padded, and the LM before it.
        "mvclc" | "mvclp" | "mvclp1" => {
            let regs = match name {
                "mvclc" => 0x10,
                "mvclp" => 0x20,
                _ => 0x30,
            };
            vec![
                0x98, 0x25, 0x60, regs, // LM   2,5,regs(6)
                0x0E, 0x24, //             MVCL 2,4
                0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
            ]
        }
        _ => vec![
            0x18, 0x12, //             LR   1,2
            0x41, 0x30, 0x40, 0x00, // LA   3,0(0,4)
            0x58, 0x50, 0x60, 0x00, // L    5,0(0,6)
            0x50, 0x50, 0x60, 0x04, // ST   5,4(0,6)
            0x5A, 0x50, 0x60, 0x00, // A    5,0(0,6)
            0x1A, 0x71, //             AR   7,1
            0x19, 0x77, //             CR   7,7
            0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
        ],
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let steps: u64 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000_000);
    let dat = args.get(2).is_some_and(|a| a == "dat");
    let name = args.get(3).map_or("mix", String::as_str);
    let by_steps = args.get(4).is_some_and(|a| a == "step");
    // As a machine of one CPU has it: its writes need no barrier before
    // their look at the marks of code.
    let mut mem = MainStorage::new(4 << 20);
    mem.one_writer();
    // The target of the far branch: BCT 8,0(0,11).
    mem.write(0x1800, &[0x46, 0x80, 0xB0, 0x00]).unwrap();
    mem.write(0x1000, &program(name)).unwrap();
    // The other block of "lose" and "keep": 1,024 blocks on, or 128.
    let other: u32 = if name == "lose" { 0x20_1000 } else { 0x4_1000 };
    let mut back = [0x18, 0x12].repeat(7);
    back.extend([0x47, 0xF0, 0xB0, 0x00]); // BC 15,0(0,11)
    mem.write(u64::from(other), &back).unwrap();
    // The loops of "cross" and "along".
    for at in [0x17F0u64, 0x17EE] {
        let mut v = [0x18, 0x12].repeat(7);
        v.extend([0x41, 0x30, 0x40, 0x00]); // LA 3,0(0,4)
        v.extend([0x47, 0xF0, 0xB0 | (at >> 8 & 0xF) as u8, at as u8]); // BC 15,at
        if name == if at == 0x17F0 { "cross" } else { "along" } {
            mem.write(at, &v).unwrap();
        }
    }
    // The target of EXECUTE: LR 1,2.
    mem.write(0x8040, &[0x18, 0x12]).unwrap();
    // MVCL: X'C000' from X'D000' (4K), X'C000' padded with X'40', and
    // its first 1K padded with X'FF'.
    for (at, regs) in [
        (0x8010, [0xC000u32, 0x1000, 0xD000, 0x1000]),
        (0x8020, [0xC000, 0x1000, 0, 0x4000_0000]),
        (0x8030, [0xC000, 0x400, 0, 0xFF00_0000]),
    ] {
        let words: Vec<u8> = regs.iter().flat_map(|r| r.to_be_bytes()).collect();
        mem.write(at, &words).unwrap();
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.gpr[6] = 0x8000;
    cpu.gpr[11] = 0x1000;
    cpu.gpr[9] = other;
    cpu.gpr[8] = u32::MAX;
    if name.starts_with('f') && matches!(program(name)[0], 0x20..0x40 | 0x60..0x80) {
        // 1.0 in registers 0 and 2, 16.0 and a low part in the pair 4/6.
        cpu.fpr = [
            0x4110_0000_0000_0000,
            0x4110_0000_0000_0000,
            0x4210_0000_1234_5678,
            0x3412_3456_789A_BCDE,
        ];
        mem.write(0x8070, &0x4110_0000_0000_0000u64.to_be_bytes())
            .unwrap();
    }
    if name.starts_with("job") {
        (cpu.gpr[12], cpu.gpr[13], cpu.gpr[14], cpu.gpr[15]) = (0x2000, 0x3000, 0x4000, 0x5000);
    }
    cpu.psw = if dat {
        // Segment table at X'10000', one page table at X'11000'.
        mem.write(0x10000, &(0xF000_0000u32 | 0x11000).to_be_bytes())
            .unwrap();
        for page in 0..16u16 {
            mem.write(0x11000 + u64::from(page) * 2, &(page << 4).to_be_bytes())
                .unwrap();
        }
        cpu.cr[0] = (cpu.cr[0] & !0x00F8_0000) | 0x0080_0000;
        cpu.cr[1] = 0x0001_0000;
        Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00])
    } else {
        Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00])
    };
    if name == "lctlm" {
        // Enabled for external interruptions with the three masks the
        // loop turns off and on, and no timer due.
        cpu.psw.system_mask |= 0x01;
        cpu.cr[0] = (cpu.cr[0] & !0x0000_FFE0) | 0x0000_2C00;
        cpu.clock_comparator = u64::MAX;
        cpu.cpu_timer = u64::MAX >> 1;
    }
    if name == "stosmm" {
        // Enabled for I/O and external interruptions, with MVS's masks of
        // CR0, and no timer due.
        cpu.psw.system_mask |= 0x03;
        cpu.cr[0] = (cpu.cr[0] & !0x0000_FFE0) | 0x0000_EC40;
        cpu.clock_comparator = u64::MAX;
        cpu.cpu_timer = u64::MAX >> 1;
    }
    // The PSW that LPSW loads: the loop's.
    mem.write(0x8060, &cpu.psw.to_bytes()).unwrap();
    // CLC compares operands that are equal: the second a copy of the
    // first.
    if name.starts_with("clc") {
        let t = program(name);
        let n = usize::from(t[1]) + 1;
        let at = |hi: u8, lo: u8| 0x8000 + (u64::from(hi & 0xF) << 8 | u64::from(lo));
        let mut field = vec![0u8; n];
        mem.read(at(t[2], t[3]), &mut field).unwrap();
        mem.write(at(t[4], t[5]), &field).unwrap();
    }
    let start = Instant::now();
    let mut done = 0;
    while done < steps {
        let (n, step) = if by_steps {
            (1, cpu.step(&mem))
        } else {
            cpu.run(&mem, steps - done)
        };
        match step {
            Step::Executed => done += n,
            other => panic!("{other:?} at {:06X}", cpu.psw.address),
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "{steps} instructions of {name}, DAT {}{}: {seconds:.3} s, {:.1} million a second, {:.1} ns each",
        if dat { "on" } else { "off" },
        if by_steps { ", in steps" } else { "" },
        steps as f64 / seconds / 1e6,
        seconds * 1e9 / steps as f64
    );
}
