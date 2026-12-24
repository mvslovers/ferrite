//! Lockstep tests: Ferrite's S/370 CPU against the Hercules oracle.
//!
//! Every program runs instruction by instruction on both implementations;
//! after each step the architected state and the contents of all changed
//! pages are compared. The oracle part is skipped unless
//! `FERRITE_ORACLE_ADDR` is set (see `tools/oracle/README.md`); the
//! Ferrite-only checks always run.

mod common;

use std::time::Duration;

use common::{MAIN_SIZE, ORACLE_CPU_ID, oracle_state};

use ferrite_arch_s370::{ChannelType, Cpu, ProgramException, Psw, RunState, S370_FACILITIES, Step};
use ferrite_ccw::EndsTogether;
use ferrite_devices::printer::Printer;
use ferrite_mem::{MainStorage, PAGE, StorageKey};
use ferrite_oracle::{Arch, Client, CpuState, MISFIT, REPLAYED, Recorded, ServerInfo, StopReason};

/// BC-mode PSW, key 0, all interruptions disabled, address X'1000'.
const START_PSW: [u8; 8] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];

/// BC-mode disabled wait PSW, code X'AAAAAA' ("passed").
const WAIT_PASSED: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA];

/// BC-mode disabled wait PSW, code X'EEEEEE' (used as program new PSW).
const WAIT_PROGRAM_CHECK: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0xEE, 0xEE, 0xEE];

/// A test program: storage contents, initial PSW, CR0 and storage keys.
struct Program {
    name: &'static str,
    parts: Vec<(u64, Vec<u8>)>,
    start_psw: [u8; 8],
    cr0: u32,
    /// (absolute address of a 2K block, key byte)
    keys: Vec<(u64, u8)>,
    /// Pages that channel programs store into. The oracle transfers the
    /// data on its device threads, at no fixed step, so these pages are
    /// compared when the program ends.
    io_pages: Vec<u64>,
    /// Facilities installed on Ferrite besides the standard ones (D56),
    /// by id; the oracle has them all.
    facilities: Vec<&'static str>,
    /// Bytes the manual leaves unpredictable and the oracle stores
    /// otherwise than Ferrite, by absolute address and length: not
    /// compared.
    unpredictable: Vec<(u64, u64)>,
    /// The size of the main storage, the oracle's.
    main_size: u64,
}

impl Program {
    fn new(name: &'static str, parts: Vec<(u64, Vec<u8>)>) -> Self {
        Self {
            name,
            parts,
            start_psw: START_PSW,
            cr0: 0,
            keys: Vec::new(),
            io_pages: Vec::new(),
            facilities: Vec::new(),
            unpredictable: Vec::new(),
            main_size: MAIN_SIZE,
        }
    }
}

/// LA, AR, ST and LPSW into a disabled wait.
fn arithmetic() -> Program {
    Program::new(
        "arithmetic",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x10, 0x00, 0x05, // LA   1,5
                    0x41, 0x20, 0x00, 0x07, // LA   2,7
                    0x1A, 0x12, //             AR   1,2
                    0x50, 0x10, 0x02, 0x00, // ST   1,X'200'
                    0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
                ],
            ),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    )
}

/// A BCT loop with 4095 iterations.
fn counting_loop() -> Program {
    Program::new(
        "counting loop",
        vec![
            (
                0x1000,
                vec![
                    0x05, 0xC0, //             BALR 12,0         R12 -> X'1002'
                    0x41, 0x10, 0x0F, 0xFF, // LA   1,4095
                    0x41, 0x22, 0x00, 0x01, // LA   2,1(2)       loop
                    0x46, 0x10, 0xC0, 0x04, // BCT  1,4(12)
                    0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
                ],
            ),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    )
}

/// Compare, conditional branches, subtraction, load and test, overflow
/// without interruption, a subroutine call and a specification exception.
fn mixed() -> Program {
    let mut code = vec![0u8; 0x64];
    let mut put = |off: usize, bytes: &[u8]| code[off..off + bytes.len()].copy_from_slice(bytes);
    put(0x00, &[0x05, 0xC0]); //             BALR 12,0          R12 -> X'1002'
    put(0x02, &[0x41, 0x10, 0x00, 0x64]); // LA   1,100
    put(0x06, &[0x41, 0x20, 0x00, 0x64]); // LA   2,100
    put(0x0A, &[0x19, 0x12]); //             CR   1,2            CC 0
    put(0x0C, &[0x47, 0x80, 0xC0, 0x12]); // BC   8,X'12'(12)    taken
    put(0x10, &[0x41, 0x10, 0x00, 0x01]); // LA   1,1            skipped
    put(0x14, &[0x41, 0x30, 0x00, 0x07]); // LA   3,7
    put(0x18, &[0x1B, 0x23]); //             SR   2,3            93, CC 2
    put(0x1A, &[0x12, 0x43]); //             LTR  4,3            CC 2
    put(0x1C, &[0x58, 0xF0, 0xC0, 0x5E]); // L    15,X'5E'(12)   X'7FFFFFFF'
    put(0x20, &[0x1A, 0xFF]); //             AR   15,15          overflow, CC 3
    put(0x22, &[0x47, 0xE0, 0xC0, 0x2A]); // BC   14,X'2A'(12)   not taken
    put(0x26, &[0x41, 0xA0, 0xC0, 0x56]); // LA   10,X'56'(12)   subroutine
    put(0x2A, &[0x05, 0xEA]); //             BALR 14,10          call
    put(0x2C, &[0x50, 0x20, 0x0F, 0x80]); // ST   2,X'F80'
    put(0x30, &[0x06, 0x30]); //             BCTR 3,0            no branch
    put(0x32, &[0x82, 0x00, 0x0F, 0x05]); // LPSW X'F05'         specification
    put(0x58, &[0x41, 0x55, 0x00, 0x01]); // LA   5,1(5)         subroutine
    put(0x5C, &[0x07, 0xFE]); //             BCR  15,14          return
    put(0x60, &[0x7F, 0xFF, 0xFF, 0xFF]); // DC   X'7FFFFFFF'
    Program::new(
        "mixed",
        vec![(0x1000, code), (0x0068, WAIT_PROGRAM_CHECK.to_vec())],
    )
}

/// Two instruction-fetch exceptions: a branch to an odd address, then
/// (from the program-check handler) a branch beyond main storage.
fn fetch_exceptions() -> Program {
    let handler_psw = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00];
    Program::new(
        "fetch exceptions",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x10, 0x00, 0x01, // LA   1,1            odd address
                    0x07, 0xF1, //             BCR  15,1           specification
                ],
            ),
            (
                0x2000,
                vec![
                    0x58, 0x10, 0x00, 0x28, // L    1,X'28'        save old PSW
                    0x58, 0x20, 0x00, 0x2C, // L    2,X'2C'
                    0x50, 0x10, 0x0F, 0x80, // ST   1,X'F80'
                    0x50, 0x20, 0x0F, 0x84, // ST   2,X'F84'
                    0x58, 0x30, 0x0F, 0x90, // L    3,X'F90'       new PSW := wait
                    0x50, 0x30, 0x00, 0x68, // ST   3,X'68'
                    0x58, 0x30, 0x0F, 0x94, // L    3,X'F94'
                    0x50, 0x30, 0x00, 0x6C, // ST   3,X'6C'
                    0x58, 0x40, 0x0F, 0x98, // L    4,X'F98'       X'200000'
                    0x07, 0xF4, //             BCR  15,4           addressing
                ],
            ),
            (0x0068, handler_psw.to_vec()),
            (0x0F90, WAIT_PROGRAM_CHECK.to_vec()),
            (0x0F98, vec![0x00, 0x20, 0x00, 0x00]),
        ],
    )
}

/// EC mode: LPSW into an EC-mode PSW, then a specification exception
/// whose interruption code and ILC go to locations 140-143.
fn ec_mode() -> Program {
    Program::new(
        "EC mode",
        vec![
            (0x1000, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            // EC PSW: key 0, EC, CC 1, address X'2000'
            (0x0F00, vec![0x00, 0x08, 0x10, 0x00, 0x00, 0x00, 0x20, 0x00]),
            (
                0x2000,
                vec![
                    0x41, 0x10, 0x00, 0x2A, // LA   1,42
                    0x82, 0x00, 0x0F, 0x05, // LPSW X'F05'         specification
                ],
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    )
}

/// LPSW of an EC-mode PSW with a must-be-zero bit set: early
/// specification exception, ILC 0, the invalid PSW is the old PSW.
fn early_psw_exception() -> Program {
    Program::new(
        "early PSW exception",
        vec![
            (0x1000, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            // EC PSW with bit 39 set
            (0x0F00, vec![0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0x20, 0x00]),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    )
}

/// Low-address protection (CR0 bit 3): a store to location X'100'.
fn low_address_protection() -> Program {
    let mut p = Program::new(
        "low-address protection",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x10, 0x01, 0x23, // LA   1,X'123'
                    0x50, 0x10, 0x02, 0x00, // ST   1,X'200'       allowed
                    0x50, 0x10, 0x01, 0x00, // ST   1,X'100'       protected
                ],
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    );
    p.cr0 = 0x1000_0000;
    p
}

/// Key-controlled protection: PSW key 3, block X'3000' has key 5.
fn key_protection() -> Program {
    let mut p = Program::new(
        "key protection",
        vec![
            (
                0x1000,
                vec![
                    0x58, 0x10, 0x30, 0x00, // L    1,X'3000'      fetch allowed
                    0x41, 0x10, 0x00, 0x07, // LA   1,7
                    0x50, 0x10, 0x30, 0x00, // ST   1,X'3000'      protected
                ],
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    );
    p.start_psw = [0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];
    p.keys = vec![(0x3000, 0x50)];
    p
}

/// An unassigned opcode (X'00'): operation exception, ILC 1.
fn operation_exception() -> Program {
    Program::new(
        "operation exception",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x10, 0x00, 0x01, // LA   1,1
                    0x00, 0x00, //             DC   X'0000'        unassigned
                ],
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    )
}

/// A privileged instruction (SSK, not implemented by Ferrite yet) in the
/// problem state: privileged-operation exception from the catalogue.
fn privileged_operation() -> Program {
    let mut p = Program::new(
        "privileged operation",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x10, 0x00, 0x01, // LA   1,1
                    0x08, 0x12, //             SSK  1,2            privileged
                ],
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    );
    // BC mode, key 0, problem state
    p.start_psw = [0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];
    p
}

/// Decimal arithmetic, editing, MOVE LONG with padding and COMPARE LOGICAL
/// LONG.
fn decimal_and_long() -> Program {
    Program::new(
        "decimal and long",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0xA0, 0x00, 0x08, //             LA   10,8
                    0x89, 0xA0, 0x00, 0x0C, //             SLL  10,12          R10 -> X'8000'
                    0xF8, 0x32, 0xA0, 0x00, 0xA0, 0x10, // ZAP  0(4,10),16(3,10)    +12345
                    0xFA, 0x31, 0xA0, 0x00, 0xA0, 0x18, // AP   0(4,10),24(2,10)    +11346
                    0xFB, 0x31, 0xA0, 0x00, 0xA0, 0x18, // SP   0(4,10),24(2,10)    +12345
                    0xFC, 0x51, 0xA0, 0x20, 0xA0, 0x18, // MP   32(6,10),24(2,10)   -12332655
                    0xFD, 0x51, 0xA0, 0x20, 0xA0, 0x18, // DP   32(6,10),24(2,10)   +12345, -0
                    0xF9, 0x32, 0xA0, 0x00, 0xA0, 0x10, // CP   0(4,10),16(3,10)    CC 0
                    0xF0, 0x35, 0xA0, 0x00, 0x00, 0x02, // SRP  0(4,10),2,5         +1234500
                    0xF0, 0x35, 0xA0, 0x00, 0x00, 0x3E, // SRP  0(4,10),62,5        +12345
                    0xD2, 0x09, 0xA0, 0x40, 0xA0, 0x30, // MVC  64(10,10),48(10)
                    0xDE, 0x09, 0xA0, 0x40, 0xA0, 0x00, // ED   64(10,10),0(10)
                    0x41, 0x10, 0x00, 0x00, //             LA   1,0
                    0xD2, 0x09, 0xA0, 0x50, 0xA0, 0x30, // MVC  80(10,10),48(10)
                    0xDF, 0x09, 0xA0, 0x50, 0xA0, 0x00, // EDMK 80(10,10),0(10)
                    0x41, 0x20, 0xA1,
                    0x00, //             LA   2,256(0,10)    X'8100', 16 bytes
                    0x41, 0x30, 0x00, 0x10, //             LA   3,16
                    0x41, 0x40, 0xA0,
                    0x10, //             LA   4,16(0,10)     X'8010', 5 bytes
                    0x41, 0x50, 0x00, 0x05, //             LA   5,5
                    0xBF, 0x58, 0xA0, 0x60, //             ICM  5,8,96(10)     pad X'5C'
                    0x0E, 0x24, //                         MVCL 2,4            CC 2
                    0x41, 0x20, 0xA1, 0x00, //             LA   2,256(0,10)
                    0x41, 0x30, 0x00, 0x10, //             LA   3,16
                    0x41, 0x40, 0xA0, 0x10, //             LA   4,16(0,10)
                    0x41, 0x50, 0x00, 0x05, //             LA   5,5
                    0xBF, 0x58, 0xA0, 0x60, //             ICM  5,8,96(10)
                    0x0F, 0x24, //                         CLCL 2,4            CC 0
                    0x82, 0x00, 0x0F, 0x00, //             LPSW X'F00'
                ],
            ),
            (0x8010, vec![0x12, 0x34, 0x5C]), //            P'12345'
            (0x8018, vec![0x99, 0x9D]),       //            P'-999'
            (0x8020, vec![0x00, 0x00, 0x00, 0x12, 0x34, 0x5C]),
            // Edit pattern: fill, DS, ',', DS, DS, SS, DS, '.', DS, DS
            (
                0x8030,
                vec![0x40, 0x20, 0x6B, 0x20, 0x20, 0x21, 0x20, 0x4B, 0x20, 0x20],
            ),
            (0x8060, vec![0x5C]),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    )
}

/// Floating point: divide and multiply, add and halve, an extended product,
/// load complement, load rounded and a true zero.
fn floating_point() -> Program {
    Program::new(
        "floating point",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0xA0, 0x00, 0x08, // LA   10,8
                    0x89, 0xA0, 0x00, 0x0C, // SLL  10,12          R10 -> X'8000'
                    0x68, 0x00, 0xA0, 0x00, // LD   0,0(0,10)      1.0
                    0x68, 0x20, 0xA0, 0x08, // LD   2,8(0,10)      3.0
                    0x2D, 0x02, //             DDR  0,2            1/3
                    0x2C, 0x02, //             MDR  0,2            X'40FFFFFFFFFFFFFF'
                    0x78, 0x40, 0xA0, 0x10, // LE   4,16(0,10)     100.0
                    0x3A, 0x44, //             AER  4,4            200.0
                    0x34, 0x44, //             HER  4,4            100.0
                    0x67, 0x40, 0xA0, 0x08, // MXD  4,8(0,10)      300.0 in 4/6
                    0x60, 0x40, 0xA0, 0x20, // STD  4,32(0,10)
                    0x60, 0x60, 0xA0, 0x28, // STD  6,40(0,10)
                    0x23, 0x60, //             LCDR 6,0            CC 1
                    0x35, 0x20, //             LRER 2,0            X'41100000'
                    0x3B, 0x44, //             SER  4,4            true zero, CC 0
                    0x60, 0x00, 0xA0, 0x30, // STD  0,48(0,10)
                    0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
                ],
            ),
            (0x8000, vec![0x41, 0x10, 0, 0, 0, 0, 0, 0]),
            (0x8008, vec![0x41, 0x30, 0, 0, 0, 0, 0, 0]),
            (0x8010, vec![0x42, 0x64, 0x00, 0x00]),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    )
}

/// Control instructions: CPU identification, prefix and control registers
/// stored, storage keys set, inserted and reset, the PSW key changed and
/// inserted, the system mask stored and changed, MOVE WITH KEY and a SIGP
/// sense to this CPU.
fn control() -> Program {
    Program::new(
        "control",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0xA0, 0x00, 0x08, //             LA    10,8
                    0x89, 0xA0, 0x00, 0x0C, //             SLL   10,12         R10 -> X'8000'
                    0xB2, 0x02, 0xA0, 0x00, //             STIDP 0(10)
                    0xB2, 0x12, 0xA0, 0x08, //             STAP  8(10)
                    0xB2, 0x11, 0xA0, 0x0C, //             STPX  12(10)
                    0xB6, 0x0F, 0xA0, 0x10, //             STCTL 0,15,16(10)
                    0x41, 0x10, 0x00, 0xF6, //             LA    1,X'F6'       key F, R and C
                    0x41, 0x20, 0xA8, 0x00, //             LA    2,X'800'(0,10)
                    0x08, 0x12, //                         SSK   1,2
                    0x09,
                    0x32, //                         ISK   3,2           X'F0' in BC mode
                    0xB2, 0x13, 0xA8, 0x00, //             RRB   X'800'(10)    CC 3
                    0x09, 0x42, //                         ISK   4,2
                    0xB2, 0x0A, 0x00, 0x30, //             SPKA  X'30'         key 3
                    0xB2, 0x0B, 0x00, 0x00, //             IPK
                    0xB2, 0x0A, 0x00, 0x00, //             SPKA  0
                    0xAD, 0x40, 0xA0, 0x50, //             STOSM X'50'(10),X'40'
                    0xAC, 0x00, 0xA0, 0x51, //             STNSM X'51'(10),X'00'
                    0x41, 0x60, 0x00, 0x10, //             LA    6,16
                    0x41, 0x70, 0x00, 0x00, //             LA    7,0
                    0xD9, 0x67, 0xA1, 0x00, 0xA0, 0x00, // MVCK  X'100'(6,10),0(10),7
                    0x41, 0x50, 0x00, 0x00, //             LA    5,0
                    0xAE, 0x15, 0x00, 0x01, //             SIGP  1,5,1         sense, CC 0
                    0x82, 0x00, 0x0F, 0x00, //             LPSW  X'F00'
                ],
            ),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    )
}

/// Dynamic address translation with 4K pages and 64K segments: segment 0
/// maps virtual to the same real addresses, except page 9 (real X'30000')
/// and page 10 (invalid). Load and store through the moved page, LRA of a
/// valid and an invalid page, IPTE of page 9 and the page-translation
/// exception that follows.
fn translation() -> Program {
    let mut page_table = Vec::new();
    for page in 0..16u16 {
        let entry = match page {
            9 => 0x30 << 4,
            10 => (10 << 4) | 0x8,
            _ => page << 4,
        };
        page_table.extend_from_slice(&entry.to_be_bytes());
    }
    let mut p = Program::new(
        "translation",
        vec![
            (
                0x1000,
                vec![
                    0x05, 0xC0, //             BALR  12,0
                    0xB7, 0x01, 0xCE, 0xFE, // LCTL  0,1,X'EFE'(12)  CR0, CR1 from X'1F00'
                    0x82, 0x00, 0xCF, 0x06, // LPSW  X'F06'(12)      EC, DAT on, X'1100'
                ],
            ),
            (
                0x1100,
                vec![
                    0x41, 0xB0, 0x00, 0x09, // LA    11,9
                    0x89, 0xB0, 0x00, 0x0C, // SLL   11,12           R11 -> X'9000'
                    0x58, 0x10, 0xB0, 0x00, // L     1,0(11)         from real X'30000'
                    0x50, 0x10, 0xB0, 0x04, // ST    1,4(11)
                    0xB1, 0x20, 0xB0, 0x10, // LRA   2,16(11)        CC 0
                    0x41, 0x90, 0x00, 0x0A, // LA    9,10
                    0x89, 0x90, 0x00, 0x0C, // SLL   9,12            R9 -> X'A000'
                    0xB1, 0x30, 0x90, 0x00, // LRA   3,0(9)          CC 2, PTE address
                    0x41, 0x40, 0x00, 0x11, // LA    4,X'11'
                    0x89, 0x40, 0x00, 0x0C, // SLL   4,12            page table X'11000'
                    0xB2, 0x21, 0x00, 0x4B, // IPTE  4,11            page 9 invalid
                    0x58, 0x60, 0xB0, 0x00, // L     6,0(11)         page translation
                ],
            ),
            (0x1200, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (
                0x1F00,
                vec![
                    0x00, 0x80, 0x00, 0x00, // CR0: 4K pages, 64K segments
                    0x00, 0x01, 0x00, 0x00, // CR1: segment table X'10000', length 1
                    0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00, // EC PSW, DAT on
                ],
            ),
            (0x10000, vec![0xF0, 0x01, 0x10, 0x00]), // segment 0, page table X'11000'
            (0x11000, page_table),
            (0x30000, vec![0xCA, 0xFE, 0xBA, 0xBE]),
            // Program new PSW: EC mode, DAT off, X'1200'
            (0x0068, vec![0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x12, 0x00]),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.start_psw = START_PSW;
    p
}

/// External interruptions in EC or BC mode: an external call and an
/// emergency signal from this CPU to itself, the clock comparator set to
/// zero, and the CPU timer set to -1. The handler records the interruption
/// code and the CPU address from locations 132-133 (which it then sets to
/// ones in EC mode, to zeros in BC mode: Hercules stores zeros there, H15),
/// sets the comparator and the timer out of reach, and resumes.
fn external(ec: bool) -> Program {
    // The PSW byte with the EC-mode bit, where the code is stored, and the
    // contents of 132-133 before an interruption.
    let (mode, code, fill) = if ec {
        (0x08, 134, 0xFF)
    } else {
        (0x00, 26, 0x00)
    };
    Program::new(
        if ec { "external EC" } else { "external BC" },
        vec![
            (
                0x1000,
                vec![
                    0xB2, 0x08, 0x0F, 0x58, // SPT   X'F58'         CPU timer positive
                    0xB2, 0x06, 0x0F, 0x48, // SCKC  X'F48'         comparator all ones
                    0xB7, 0x00, 0x0F, 0x60, // LCTL  0,0,X'F60'     subclass masks
                    0x41, 0x70, 0x00, 0x00, // LA    7,0            record index
                    0x41, 0x50, 0x00, 0x00, // LA    5,0            this CPU
                    0x82, 0x00, 0x0F, 0x08, // LPSW  X'F08'         EC, enabled, X'1100'
                ],
            ),
            (
                0x1100,
                vec![
                    0xAE, 0x15, 0x00, 0x02, // SIGP  1,5,2          external call
                    0xAE, 0x15, 0x00, 0x03, // SIGP  1,5,3          emergency signal
                    0xB2, 0x06, 0x0F, 0x40, // SCKC  X'F40'         comparator zero
                    0xB2, 0x08, 0x0F, 0x48, // SPT   X'F48'         CPU timer -1
                    0x82, 0x00, 0x0F, 0x00, // LPSW  X'F00'
                ],
            ),
            (
                0x1200,
                vec![
                    0x48, 0x10, 0x00, code, // LH    1,134 or 26    interruption code
                    0x40, 0x17, 0x0E, 0x00, // STH   1,X'E00'(7)
                    0x48, 0x20, 0x00, 0x84, // LH    2,132          CPU address
                    0x40, 0x27, 0x0E, 0x20, // STH   2,X'E20'(7)
                    0x92, fill, 0x00, 0x84, // MVI   132,fill
                    0x92, fill, 0x00, 0x85, // MVI   133,fill
                    0x41, 0x70, 0x70, 0x02, // LA    7,2(7)
                    0xB2, 0x06, 0x0F, 0x48, // SCKC  X'F48'
                    0xB2, 0x08, 0x0F, 0x58, // SPT   X'F58'
                    0x82, 0x00, 0x00, 0x18, // LPSW  X'18'          external old PSW
                ],
            ),
            // External new PSW: disabled, X'1200'
            (0x0058, vec![0x00, mode, 0x00, 0x00, 0x00, 0x00, 0x12, 0x00]),
            (0x0084, vec![fill, fill]),
            (0x0F00, WAIT_PASSED.to_vec()),
            // External mask, X'1100'
            (0x0F08, vec![0x01, mode, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00]),
            (0x0F40, vec![0; 8]),
            (0x0F48, vec![0xFF; 8]),
            (0x0F58, vec![0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            // CR0: emergency signal, external call, clock comparator and
            // CPU timer subclasses
            (0x0F60, vec![0x00, 0x00, 0x6C, 0x00]),
        ],
    )
}

/// SIGNAL PROCESSOR orders that change the state of this CPU: start (no
/// effect), stop, restart, stop and store status, CPU reset (which clears
/// a pending external call) and initial CPU reset. After the initial CPU
/// reset the zero PSW executes the restart new PSW at location 0, an
/// operation exception.
fn cpu_states() -> Program {
    let mut control = Vec::new();
    for r in 0..16u32 {
        let value: u32 = match r {
            0 | 14 => 0,
            2 => 0x0000_FFFF,
            15 => 0x0000_1000,
            _ => 0x0101_0101 * r,
        };
        control.extend_from_slice(&value.to_be_bytes());
    }
    Program::new(
        "CPU states",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x50, 0x00, 0x00, // LA    5,0            this CPU
                    0x41, 0x30, 0x03, 0x33, // LA    3,X'333'
                    0x68, 0x20, 0x0F, 0x90, // LD    2,X'F90'
                    0xB2, 0x08, 0x0F, 0x80, // SPT   X'F80'
                    0xB2, 0x06, 0x0F, 0x88, // SCKC  X'F88'
                    0xAE, 0x15, 0x00, 0x04, // SIGP  1,5,4          start: no effect
                    0xAE, 0x15, 0x00, 0x05, // SIGP  1,5,5          stop
                    0xAE, 0x15, 0x00, 0x06, // SIGP  1,5,6          restart, X'1100'
                ],
            ),
            (
                0x1100,
                vec![
                    0xAE, 0x15, 0x00, 0x09, // SIGP  1,5,9          stop and store status
                    0xAE, 0x15, 0x00, 0x01, // SIGP  1,5,1          sense: CC 0
                    0xAE, 0x15, 0x00, 0x02, // SIGP  1,5,2          external call
                    0xAE, 0x15, 0x00, 0x01, // SIGP  1,5,1          sense: CC 1
                    0xAE, 0x15, 0x00, 0x0C, // SIGP  1,5,12         CPU reset
                    0xAE, 0x15, 0x00, 0x01, // SIGP  1,5,1          sense: CC 0
                    0xB7, 0x0F, 0x0F, 0x40, // LCTL  0,15,X'F40'
                    0xB2, 0x10, 0x0F, 0x98, // SPX   X'F98'         prefix X'4000'
                    0xAE, 0x15, 0x00, 0x0B, // SIGP  1,5,11         initial CPU reset
                ],
            ),
            (0x1200, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            // Restart new PSW: X'1100'
            (0x0000, vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00]),
            // Program new PSW: X'1200'
            (0x0068, vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x12, 0x00]),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F40, control),
            (
                0x0F80,
                vec![
                    0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, // CPU timer
                    0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0x00, // clock comparator
                    0x41, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, // FPR 2
                    0x00, 0x00, 0x40, 0x00, // prefix
                ],
            ),
        ],
    )
}

/// Appends `insn` to `code` at `origin`, preceded by LA 11 with the address
/// after it (base register 12 = X'1000'), so that the program-interruption
/// handler of [`asn`] resumes there.
fn guarded(code: &mut Vec<u8>, origin: u32, insn: &[u8]) {
    let next = origin + code.len() as u32 + 4 + insn.len() as u32 - 0x1000;
    code.extend_from_slice(&[0x41, 0xB0, 0xC0 | (next >> 8) as u8, next as u8]);
    code.extend_from_slice(insn);
}

/// Appends a PROGRAM TRANSFER to the instruction after it, in the problem
/// state, with the PSW-key mask X'FFFF' and PASN 1 (from X'F4C').
fn to_problem_state(code: &mut Vec<u8>, origin: u32) {
    let target = origin + code.len() as u32 + 16 - 0x1000;
    code.extend_from_slice(&[0x41, 0xE0, 0xC0 | (target >> 8) as u8, target as u8]); // LA 14,target(12)
    code.extend_from_slice(&[0x41, 0xE0, 0xE0, 0x01]); // LA 14,1(14)
    code.extend_from_slice(&[0x58, 0x30, 0x0F, 0x4C]); // L 3,X'F4C'
    code.extend_from_slice(&[0xB2, 0x28, 0x00, 0x3E]); // PT 3,14
}

/// An ASN-second-table entry: ATO, AX, ATL, STD and LTD; `first` replaces
/// the first word (invalid or reserved bits).
fn aste(first: Option<u32>, ato: u32, ax: u16, std: u32, ltd: u32) -> Vec<u8> {
    let words = [first.unwrap_or(ato), u32::from(ax) << 16, std, ltd];
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// Dual-address space with DAT on: SET SECONDARY ASN to the primary ASN,
/// with a space switch, and with secondary-authority, ASX-translation,
/// AFX-translation, ASN-translation-specification and special-operation
/// exceptions; LOAD ADDRESS SPACE PARAMETERS with condition codes 0 to 2
/// (Hercules does not set cc 3, H16), its control bits and its
/// specification and ASN-translation-specification exceptions; PROGRAM
/// CALL to the current primary and with a space switch, each returning by
/// PROGRAM TRANSFER, with LX-translation, EX-translation, PC-translation-
/// specification, ASX-translation and privileged-operation exceptions;
/// PROGRAM TRANSFER with privileged-operation and specification
/// exceptions. The program-interruption handler resumes after the
/// instruction.
///
/// ASN tables: the ASN-first table at X'12000' (AFX 1 invalid), the
/// ASN-second table at X'12400': ASN 1 (primary) and 2 are authorized for
/// AX 0-3, ASN 3 not (S bit 0 for AX 1), ASN 4 is invalid, ASN 5 has a
/// reserved bit, ASN 6 a space-switch-event control (not used, H16).
/// Linkage table at
/// X'13000': LX 0, LX 1 invalid, LX 2 with a reserved bit (not used, H18);
/// entry table at
/// X'13100': EX 0 PC to the current primary, EX 1 to ASN 2, EX 2 with a
/// reserved bit, EX 3 with AKM X'0001', EX 4 to ASN 6 (not used), EX 5 to
/// ASN 4.
fn asn() -> Program {
    let ssar2 = [0xB2, 0x25, 0x00, 0x20]; // SSAR 2
    let la2 = |v: u8| [0x41, 0x20, 0x00, v]; // LA 2,v
    let lasp = |d1: u8, d2: u8| [0xE5, 0x00, 0x0E, d1, 0x00, d2]; // LASP X'Ed1',d2
    let origin = 0x1100;
    let mut main = Vec::new();
    for v in [1, 2, 3, 4, 0x40, 5] {
        main.extend_from_slice(&la2(v));
        guarded(&mut main, origin, &ssar2);
    }
    for (d1, d2) in [
        (0x00, 0),
        (0x08, 4),
        (0x10, 0),
        (0x18, 0),
        (0x20, 1),
        (0x28, 2),
        (0x01, 0),
        (0x30, 0),
    ] {
        guarded(&mut main, origin, &lasp(d1, d2));
    }
    let pc = |d: u8| [0xB2, 0x18, 0x00, d]; // PC d
    let pt = [0xB2, 0x28, 0x00, 0x3E]; // PT 3,14
    for d in [0x00, 0x01, 0x02, 0x08] {
        guarded(&mut main, origin, &pc(d));
    }
    guarded(&mut main, origin, &[0xB2, 0x18, 0x01, 0x00]); // PC X'100'
    main.extend_from_slice(&[0x41, 0x90, 0x00, 0x01]); // LA 9,1
    main.extend_from_slice(&[0x89, 0x90, 0x00, 0x0D]); // SLL 9,13: LX 32
    guarded(&mut main, origin, &[0xB2, 0x18, 0x90, 0x00]); // PC 0(9)
    guarded(&mut main, origin, &pc(0x05));
    to_problem_state(&mut main, origin);
    guarded(&mut main, origin, &pc(0x03));
    to_problem_state(&mut main, origin);
    main.extend_from_slice(&[0x41, 0xE0, 0xC1, 0x00]); // LA 14,X'100'(12)
    guarded(&mut main, origin, &pt);
    main.extend_from_slice(&[0x58, 0xE0, 0x0F, 0x50]); // L 14,X'F50'
    guarded(&mut main, origin, &pt);
    main.extend_from_slice(&[0xB7, 0xEE, 0x0F, 0x48]); // LCTL 14,14,X'F48'
    guarded(&mut main, origin, &ssar2);
    main.extend_from_slice(&[0x82, 0x00, 0x0F, 0x00]); // LPSW X'F00'

    let mut control = [0u32; 16];
    control[0] = 0x0080_0000; // 4K pages, 64K segments
    control[1] = 0x0001_0000; // primary segment table X'10000'
    control[3] = 0x8000_0001; // PKM key 0, SASN 1
    control[4] = 0x0001_0001; // AX 1, PASN 1
    control[5] = 0x8001_3000; // subsystem linkage, linkage table X'13000'
    control[7] = 0x0001_0000;
    control[14] = 0x0008_0012; // ASN translation, ASN-first table X'12000'
    let control: Vec<u8> = control.iter().flat_map(|w| w.to_be_bytes()).collect();

    let mut segments = vec![0xF0, 0x01, 0x10, 0x00]; // segment 0: page table X'11000'
    for _ in 1..16 {
        segments.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    }
    let pages: Vec<u8> = (0..16u16).flat_map(|p| (p << 4).to_be_bytes()).collect();
    let mut second = vec![0u8; 16]; // ASX 0 unused
    second.extend(aste(None, 0x12800, 1, 0x0001_0000, 0x8001_3000));
    second.extend(aste(None, 0x12800, 2, 0x0002_0000, 0x8001_3000));
    second.extend(aste(None, 0x12810, 3, 0x0003_0000, 0));
    second.extend(aste(Some(0x8000_0000), 0, 0, 0, 0));
    second.extend(aste(Some(0x0001_2802), 0, 5, 0x0005_0000, 0));
    second.extend(aste(None, 0x12800, 6, 0x0006_0001, 0));
    let doublewords: [[u16; 4]; 7] = [
        [0x4000, 2, 1, 1],
        [0x8000, 1, 0, 1],
        [0x8000, 1, 1, 4],
        [0x8000, 3, 1, 1],
        [0x8000, 3, 1, 1],
        [0x8000, 2, 0x0123, 1],
        [0x8000, 1, 1, 5],
    ];
    let linkage: Vec<u8> = [0x0001_3101u32, 0x8000_0000, 0x0101_3101]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let entries: [[u32; 4]; 6] = [
        [0x8000_0000, 0x0000_1400, 0x1234_5678, 0x4000_0000],
        [0x8000_0002, 0x0000_1400, 0x2222_2222, 0x0100_0000],
        [0x8000_0000, 0x0100_1400, 0, 0],
        [0x0001_0000, 0x0000_1400, 0, 0],
        [0x8000_0006, 0x0000_1400, 0, 0],
        [0x8000_0004, 0x0000_1400, 0, 0],
    ];
    let entries: Vec<u8> = entries
        .iter()
        .flatten()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let parameters: Vec<u8> = doublewords
        .iter()
        .flatten()
        .flat_map(|h| h.to_be_bytes())
        .collect();
    Program::new(
        "ASN",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0xC0, 0x08, 0x00, // LA    12,X'800'
                    0x41, 0xC0, 0xC8, 0x00, // LA    12,X'800'(12)  X'1000'
                    0xB7, 0x0F, 0xCF, 0x00, // LCTL  0,15,X'F00'(12)
                    0x82, 0x00, 0xCF, 0x40, // LPSW  X'F40'(12)     EC, DAT on
                ],
            ),
            (0x1100, main),
            (
                0x1300,
                vec![
                    0x50, 0xB0, 0x0F, 0x84, // ST    11,X'F84'
                    0x82, 0x00, 0x0F, 0x80, // LPSW  X'F80'         resume
                ],
            ),
            (0x1F00, control),
            (0x1F40, vec![0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00]),
            // Program new PSW: EC, DAT on, X'1300'
            (0x0068, vec![0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x13, 0x00]),
            (0x0E00, parameters),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F48, vec![0; 4]),
            (0x0F4C, vec![0xFF, 0xFF, 0x00, 0x01, 0x01, 0x00, 0x10, 0x00]),
            (0x1400, pt.to_vec()),
            (0x0F80, vec![0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
            (0x10000, segments.clone()),
            (0x20000, segments.clone()),
            (0x60000, segments),
            (0x13000, linkage),
            (0x13100, entries),
            (0x11000, pages),
            // ASN-first table: AFX 0, AFX 1 invalid
            (
                0x12000,
                vec![0x00, 0x01, 0x24, 0x00, 0x80, 0x00, 0x00, 0x00],
            ),
            (0x12400, second),
            // Authority tables: AX 0 and 1 with P and S; AX 1 without S
            (0x12800, vec![0xFF]),
            (0x12810, vec![0xE0]),
        ],
    )
}

/// The I/O instructions in a configuration without channels: condition
/// code 3 for each (p. 13-13); CONNECT and DISCONNECT CHANNEL SET with the
/// channel sets 0 to 3 and nonexistent ones; then TEST I/O in the problem
/// state, a privileged-operation exception.
fn no_channels() -> Program {
    Program::new(
        "no channels",
        vec![
            (
                0x1000,
                vec![
                    0x9D, 0x00, 0x00, 0x00, // TIO   X'000'
                    0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
                    0x9C, 0x01, 0x01, 0x90, // SIOF  X'190'
                    0x9D, 0x01, 0x00, 0x0E, // CLRIO X'00E'
                    0x9E, 0x00, 0x0F, 0xFF, // HIO   X'FFF'
                    0x9E, 0x01, 0x00, 0x0E, // HDV   X'00E'
                    0x9F, 0x00, 0x00, 0x00, // TCH   X'000'
                    0x9F, 0x01, 0x01, 0x00, // CLRCH X'100'
                    0xB2, 0x03, 0x00, 0x00, // STIDC X'000'
                    0xB2, 0x00, 0x00, 0x00, // CONCS X'000'        connected: cc 0
                    0xB2, 0x01, 0x00, 0x01, // DISCS X'001'        not connected: cc 0
                    0xB2, 0x00, 0x00, 0x03, // CONCS X'003'        cc 0
                    0xB2, 0x00, 0x00, 0x04, // CONCS X'004'        cc 3
                    0xB2, 0x01, 0x00, 0x00, // DISCS X'000'        cc 0
                    0xB2, 0x01, 0x0F, 0xFF, // DISCS X'FFF'        cc 3
                    0xB2, 0x00, 0x00, 0x00, // CONCS X'000'        cc 0
                    0x82, 0x00, 0x0F, 0x08, // LPSW  X'F08'         problem state
                ],
            ),
            (0x1100, vec![0x9D, 0x00, 0x00, 0x00]), // TIO X'000'
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00]),
            // Program new PSW: the wait
            (0x0068, WAIT_PASSED.to_vec()),
        ],
    )
}

/// Program-event recording in EC mode, enabled by LCTL and LPSW: general-
/// register alteration of a register in and out of the CR9 mask,
/// successful branching, storage alteration in and out of the area, and
/// instruction fetching of an EX target in the area. The program-
/// interruption handler runs with PER off and resumes after the
/// instruction.
fn per() -> Program {
    let origin = 0x1100;
    let mut main = Vec::new();
    guarded(&mut main, origin, &[0x1A, 0x11]); // AR 1,1: GR1 not in the mask
    guarded(&mut main, origin, &[0x1A, 0x88]); // AR 8,8: GR alteration
    let next = origin + main.len() as u32 + 8 - 0x1000;
    guarded(
        &mut main,
        origin,
        &[0x47, 0xF0, 0xC0 | (next >> 8) as u8, next as u8],
    ); // B next
    guarded(&mut main, origin, &[0x47, 0x00, 0xC0, 0x00]); // NOP: not taken
    guarded(&mut main, origin, &[0x50, 0x10, 0x0F, 0xF0]); // ST 1,X'FF0': outside
    guarded(&mut main, origin, &[0x50, 0x10, 0xC2, 0x04]); // ST 1,X'204'(12): in the area
    guarded(&mut main, origin, &[0x44, 0x00, 0xC2, 0x10]); // EX 0,X'210'(12): target in the area
    main.extend_from_slice(&[0x82, 0x00, 0x0F, 0x00]); // LPSW X'F00'
    Program::new(
        "PER",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0xC0, 0x08, 0x00, // LA    12,X'800'
                    0x41, 0xC0, 0xC8, 0x00, // LA    12,X'800'(12)  X'1000'
                    0xB7, 0x9B, 0xCF, 0x00, // LCTL  9,11,X'F00'(12)
                    0x82, 0x00, 0xCF, 0x40, // LPSW  X'F40'(12)     EC, PER
                ],
            ),
            (0x1100, main),
            (
                0x1300,
                vec![
                    0x50, 0xB0, 0x0F, 0x84, // ST    11,X'F84'
                    0x82, 0x00, 0x0F, 0x80, // LPSW  X'F80'         resume, PER
                ],
            ),
            // CR9: all events, GR 8; CR10, CR11: X'1200' to X'12FF'
            (
                0x1F00,
                vec![
                    0xF0, 0x00, 0x00, 0x80, 0x00, 0x00, 0x12, 0x00, 0x00, 0x00, 0x12, 0xFF,
                ],
            ),
            (0x1F40, vec![0x40, 0x08, 0x00, 0x00, 0x00, 0x00, 0x11, 0x00]),
            (0x1210, vec![0x18, 0x23]), // LR 2,3
            // Program new PSW: EC, PER off, X'1300'
            (0x0068, vec![0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x13, 0x00]),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F80, vec![0x40, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
        ],
    )
}

/// The I/O address of the 1403 printer (`tools/oracle/oracle.cnf`).
const PRINTER: u16 = 0x20E;

/// A format-0 CCW.
fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [command, a1, a2, a3, flags, 0, c0, c1]
}

/// START I/O on the 1403 printer at X'20E', each channel program ended in
/// an enabled wait state by the I/O interruption; the handler returns to
/// the instruction after the wait. The channel programs are those on
/// which the oracle and the manuals agree (H24 to H32): write with a skip
/// and a space, command chaining to a no-op, data chaining, TIC, a full
/// line, an invalid command code and a TIC to a TIC in command chaining,
/// and sense with SLI. After the first, TEST I/O, START I/O, TEST
/// CHANNEL and CLEAR I/O on the available device and on a device and a
/// channel that do not exist; at the end a program in EC mode, with the
/// channel enabled in CR2.
fn printer() -> Program {
    use ferrite_media::ebcdic::encode;
    const CC: u8 = 0x40;
    const CD: u8 = 0x80;
    const SLI: u8 = 0x20;
    let line: String = (0..132).map(|i| (b'A' + (i % 26) as u8) as char).collect();
    // (address, CCWs) of each program, in the order of execution.
    let programs: Vec<(u32, Vec<[u8; 8]>)> = vec![
        // Write, skip to channel 1 after print.
        (0x2000, vec![ccw(0x89, 0x2800, 0, 1)]),
        // Write, space 1; no-op.
        (0x2010, vec![ccw(0x09, 0x2810, CC, 5), ccw(0x03, 0, 0, 1)]),
        // Data chaining.
        (
            0x2030,
            vec![ccw(0x09, 0x2820, CD, 3), ccw(0x09, 0x2830, 0, 2)],
        ),
        // TIC to the third CCW.
        (
            0x2050,
            vec![
                ccw(0x09, 0x2840, CC, 3),
                ccw(0x08, 0x2070, 0, 0),
                [0; 8],
                [0; 8],
                ccw(0x09, 0x2848, 0, 3),
            ],
        ),
        // A full line.
        (0x2080, vec![ccw(0x09, 0x2900, 0, 132)]),
        // Command chaining to command code zero: program check.
        (0x20C0, vec![ccw(0x09, 0x2850, CC, 1), ccw(0x00, 0, 0, 1)]),
        // Command chaining to a TIC to a TIC: program check.
        (
            0x20D0,
            vec![
                ccw(0x09, 0x2850, CC, 1),
                ccw(0x08, 0x20E0, 0, 0),
                ccw(0x08, 0x20E8, 0, 0),
            ],
        ),
        // Sense, one byte.
        (0x2090, vec![ccw(0x04, 0x3000, SLI, 1)]),
        // Write, space 2, in EC mode.
        (0x20A0, vec![ccw(0x11, 0x2860, 0, 7)]),
    ];
    let ec_program = programs.len() - 1;

    let mut code = Vec::new();
    let mut parts: Vec<(u64, Vec<u8>)> = Vec::new();
    let [dev_hi, dev_lo] = PRINTER.to_be_bytes();
    for (i, (address, ccws)) in programs.iter().enumerate() {
        let caw = 0xE00 + 4 * i as u16;
        let wait = 0xF10 + 8 * i as u16;
        if i == ec_program {
            code.extend_from_slice(&[0xB7, 0x22, 0x0F, 0x60]); // LCTL 2,2,X'F60'
        }
        code.extend_from_slice(&[0xD2, 0x03, 0x00, 0x48, (caw >> 8) as u8, caw as u8]); // MVC 72(4),CAW
        code.extend_from_slice(&[0x9C, 0x00, dev_hi, dev_lo]); // SIO X'20E'
        code.extend_from_slice(&[0x82, 0x00, (wait >> 8) as u8, wait as u8]); // LPSW wait
        let next = 0x1000 + code.len() as u16;
        let psw = if i == ec_program {
            // EC mode, I/O mask, wait
            [0x02, 0x0A, 0, 0, 0, 0, (next >> 8) as u8, next as u8]
        } else {
            // BC mode, channel 2 mask, wait
            [0x20, 0x02, 0, 0, 0, 0, (next >> 8) as u8, next as u8]
        };
        parts.push((u64::from(wait), psw.to_vec()));
        parts.push((u64::from(caw), address.to_be_bytes().to_vec()));
        parts.push((u64::from(*address), ccws.concat()));
        if i == 0 {
            code.extend_from_slice(&[
                0x9D, 0x00, dev_hi, dev_lo, // TIO   X'20E'         available
                0x9D, 0x00, dev_hi, 0x0F, // TIO   X'20F'         not operational
                0x9C, 0x00, dev_hi, 0x0F, // SIO   X'20F'
                0x9F, 0x00, 0x02, 0x00, // TCH   X'200'         available
                0x9F, 0x00, 0x03, 0x00, // TCH   X'300'         not operational
                0x9D, 0x01, dev_hi, dev_lo, // CLRIO X'20E'
            ]);
        }
    }
    code.extend_from_slice(&[
        0x9D, 0x00, dev_hi, dev_lo, // TIO   X'20E'
        0x82, 0x00, 0x0F, 0x00, // LPSW  X'F00'
    ]);
    parts.extend([
        (0x1000, code),
        (
            0x1300,
            vec![
                0xD2, 0x07, 0x0F, 0x80, 0x00, 0x38, // MVC   X'F80'(8),56    I/O old PSW
                0x94, 0x00, 0x0F, 0x80, // NI    X'F80',X'00'   disabled
                0x94, 0xFD, 0x0F, 0x81, // NI    X'F81',X'FD'   not waiting
                0x82, 0x00, 0x0F, 0x80, // LPSW  X'F80'
            ],
        ),
        (0x2800, encode(" ")),
        (0x2810, encode("HELLO")),
        (0x2820, encode("HEL")),
        (0x2830, encode("LO")),
        (0x2840, encode("ONE")),
        (0x2848, encode("TWO")),
        (0x2850, encode("A")),
        (0x2860, encode("EC MODE")),
        (0x2900, encode(&line)),
        // I/O new PSW: BC mode, disabled, X'1300'
        (0x0078, vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x13, 0x00]),
        (0x0F00, WAIT_PASSED.to_vec()),
        // CR2: channel 2
        (0x0F60, vec![0x20, 0x00, 0x00, 0x00]),
        // Program new PSW: the wait
        (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
    ]);
    Program {
        io_pages: vec![0x3000],
        ..Program::new("printer", parts)
    }
}

/// The storage of the oracle with extended real addressing
/// (`tools/oracle/oracle-era.cnf`): 48 MiB, so that page frames above 16
/// MiB are in it and those from 48 MiB on are not.
const ERA_MAIN_SIZE: u64 = 48 << 20;

/// Extended real addressing (D137) on 48 MiB: LRA of pages whose entries
/// have bits 13 and 14 on, ISKE, SSKE, ISK and RRBE on the block at
/// X'2005000', a sense through a 31-bit IDAW to X'2005800', then with DAT
/// on stores through those pages and a fetch from a frame beyond the
/// storage, an addressing exception.
fn extended_real_addressing() -> Program {
    let [dev_hi, dev_lo] = PRINTER.to_be_bytes();
    // Pages 0-3 at their own addresses; 4 at X'2005000', 5 at
    // X'2FFF000', 6 at X'3005000' (beyond the storage), 7 invalid.
    let ptes: Vec<u8> = [
        0x0000u16, 0x0010, 0x0020, 0x0030, 0x0054, 0xFFF4, 0x0056, 0x0078,
    ]
    .iter()
    .flat_map(|p| p.to_be_bytes())
    .collect();
    let mut code = vec![
        0xB7, 0x11, 0x0F, 0x00, // LCTL  1,1,X'F00'
        0x58, 0x90, 0x0F, 0x04, // L     9,X'F04'       X'4000'
        0xB1, 0x20, 0x90, 0x00, // LRA   2,0(9)         X'2005000'
        0x58, 0x90, 0x0F, 0x08, // L     9,X'F08'       X'5000'
        0xB1, 0x40, 0x90, 0x00, // LRA   4,0(9)         X'2FFF000'
        0x58, 0x90, 0x0F, 0x0C, // L     9,X'F0C'       X'6000'
        0xB1, 0x50, 0x90, 0x00, // LRA   5,0(9)         X'3005000'
        0x58, 0x90, 0x0F, 0x10, // L     9,X'F10'       X'7000'
        0xB1, 0x60, 0x90, 0x00, // LRA   6,0(9)         cc 2
        0x58, 0xA0, 0x0F, 0x14, // L     10,X'F14'      X'2005000'
        0x58, 0xB0, 0x0F, 0x18, // L     11,X'F18'      key X'50'
        0xB2, 0x2B, 0x00, 0xBA, // SSKE  11,10
        0xB2, 0x29, 0x00, 0xCA, // ISKE  12,10
        0x09, 0xDA, //             ISK   13,10          X'5000'
        0xB2, 0x2A, 0x00, 0x0A, // RRBE  0,10
        0xD2, 0x03, 0x00, 0x48, 0x0F, 0x40, // MVC 72(4),X'F40'   CAW
        0x9C, 0x00, dev_hi, dev_lo, // SIO   X'20E'
        0x82, 0x00, 0x0F, 0x30, // LPSW  X'F30'         enabled wait
    ];
    let next = 0x1000 + code.len() as u16;
    code.extend_from_slice(&[
        0x82, 0x00, 0x0F, 0x20, // LPSW  X'F20'         DAT on, X'1100'
    ]);
    let dat = vec![
        0x58, 0x80, 0x0F, 0x1C, // L     8,X'F1C'
        0x58, 0x90, 0x0F, 0x04, // L     9,X'F04'
        0x50, 0x80, 0x90, 0x00, // ST    8,0(9)         X'2005000'
        0x58, 0x70, 0x90, 0x00, // L     7,0(9)
        0x58, 0x90, 0x0F, 0x08, // L     9,X'F08'
        0x50, 0x80, 0x9F, 0xFC, // ST    8,X'FFC'(9)    X'2FFFFFC'
        0x58, 0x90, 0x0F, 0x0C, // L     9,X'F0C'
        0x58, 0x70, 0x90, 0x00, // L     7,0(9)         addressing
    ];
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|x| x.to_be_bytes()).collect() };
    let mut p = Program::new(
        "extended real addressing",
        vec![
            (0x1000, code),
            (0x1100, dat),
            (0x1200, vec![0x82, 0x00, 0x0F, 0x28]), // LPSW X'F28'
            (0x2000, 0xF000_3000u32.to_be_bytes().to_vec()),
            (0x3000, ptes),
            (
                0x0F00,
                words(&[
                    0x0000_2000,
                    0x0000_4000,
                    0x0000_5000,
                    0x0000_6000,
                    0x0000_7000,
                    0x0200_5000,
                    0x0000_0050,
                    0xC1C2_C3C4,
                ]),
            ),
            // EC mode, DAT on, X'1100'; the end.
            (0x0F20, vec![0x04, 0x08, 0, 0, 0, 0, 0x11, 0x00]),
            (0x0F28, WAIT_PASSED.to_vec()),
            // BC mode, channel 2 mask, wait at the next instruction.
            (
                0x0F30,
                vec![0x20, 0x02, 0, 0, 0, 0, (next >> 8) as u8, next as u8],
            ),
            (0x0F40, 0x0000_0E00u32.to_be_bytes().to_vec()),
            // Sense, IDA and SLI, one byte, the IDAW at X'E80'.
            (0x0E00, ccw(0x04, 0xE80, 0x24, 1).to_vec()),
            (0x0E80, 0x0200_5800u32.to_be_bytes().to_vec()),
            // The sense byte's place, so that the store shows.
            (0x0200_5800, vec![0xFF]),
            // I/O new PSW: BC mode, disabled, the next instruction.
            (
                0x0078,
                vec![0x00, 0x00, 0, 0, 0, 0, (next >> 8) as u8, next as u8],
            ),
            // Program new PSW: EC mode, DAT off, X'1200'.
            (0x0068, vec![0x00, 0x08, 0, 0, 0, 0, 0x12, 0x00]),
        ],
    );
    p.cr0 = 0x0080_0000;
    p.main_size = ERA_MAIN_SIZE;
    p.io_pages = vec![0x0200_5000];
    p
}

/// The facilities without instructions of their own (D115): in the EC
/// mode with bit 7 of CR0 on, SSK on X'4800' leaves the key of X'4000',
/// and ISK and RRB work on 2K blocks (no storage-key 4K-byte block); READ
/// DIRECT, WRITE DIRECT and X'B220' are operation exceptions (no direct
/// control, no service-call logical processor); then with DAT on and the
/// segment of X'10000' protected (bit 29 of its entry), TPROT gives
/// condition code 0 for X'5000' and 1 for X'15000' (p. 10-53), a store to
/// X'5000' and a fetch from X'15000' are done, and a store to X'15000' is
/// a protection exception.
fn facilities_without_instructions() -> Program {
    let region = |at: u32, next_psw: u16, insn: &[u8]| -> (u64, Vec<u8>) {
        // MVC X'68'(8),next_psw: where the exception goes on.
        let mut code = vec![
            0xD2,
            0x07,
            0x00,
            0x68,
            (next_psw >> 8) as u8,
            next_psw as u8,
        ];
        code.extend_from_slice(insn);
        (u64::from(at), code)
    };
    let keys = vec![
        0x41, 0x10, 0x00, 0x30, // LA    1,X'30'
        0x41, 0x20, 0x00, 0x48, // LA    2,X'48'
        0x89, 0x20, 0x00, 0x08, // SLL   2,8            X'4800'
        0x41, 0x40, 0x00, 0x40, // LA    4,X'40'
        0x89, 0x40, 0x00, 0x08, // SLL   4,8            X'4000'
        0x08, 0x12, //             SSK   1,2
        0x09, 0x34, //             ISK   3,4            X'4000' as it was
        0x09, 0x52, //             ISK   5,2            X'30'
        0xB2, 0x13, 0x40, 0x00, // RRB   0(4)
        0x09, 0x84, //             ISK   8,4            reference bit off
        0xD2, 0x07, 0x00, 0x68, 0x0A, 0x00, // MVC X'68'(8),X'A00'
        0x85, 0x12, 0x20, 0x00, // RDD   X'2000',X'12'  operation
    ];
    let dat = vec![
        0x41, 0xA0, 0x00, 0x05, // LA    10,5
        0x89, 0xA0, 0x00, 0x0C, // SLL   10,12          X'5000'
        0x41, 0xB0, 0x00, 0x15, // LA    11,X'15'
        0x89, 0xB0, 0x00, 0x0C, // SLL   11,12          X'15000'
        0x41, 0x10, 0x00, 0x07, // LA    1,7
        0xE5, 0x01, 0xA0, 0x00, 0x00, 0x00, // TPROT 0(10),0   cc 0
        0x05, 0x60, //             BALR  6,0            its cc
        0xE5, 0x01, 0xB0, 0x00, 0x00, 0x00, // TPROT 0(11),0   cc 1
        0x05, 0x70, //             BALR  7,0            its cc
        0x50, 0x10, 0xA0, 0x00, // ST    1,0(10)
        0x58, 0x20, 0xB0, 0x00, // L     2,0(11)
        0x50, 0x10, 0xB0, 0x00, // ST    1,0(11)        protection
    ];
    // The segment table: segment 0 at its own addresses, segment 1 (X'10000'
    // to X'1FFFF') protected at its own addresses, the others invalid.
    let mut segments = Vec::new();
    for s in 0..16u32 {
        let entry = match s {
            0 => 0xF000_7000,
            1 => 0xF000_7020 | 0x4,
            _ => 0x0000_0001,
        };
        segments.extend_from_slice(&u32::to_be_bytes(entry));
    }
    let pages: Vec<u8> = (0..32u16).flat_map(|p| (p << 4).to_be_bytes()).collect();
    let mut p = Program::new(
        "facilities without instructions",
        vec![
            (0x1000, keys),
            region(0x1100, 0xA08, &[0x84, 0x34, 0x20, 0x00]), // WRD X'2000',X'34'
            region(0x1200, 0xA10, &[0xB2, 0x20, 0x00, 0x12]), // X'B220'
            (
                0x1300,
                vec![
                    0xB7, 0x11, 0x0E, 0x00, // LCTL  1,1,X'E00'
                    0xD2, 0x07, 0x00, 0x68, 0x0E, 0x10, // MVC X'68'(8),X'E10'
                    0x82, 0x00, 0x0E, 0x08, // LPSW  X'E08'   DAT on, X'1400'
                ],
            ),
            (0x1400, dat),
            (0x1500, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0A00, bc_psw(0x1100)),
            (0x0A08, bc_psw(0x1200)),
            (0x0A10, bc_psw(0x1300)),
            // CR1: the segment table at X'6000', 16 entries.
            (0x0E00, 0x0000_6000u32.to_be_bytes().to_vec()),
            // EC mode, DAT on, X'1400'; EC mode, DAT off, X'1500'.
            (0x0E08, vec![0x04, 0x08, 0, 0, 0, 0, 0x14, 0x00]),
            (0x0E10, vec![0x00, 0x08, 0, 0, 0, 0, 0x15, 0x00]),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x2000, vec![0xA5]),
            (0x6000, segments),
            (0x7000, pages),
            (0x15000, 0xCAFE_BABEu32.to_be_bytes().to_vec()),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    );
    // EC mode, where ISK shows the reference and change bits.
    p.start_psw = [0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];
    // CR0: the storage-key-exception control (bit 7), 4K pages and 64K
    // segments.
    p.cr0 = 0x0180_0000;
    p.keys = vec![(0x4000, 0x16), (0x4800, 0x26)];
    p
}

fn programs() -> Vec<Program> {
    vec![
        arithmetic(),
        counting_loop(),
        mixed(),
        fetch_exceptions(),
        ec_mode(),
        early_psw_exception(),
        low_address_protection(),
        key_protection(),
        operation_exception(),
        privileged_operation(),
        decimal_and_long(),
        floating_point(),
        control(),
        translation(),
        facilities_without_instructions(),
        external(true),
        external(false),
        cpu_states(),
        asn(),
        no_channels(),
        per(),
        printer(),
        add_frr(),
        locks(),
        simplified_paths(),
        extended_facility_assist(),
        diagnose_8(),
        ipm_and_dxr(),
        beyond_s370_not_installed(),
    ]
}

/// DIAGNOSE X'0008' without the facility `diag8`: a specification
/// exception on both, the oracle having no DIAG8CMD (DISABLE). Other codes
/// differ (N4).
fn diagnose_8() -> Program {
    Program::new(
        "diagnose 8",
        vec![
            (
                0x1000,
                vec![
                    0x41, 0x20, 0x08, 0x00, // LA   2,X'800'
                    0x41, 0x40, 0x00, 0x04, // LA   4,4
                    0x83, 0x24, 0x00, 0x08, // DIAG 2,4,X'008'
                ],
            ),
            (0x0800, vec![0xC8, 0xC5, 0xD3, 0xD7]),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    )
}

/// ADD FRR (GA22-7079-1, p. 9) twice on an FRR stack laid out as MVS/SP
/// has it, at X'C00' as its normal stack. Only where Ferrite and the
/// oracle agree: flags not zero in R1 bits 24-31, the rest of R1 zero,
/// the entries zero before, the entry length at header +8 32, and
/// MVS/SP's copies of CR3 and CR4 at X'5C4' and X'5C8' (the oracle saves
/// those) equal to CR3 and CR4 (H46, H47, N7).
fn add_frr() -> Program {
    let header: Vec<u8> = [0xCE0u32, 0xEE0, 32, 0xCE0]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let crs = [0x12, 0x34, 0x00, 0x05, 0x56, 0x78, 0x00, 0x06];
    let mut p = Program::new(
        "add frr",
        vec![
            (
                0x1000,
                vec![
                    0xB7, 0x34, 0x06, 0x00, // LCTL 3,4,X'600'
                    0x41, 0x20, 0x0A, 0x00, // LA   2,X'A00'      the FRR
                    0x41, 0x10, 0x00, 0x08, // LA   1,8           FULLXM
                    0xB2, 0x42, 0x00, 0x12, // ADD FRR 1,2
                    0x18, 0x51, //             LR   5,1
                    0x41, 0x10, 0x00, 0x0B, // LA   1,X'0B'
                    0xB2, 0x42, 0x00, 0x12, // ADD FRR 1,2
                    0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
                ],
            ),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
            (0x0380, 0xC00u32.to_be_bytes().to_vec()),
            (0x0BA8, 0x78u32.to_be_bytes().to_vec()),
            (0x05C4, crs.to_vec()),
            (0x0600, crs.to_vec()),
            (0x0C00, header),
        ],
    );
    p.facilities = vec!["mvs-assists", "mvs-assists-3033x"];
    p
}

/// OBTAIN and RELEASE LOCAL LOCK and CMS LOCK (E504-E507; GA22-7079-1,
/// pp. 4-5) in MVS's form, `E50x X'224'(0),X'2F8'(0)`: the ASCB at
/// X'3000' with its local lock at +X'80', PSALCPUA X'40' at X'2F4', the
/// CMS lock at GR11 X'3800', the lock-interface table at X'2800' (its
/// address at X'2FC'), whose routines return through GR12. Each completes
/// once and branches where it cannot: a lock held, the wrong locks held,
/// the word after the lock not zero, the lock held by another CPU, a
/// routine word with bit 0 on.
fn locks() -> Program {
    let assist = |op: u8| [0xE5, op, 0x02, 0x24, 0x02, 0xF8];
    let mut code = vec![
        0x58, 0xB0, 0x0F, 0x80, // L    11,X'F80'       the CMS lock
        0x58, 0xA0, 0x0F, 0x84, // L    10,X'F84'       the ASCB
    ];
    for op in [4, 4, 6, 6, 5, 7, 7] {
        code.extend(assist(op));
    }
    code.extend([0x92, 0x01, 0xA0, 0x87]); // MVI X'87'(10),1  after the lock
    code.extend(assist(5));
    code.extend([0x92, 0x00, 0xA0, 0x87]); // MVI X'87'(10),0
    code.extend([0x92, 0x41, 0xA0, 0x83]); // MVI X'83'(10),X'41' another CPU
    code.extend(assist(5));
    code.extend([0x92, 0x40, 0xA0, 0x83]); // MVI X'83'(10),X'40'
    for op in [5, 5, 6] {
        code.extend(assist(op));
    }
    code.extend([0x92, 0x02, 0x02, 0xFB]); // MVI X'2FB',2      a CMS lock only
    code.extend([0x50, 0xA0, 0xB0, 0x00]); // ST  10,0(11)      held for the ASCB
    code.extend(assist(7));
    code.extend([0x82, 0x00, 0x0F, 0x00]); // LPSW X'F00'
    let table: Vec<u8> = [0x1200u32, 0x1210, 0x1220, 0x8000_1230]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let mut parts = vec![
        (0x1000, code),
        (0x0F00, WAIT_PASSED.to_vec()),
        (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        (0x0224, 0x3000u32.to_be_bytes().to_vec()),
        (
            0x02F4,
            [0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0x28, 0x00].to_vec(),
        ),
        (0x27F0, table),
        (0x0F80, [0, 0, 0x38, 0x00, 0, 0, 0x30, 0x00].to_vec()),
    ];
    for routine in [0x1200, 0x1210, 0x1220, 0x1230] {
        parts.push((routine, vec![0x07, 0xFC])); // BR 12
    }
    let mut p = Program::new("locks", parts);
    p.facilities = vec!["mvs-assists"];
    p
}

/// FIX PAGE and SVC ASSIST (E502, E503) in MVS's forms, where Ferrite and
/// the oracle do the same: SVC ASSIST completes and does nothing else,
/// the oracle on the simplified path of GA22-7079-1, p. 3, Ferrite's
/// complete form because a condition of p. 8 is not met (the SVC old PSW
/// is zero: the CPU was disabled before the SVC); the cases in which the
/// complete form assists are Ferrite's alone (N87). FIX PAGE branches to
/// MVS's routine at MPLPFAL (the MAPL's address at X'A4' with a bit of
/// 0-7 on, the routine's word too), which returns through GR14: the
/// oracle on the simplified path, Ferrite's complete form because it
/// gives up (GA22-7079-1, p. 6): with the MAPL's other fields zero the
/// page at GR1 is common, its PFTE (the first 16 bytes of storage) has a
/// fix count of zero and is not preferred. The cases in which FIX PAGE's
/// complete form assists are Ferrite's alone too (N87).
fn simplified_paths() -> Program {
    let parts = vec![
        (
            0x1000,
            vec![
                0xE5, 0x03, 0x02, 0x24, 0x02, 0x1C, // SVC ASSIST X'224'(0),X'21C'(0)
                0xE5, 0x02, 0x60, 0x70, 0x00, 0xA4, // FIX PAGE X'070'(6),X'0A4'(0)
                0x82, 0x00, 0x0F, 0x00, //             LPSW X'F00'
            ],
        ),
        (0x0F00, WAIT_PASSED.to_vec()),
        (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        (0x00A4, 0xFF00_2000u32.to_be_bytes().to_vec()),
        (0x2034, 0x8000_1200u32.to_be_bytes().to_vec()),
        (0x1200, vec![0x07, 0xFE]), // BR 14
    ];
    let mut p = Program::new("simplified paths", parts);
    p.facilities = vec!["mvs-assists"];
    p
}

/// The virtual-machine extended-facility assist (GA22-7072-0, p. 12;
/// D119), which the oracle has as the manual describes it (a probe,
/// 2026-12-02). In the problem state with CR6 bit 29 one and bit 1 zero,
/// the lock instructions, SVC ASSIST and FIX PAGE as in "locks" and
/// "simplified paths" (FIX PAGE's routine at X'1240'), then TEST
/// PROTECTION, INVALIDATE PAGE TABLE ENTRY and ADD FRR, which are not
/// assisted; after an SVC all twelve with bit 1 one, after another with
/// bit 29 zero. The TRACE instructions run only where they are a
/// privileged-operation exception: executed, the oracle's do nothing
/// (H48). The program-check handler at X'D40' counts in GR9 (27) and
/// returns; the SVC handler at X'D00' loads CR6 from the list at X'E00'
/// and ends the program at the third SVC.
fn extended_facility_assist() -> Program {
    let assist = |op: u8| [0xE5, op, 0x02, 0x24, 0x02, 0xF8];
    let mut code = vec![
        0x58, 0xB0, 0x0F, 0x80, // L    11,X'F80'       the CMS lock
        0x58, 0xA0, 0x0F, 0x84, // L    10,X'F84'       the ASCB
    ];
    for op in [4, 4, 6, 6, 5, 7, 7] {
        code.extend(assist(op));
    }
    code.extend([0x92, 0x01, 0xA0, 0x87]); // MVI X'87'(10),1  after the lock
    code.extend(assist(5));
    code.extend([0x92, 0x00, 0xA0, 0x87]); // MVI X'87'(10),0
    code.extend([0x92, 0x41, 0xA0, 0x83]); // MVI X'83'(10),X'41' another CPU
    code.extend(assist(5));
    code.extend([0x92, 0x40, 0xA0, 0x83]); // MVI X'83'(10),X'40'
    for op in [5, 5, 6] {
        code.extend(assist(op));
    }
    code.extend([0x92, 0x02, 0x02, 0xFB]); // MVI X'2FB',2      a CMS lock only
    code.extend([0x50, 0xA0, 0xB0, 0x00]); // ST  10,0(11)      held for the ASCB
    code.extend(assist(7));
    code.extend([
        0xE5, 0x03, 0x02, 0x24, 0x02, 0x1C, // SVC ASSIST X'224'(0),X'21C'(0)
        0xE5, 0x02, 0x60, 0x70, 0x00, 0xA4, // FIX PAGE X'070'(6),X'0A4'(0)
        0xE5, 0x01, 0x04, 0x00, 0x05, 0x00, // TPROT X'400',X'500'
        0xB2, 0x21, 0x00, 0x12, //             IPTE 1,2
        0xB2, 0x42, 0x00, 0x12, //             ADD FRR 1,2
    ]);
    for _ in 0..2 {
        code.extend([0x0A, 0x00]); // SVC 0            the next CR6
        for op in 2..=0x0D {
            code.extend(assist(op));
        }
    }
    code.extend([0x0A, 0x00]); // SVC 0            the end
    let table: Vec<u8> = [0x1200u32, 0x1210, 0x1220, 0x8000_1230]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let cr6: Vec<u8> = [0x0000_0004u32, 0x4000_0004, 0, 0]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let mut parts = vec![
        (
            0x1000,
            vec![
                0x41, 0x70, 0x0E, 0x00, // LA   7,X'E00'      the list of CR6
                0x41, 0x50, 0x00, 0x03, // LA   5,3           three SVCs
                0xB7, 0x66, 0x70, 0x00, // LCTL 6,6,0(7)
                0x41, 0x77, 0x00, 0x04, // LA   7,4(7)
                0x82, 0x00, 0x0F, 0x08, // LPSW X'F08'        the problem state
            ],
        ),
        (0x0F00, WAIT_PASSED.to_vec()),
        // EC mode, problem state, key 0, at X'1400'.
        (0x0F08, vec![0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x14, 0x00]),
        (0x1400, code),
        // The SVC and program new PSWs: EC mode, supervisor state.
        (0x0060, vec![0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x0D, 0x00]),
        (0x0068, vec![0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x0D, 0x40]),
        (
            0x0D00,
            vec![
                0xB7, 0x66, 0x70, 0x00, // LCTL 6,6,0(7)
                0x41, 0x77, 0x00, 0x04, // LA   7,4(7)
                0x46, 0x50, 0x0D, 0x10, // BCT  5,X'D10'
                0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'        passed
                0x82, 0x00, 0x00, 0x20, // LPSW X'20'         back after the SVC
            ],
        ),
        (
            0x0D40,
            vec![
                0x41, 0x99, 0x00, 0x01, // LA   9,1(9)
                0x82, 0x00, 0x00, 0x28, // LPSW X'28'         after the instruction
            ],
        ),
        (0x0E00, cr6),
        (0x0224, 0x3000u32.to_be_bytes().to_vec()),
        (
            0x02F4,
            [0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0x28, 0x00].to_vec(),
        ),
        (0x27F0, table),
        (0x0F80, [0, 0, 0x38, 0x00, 0, 0, 0x30, 0x00].to_vec()),
        (0x00A4, 0xFF00_2000u32.to_be_bytes().to_vec()),
        (0x2034, 0x8000_1240u32.to_be_bytes().to_vec()),
        (0x1240, vec![0x07, 0xFE]), // BR 14
    ];
    for routine in [0x1200, 0x1210, 0x1220, 0x1230] {
        parts.push((routine, vec![0x07, 0xFC])); // BR 12
    }
    let mut p = Program::new("extended facility assist", parts);
    p.facilities = vec!["mvs-assists", "mvs-assists-3033x"];
    p
}

/// The VM assist (GA22-7074-0) for the oracle with ECPS:VM on
/// (`tools/oracle/oracle-ecpsvm.cnf`), where it agrees: CR6 with the
/// assist on and MICBLOK at X'E00' (MICRSEG X'4000', MICCREG X'3100',
/// MICVPSW X'3200', MICACF X'FE000000' as VM/370's CP sets it, without
/// which the oracle passes LPSW, STNSM and STOSM on); in the EC mode and
/// the problem state, the virtual machine in its supervisor state, in the
/// EC mode (`ec`) or the BC mode: SSM, STNSM, STOSM and LPSW assisted, an
/// SSM enabling while an interruption is pending passed on to CP's
/// program handler, which returns; SVC 76 passed on, into a wait. The
/// oracle takes neither IPK, ISK, LRA, RRB, SPKA, SSK and STCTL nor the
/// SVC as the manual has them (N11); VMPSW bytes 2-7 are not compared
/// (N10).
fn vm_assist(ec: bool) -> Program {
    let mode = if ec { 0x08 } else { 0x00 };
    let lpsw = if ec {
        vec![0x03, 0x08, 0x10, 0x00, 0, 0x00, 0x13, 0x00]
    } else {
        vec![0xF3, 0x00, 0x00, 0x00, 0x10, 0x00, 0x13, 0x00]
    };
    let parts = vec![
        (
            0x1000,
            vec![
                0xB7, 0x66, 0x0F, 0x00, // LCTL 6,6,X'F00'
                0x82, 0x00, 0x0F, 0x08, // LPSW X'F08'
            ],
        ),
        (0x0F00, 0x8000_0E00u32.to_be_bytes().to_vec()),
        (0x0F08, vec![0x00, 0x09, 0x00, 0x00, 0, 0x00, 0x12, 0x00]),
        (
            0x1200,
            vec![
                0x80, 0x00, 0x08, 0x00, // SSM   X'800'
                0xAC, 0xFE, 0x08, 0x01, // STNSM X'801',X'FE'
                0xAD, 0x01, 0x08, 0x02, // STOSM X'802',X'01'
                0x82, 0x00, 0x08, 0x10, // LPSW  X'810'
            ],
        ),
        (
            0x1300,
            vec![
                0x80, 0x00, 0x08, 0x03, // SSM   X'803'
                0x92, 0x80, 0x0E, 0x08, // MVI   X'E08',X'80'   MICPEND
                0x80, 0x00, 0x08, 0x04, // SSM   X'804'         passed on
                0x0A, 0x4C, //             SVC   76             passed on
            ],
        ),
        (0x0800, vec![0x03, 0x00, 0x00, 0x02, 0x03]),
        (0x0810, lpsw),
        // CP's program new PSW: the problem state again, after the SSM.
        (0x0068, vec![0x00, 0x09, 0x00, 0x00, 0, 0x00, 0x13, 0x0C]),
        (0x0060, WAIT_PASSED.to_vec()),
        (
            0x0E00,
            [0x4000u32, 0x3100, 0x3200, 0, 0, 0xFE00_0000]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect(),
        ),
        (0x3100, 0x0080_0000u32.to_be_bytes().to_vec()),
        (
            0x3200,
            vec![if ec { 0x00 } else { 0xF0 }, mode, 0, 0, 0, 0, 0, 0],
        ),
        (0x4000, 0xF000_4100u32.to_be_bytes().to_vec()),
        (0x4100, vec![0x00, 0x80]),
    ];
    let mut p = Program::new(if ec { "vm assist ec" } else { "vm assist bc" }, parts);
    p.facilities = vec!["vm-assist"];
    // VMPSW bytes 2-7 after the assist stored it (GA22-7074-0, p. 6):
    // Ferrite leaves them, the oracle stores the real PSW's (N10).
    p.unpredictable = vec![(0x3202, 6)];
    p
}

// ---------------------------------------------------------------------
// Instructions beyond S/370
// ---------------------------------------------------------------------

/// Code at an address, with the relative offsets of branches worked out.
struct Code {
    origin: u32,
    bytes: Vec<u8>,
}

impl Code {
    fn at(origin: u32) -> Self {
        Self {
            origin,
            bytes: Vec::new(),
        }
    }

    /// The address of the next instruction.
    fn here(&self) -> u32 {
        self.origin + self.bytes.len() as u32
    }

    fn put(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// An instruction of X'A7': R1 or the mask, the extension, I2.
    fn ri(&mut self, r1: u8, extension: u8, i2: i16) {
        let i = i2.to_be_bytes();
        self.put(&[0xA7, r1 << 4 | extension, i[0], i[1]]);
    }

    /// An instruction of X'A7' that branches to `target`.
    fn ri_to(&mut self, r1: u8, extension: u8, target: u32) {
        let i2 = (i64::from(target) - i64::from(self.here())) / 2;
        self.ri(r1, extension, i2 as i16);
    }

    /// BRXH (X'84') or BRXLE (X'85') to `target`.
    fn rsi_to(&mut self, op: u8, r1: u8, r3: u8, target: u32) {
        let i2 = ((i64::from(target) - i64::from(self.here())) / 2) as i16;
        let i = i2.to_be_bytes();
        self.put(&[op, r1 << 4 | r3, i[0], i[1]]);
    }

    /// MVC X'68'(8),`psw`: the program new PSW for the next exception.
    fn program_new_psw(&mut self, psw: u32) {
        self.put(&[0xD2, 0x07, 0x00, 0x68, (psw >> 8) as u8, psw as u8]);
    }

    /// BC `mask`,`target`, with general register 15 as the base, which
    /// has X'1000'.
    fn bc_to(&mut self, mask: u8, target: u32) {
        let d = target - 0x1000;
        self.put(&[0x47, mask << 4, 0xF0 | (d >> 8) as u8, d as u8]);
    }

    /// An instruction of four bytes, and BC 1 back to it: again while it
    /// ends with condition code 3.
    fn until_done(&mut self, insn: [u8; 4]) {
        let again = self.here();
        self.put(&insn);
        self.bc_to(1, again);
    }

    fn part(self) -> (u64, Vec<u8>) {
        (u64::from(self.origin), self.bytes)
    }
}

/// A BC-mode PSW, disabled, at `address`.
fn bc_psw(address: u32) -> Vec<u8> {
    let a = address.to_be_bytes();
    vec![0, 0, 0, 0, 0, a[1], a[2], a[3]]
}

/// Fifteen instructions beyond S/370: the thirteen of the
/// immediate-and-relative-instruction facility with their condition codes,
/// loops by BRCT, BRXLE and BRXH, a subroutine by BRAS, relative branches
/// by EXECUTE (counted from the target), MS on no boundary, IPM, DXR, and
/// their exceptions one after another: fixed-point overflow of AHI,
/// floating-point divide, specification, exponent overflow and underflow
/// of DXR, and an extension of X'A7' that is not assigned.
fn beyond_s370() -> Program {
    let (ld, dxr) = (
        |r: u8, at: u16| [0x68, r << 4, (at >> 8) as u8, at as u8],
        |r1: u8, r2: u8| [0xB2, 0x2D, 0x00, r1 << 4 | r2],
    );
    let mut c = Code::at(0x1000);
    c.ri(12, 0x8, 0x1000); //            LHI  12,X'1000'    the base
    c.ri(1, 0x8, 0x1234); //             LHI  1,X'1234'
    c.ri(2, 0x8, -1); //                 LHI  2,-1
    c.ri(1, 0xA, -0x1234); //            AHI  1,-X'1234'    0, cc 0
    c.ri(1, 0xA, -1); //                 AHI  1,-1          cc 1
    c.ri(1, 0xA, 2); //                  AHI  1,2           1, cc 2
    c.ri(1, 0xE, 1); //                  CHI  1,1           cc 0
    c.ri(1, 0xE, 2); //                  CHI  1,2           cc 1
    c.ri(2, 0xE, -2); //                 CHI  2,-2          cc 2
    c.ri(1, 0xC, 300); //                MHI  1,300
    c.ri(1, 0xC, -300); //               MHI  1,-300        X'FFFEA070'
    c.ri(1, 0x0, -1); //                 TMH  1,X'FFFF'     cc 2
    c.ri(1, 0x1, -0x7FFF); //            TML  1,X'8001'     cc 2
    c.ri(2, 0x1, 0x00FF); //             TML  2,X'00FF'     cc 3
    c.ri(2, 0x0, 0); //                  TMH  2,0           cc 0
    c.ri(1, 0x1, 0x0F0F); //             TML  1,X'0F0F'     cc 0
    c.ri(1, 0x1, 0x4070); //             TML  1,X'4070'     cc 1
    // A loop by BRCT: three times round.
    c.ri(3, 0x8, 3); //                  LHI  3,3
    c.ri(4, 0x8, 0); //                  LHI  4,0
    let l1 = c.here();
    c.ri(4, 0xA, 5); //                  AHI  4,5
    c.ri_to(3, 0x6, l1); //              BRCT 3,L1          R4 = 15
    // BRXLE with the increment in R6 and the compare value in R7.
    c.ri(5, 0x8, 0); //                  LHI  5,0
    c.ri(6, 0x8, 2); //                  LHI  6,2
    c.ri(7, 0x8, 10); //                 LHI  7,10
    c.ri(8, 0x8, 0); //                  LHI  8,0
    let l2 = c.here();
    c.ri(8, 0xA, 1); //                  AHI  8,1
    c.rsi_to(0x85, 5, 6, l2); //         BRXLE 5,6,L2       R8 = 6, R5 = 12
    // BRXH downwards.
    c.ri(6, 0x8, -4); //                 LHI  6,-4
    c.ri(7, 0x8, 0); //                  LHI  7,0
    c.ri(9, 0x8, 0); //                  LHI  9,0
    let l3 = c.here();
    c.ri(9, 0xA, 1); //                  AHI  9,1
    c.rsi_to(0x84, 5, 6, l3); //         BRXH 5,6,L3        R9 = 3, R5 = 0
    // R3 odd: R7 is the increment and the compare value; to itself.
    c.ri(7, 0x8, 1); //                  LHI  7,1
    c.ri(5, 0x8, -2); //                 LHI  5,-2
    let l4 = c.here();
    c.rsi_to(0x85, 5, 7, l4); //         BRXLE 5,7,*        R5 = 2
    // A subroutine by BRAS.
    let bras = c.here();
    c.ri_to(14, 0x5, bras + 8); //       BRAS 14,SUB
    c.ri_to(15, 0x4, bras + 14); //      BRC  15,OVER
    c.put(&[0xB2, 0x22, 0x00, 0xA0]); // SUB  IPM  10
    c.put(&[0x07, 0xFE]); //             BCR  15,14
    let over = c.here();
    assert_eq!(over, bras + 14);
    c.ri_to(0, 0x4, over); //            OVER BRC  0,*       never
    c.ri(1, 0xE, 0); //                  CHI  1,0           cc 1
    let skip = c.here() + 6;
    c.ri_to(4, 0x4, skip); //            BRC  4,*+6         taken
    c.put(&[0x00, 0x00]); //             DC   X'0000'
    c.ri_to(11, 0x4, l1); //             BRC  11,L1         not taken
    // MULTIPLY SINGLE: a word on no boundary.
    c.ri(1, 0x8, 7); //                  LHI  1,7
    c.put(&[0x71, 0x10, 0x0D, 0x05]); // MS   1,X'D05'      X'00070015'
    c.ri(2, 0x8, -3); //                 LHI  2,-3
    c.put(&[0xB2, 0x52, 0x00, 0x12]); // MSR  1,2           X'FFEAFFC1'
    // IPM after SPM: condition code 2, program mask 7.
    c.put(&[0x58, 0x30, 0x0D, 0x10]); // L    3,X'D10'      X'27000000'
    c.put(&[0x04, 0x30]); //             SPM  3
    c.put(&[0xB2, 0x22, 0x00, 0xA0]); // IPM  10
    c.put(&[0x58, 0x30, 0x0D, 0x14]); // L    3,X'D14'      X'10000000'
    c.put(&[0x04, 0x30]); //             SPM  3             no mask
    // EXECUTE: an immediate; a relative branch, counted from the target,
    // its mask from R5; BRAS, whose link is the address after EXECUTE.
    c.ri(1, 0x8, 1); //                  LHI  1,1
    c.put(&[0x44, 0x00, 0x0D, 0x40]); // EX   0,X'D40'      AHI 1,1
    c.ri(5, 0x8, 0xF0); //               LHI  5,X'F0'
    c.put(&[0x44, 0x50, 0x0D, 0x50]); // EX   5,X'D50'      BRC 15,*+16
    let back = c.here();
    c.put(&[0x44, 0x00, 0x0D, 0x70]); // EX   0,X'D70'      BRAS 14,*+8
    // DXR: 1/3, that by 3 again, and an underflow without its mask.
    c.put(&ld(0, 0xD80)); //             LD   0,X'D80'      1
    c.put(&ld(2, 0xD88));
    c.put(&ld(4, 0xD90)); //             LD   4,X'D90'      3
    c.put(&ld(6, 0xD98));
    c.put(&dxr(0, 4)); //                DXR  0,4
    c.put(&dxr(0, 4)); //                DXR  0,4
    c.put(&dxr(4, 0)); //                DXR  4,0           27
    c.put(&ld(0, 0xDA0)); //             LD   0,X'DA0'      small
    c.put(&ld(4, 0xDB0)); //             LD   4,X'DB0'      large
    c.put(&dxr(0, 4)); //                DXR  0,4           true zero
    // The exceptions, each with the program new PSW of the next part.
    c.program_new_psw(0xE00);
    c.put(&[0x58, 0x10, 0x0D, 0x18]); // L    1,X'D18'      X'7FFFFFFF'
    c.put(&[0x58, 0x30, 0x0D, 0x1C]); // L    3,X'D1C'      X'08000000'
    c.put(&[0x04, 0x30]); //             SPM  3             fixed-point overflow
    c.ri(1, 0xA, 1); //                  AHI  1,1           overflow
    let mut b = Code::at(0x1400);
    b.program_new_psw(0xE08);
    b.put(&ld(0, 0xD80));
    b.put(&ld(4, 0xDC0)); //             LD   4,X'DC0'      zero fraction
    b.put(&ld(6, 0xDC0));
    b.put(&dxr(0, 4)); //                DXR  0,4           divide
    let mut d = Code::at(0x1500);
    d.program_new_psw(0xE10);
    d.put(&dxr(2, 4)); //                DXR  2,4           specification
    let mut e = Code::at(0x1600);
    e.program_new_psw(0xE18);
    e.put(&ld(0, 0xDB0)); //             large
    e.put(&ld(4, 0xDA0)); //             small
    e.put(&ld(6, 0xDA8));
    e.put(&dxr(0, 4)); //                DXR  0,4           exponent overflow
    let mut f = Code::at(0x1700);
    f.program_new_psw(0xE20);
    f.put(&[0x58, 0x30, 0x0D, 0x20]); // L    3,X'D20'      X'02000000'
    f.put(&[0x04, 0x30]); //             SPM  3             exponent underflow
    f.put(&ld(0, 0xDA0)); //             small
    f.put(&ld(2, 0xDA8));
    f.put(&ld(4, 0xDB0)); //             large
    f.put(&ld(6, 0xDB8));
    f.put(&dxr(0, 4)); //                DXR  0,4           exponent underflow
    let mut g = Code::at(0x1800);
    g.program_new_psw(0xE28);
    g.put(&[0xA7, 0x12, 0x00, 0x01]); // DC   X'A7120001'   not assigned
    let mut target = Code::at(0xD50);
    target.ri(0, 0x4, 8); //             BRC  0,*+16
    let mut branch_back = Code::at(0xD60);
    let back = back - 0x1000;
    branch_back.put(&[0x47, 0xF0, 0xC0 | (back >> 8) as u8, back as u8]); // B BACK(12)
    let mut p = Program::new(
        "beyond s370",
        vec![
            c.part(),
            b.part(),
            d.part(),
            e.part(),
            f.part(),
            g.part(),
            (0x1900, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D05, vec![0x00, 0x01, 0x00, 0x03]),
            (
                0x0D10,
                [
                    0x2700_0000u32,
                    0x1000_0000,
                    0x7FFF_FFFF,
                    0x0800_0000,
                    0x0200_0000,
                ]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect(),
            ),
            (0x0D40, vec![0xA7, 0x1A, 0x00, 0x01]), // AHI 1,1
            target.part(),
            branch_back.part(),
            (0x0D70, vec![0xA7, 0xE5, 0x00, 0x04]), // BRAS 14,*+8
            (0x0D78, vec![0x07, 0xFE]),             // BCR 15,14
            (
                0x0D80,
                [
                    0x4110_0000_0000_0000u64, // 1
                    0x3300_0000_0000_0001,
                    0x4130_0000_0000_0000, // 3
                    0x3300_0000_0000_0000,
                    0x0110_0000_0000_0000, // small
                    0x0000_0000_0000_0000,
                    0x7F20_0000_0000_0000, // large
                    0x7100_0000_0000_0000,
                    0x4500_0000_0000_0000, // a zero fraction
                ]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect(),
            ),
            (0x0E00, bc_psw(0x1400)),
            (0x0E08, bc_psw(0x1500)),
            (0x0E10, bc_psw(0x1600)),
            (0x0E18, bc_psw(0x1700)),
            (0x0E20, bc_psw(0x1800)),
            (0x0E28, bc_psw(0x1900)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["immediate-and-relative", "hercules-ipm-dxr"];
    p
}

/// The mode instructions on a machine with one addressing mode: TAM
/// finds the 24-bit mode, also after SAM31, which changes nothing (an
/// address and BALR's link show it); BSM puts the mode's bit into R1
/// and branches to bits 8-31 of R2 whatever its bit 0; BASSM stores the
/// link as BAS does, also without a branch and with one register for
/// both; both by EXECUTE, whose R1 can make TAM of X'0100'; X'010F' and
/// X'010E' (SAM64) are no instructions; and a branch to an odd address,
/// a specification exception at the fetch there. (An exception of a
/// target of two bytes under EXECUTE is left to the fuzz test, which
/// knows the oracle's instruction-length code there, H2.)
fn mode_instructions() -> Program {
    let mut a = Code::at(0x1000);
    a.put(&[0x01, 0x0B]); //             TAM                cc 0
    a.put(&[0x01, 0x0D]); //             SAM31
    a.put(&[0x01, 0x0B]); //             TAM                cc 0
    a.put(&[0x58, 0x20, 0x0D, 0x10]); // L    2,X'D10'      X'7FFFFFFF'
    a.put(&[0x41, 0x10, 0x20, 0x00]); // LA   1,0(,2)       X'00FFFFFF'
    a.put(&[0x05, 0x30]); //             BALR 3,0           the S/370 link
    a.put(&[0x01, 0x0C]); //             SAM24
    a.put(&[0x58, 0x60, 0x0D, 0x14]); // L    6,X'D14'      X'FFFFFFFF'
    a.put(&[0x0B, 0x60]); //             BSM  6,0           bit 0 off
    a.put(&[0x0B, 0x00]); //             BSM  0,0           nothing
    a.put(&[0x58, 0xE0, 0x0D, 0x18]); // L    14,X'D18'     X'80001200'
    a.put(&[0x0B, 0x0E]); //             BSM  0,14          to X'1200'
    let mut b = Code::at(0x1200);
    b.put(&[0x58, 0xF0, 0x0D, 0x1C]); // L    15,X'D1C'     X'FF001300'
    b.put(&[0x0C, 0xEF]); //             BASSM 14,15        link X'1206', to X'1300'
    b.put(&[0x0C, 0xA0]); //             BASSM 10,0         link X'1208', no branch
    b.put(&[0x58, 0xE0, 0x0D, 0x20]); // L    14,X'D20'     X'80001400'
    b.put(&[0x0C, 0xEE]); //             BASSM 14,14        link, to X'1400'
    let mut e = Code::at(0x1400);
    e.put(&[0x44, 0x00, 0x0D, 0x40]); // EX   0,X'D40'      TAM
    e.put(&[0x58, 0xF0, 0x0D, 0x24]); // L    15,X'D24'     X'00001500'
    e.put(&[0x44, 0x00, 0x0D, 0x42]); // EX   0,X'D42'      BASSM 14,15: link X'140C'
    let mut f = Code::at(0x1500);
    f.put(&[0x41, 0x10, 0x00, 0x0B]); // LA   1,X'0B'
    f.put(&[0x44, 0x10, 0x0D, 0x44]); // EX   1,X'D44'      X'0100' with X'0B': TAM
    f.program_new_psw(0xE00);
    f.put(&[0x41, 0x10, 0x00, 0x04]); // LA   1,4
    f.put(&[0x01, 0x0F]); //             DC   X'010F'       no instruction
    let mut g = Code::at(0x1600);
    g.program_new_psw(0xE08);
    g.put(&[0x01, 0x0E]); //             DC   X'010E'       SAM64: no instruction
    let mut h = Code::at(0x1700);
    h.program_new_psw(0xE10);
    h.put(&[0x58, 0xE0, 0x0D, 0x28]); // L    14,X'D28'     X'00001801'
    h.put(&[0x0B, 0x0E]); //             BSM  0,14          to an odd address
    let mut p = Program::new(
        "mode instructions",
        vec![
            a.part(),
            b.part(),
            (0x1300, vec![0x0B, 0xEE]), // BSM 14,14: back to the link
            e.part(),
            f.part(),
            g.part(),
            h.part(),
            (0x1900, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (
                0x0D10,
                [
                    0x7FFF_FFFFu32,
                    0xFFFF_FFFF,
                    0x8000_1200,
                    0xFF00_1300,
                    0x8000_1400,
                    0x0000_1500,
                    0x0000_1801,
                ]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect(),
            ),
            (0x0D40, vec![0x01, 0x0B, 0x0C, 0xEF, 0x01, 0x00]),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1900)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["n3-instructions", "hercules-bsm-bassm"];
    p
}

/// The eighteen N3 instructions as a program uses them: LARL for a base,
/// LRV, LRVR and LRVH, STRV and STRVH, an addition and a subtraction of
/// 64 bits by ALC and SLB after AL and SL and by ALCR and SLBR after ALR
/// and SLR, MLR and ML with DL and DLR back, RLL by a number and by an
/// address, EPSW without a second operand, LRV with a negative
/// displacement of 20 bits, a subroutine by BRASL, a loop by BRCL, LARL
/// and BRCL by EXECUTE (counted from the target), and three exceptions:
/// fixed-point divide of DLR, specification for ML's odd register, and
/// addressing where a displacement of 20 bits leads below zero.
fn n3_instructions() -> Program {
    let mut a = Code::at(0x1000);
    a.put(&[0xC0, 0xC0, 0x00, 0x00, 0x04, 0x00]); // LARL 12,X'1800'
    a.put(&[0xE3, 0x10, 0xC0, 0x00, 0x00, 0x1E]); // LRV  1,0(,12)       X'44332211'
    a.put(&[0xB9, 0x1F, 0x00, 0x21]); //             LRVR 2,1            X'11223344'
    a.put(&[0xE3, 0x30, 0xC0, 0x04, 0x00, 0x1F]); // LRVH 3,4(,12)       X'6655'
    a.put(&[0xE3, 0x20, 0xC0, 0x20, 0x00, 0x3E]); // STRV 2,X'20'(,12)
    a.put(&[0xE3, 0x30, 0xC0, 0x24, 0x00, 0x3F]); // STRVH 3,X'24'(,12)
    a.put(&[0x98, 0x45, 0xC0, 0x08]); //             LM   4,5,8(12)      1, X'FFFFFFFF'
    a.put(&[0x5E, 0x50, 0xC0, 0x14]); //             AL   5,X'14'(,12)   + 1: a carry
    a.put(&[0xE3, 0x40, 0xC0, 0x10, 0x00, 0x98]); // ALC  4,X'10'(,12)   + 0 + carry: 2
    a.put(&[0x98, 0x67, 0xC0, 0x18]); //             LM   6,7,X'18'(12)  1, 0
    a.put(&[0x5F, 0x70, 0xC0, 0x14]); //             SL   7,X'14'(,12)   - 1: a borrow
    a.put(&[0xE3, 0x60, 0xC0, 0x10, 0x00, 0x99]); // SLB  6,X'10'(,12)   - 0 - borrow: 0
    a.put(&[0x1E, 0x55]); //                         ALR  5,5
    a.put(&[0xB9, 0x98, 0x00, 0x44]); //             ALCR 4,4            4
    a.put(&[0x1F, 0x77]); //                         SLR  7,7            0, no borrow
    a.put(&[0xB9, 0x99, 0x00, 0x67]); //             SLBR 6,7            0
    a.put(&[0x58, 0x90, 0xC0, 0x00]); //             L    9,0(,12)
    a.put(&[0xB9, 0x96, 0x00, 0x82]); //             MLR  8,2            the square
    a.put(&[0xE3, 0x80, 0xC0, 0x00, 0x00, 0x97]); // DL   8,0(,12)       back
    a.put(&[0xE3, 0x80, 0xC0, 0x28, 0x00, 0x96]); // ML   8,X'28'(,12)   by X'FFFFFFFF'
    a.put(&[0xB9, 0x97, 0x00, 0x82]); //             DLR  8,2            X'FFFFFFFF'
    a.put(&[0xEB, 0x12, 0x00, 0x08, 0x00, 0x1D]); // RLL  1,2,8          X'22334411'
    a.put(&[0xEB, 0x11, 0xC0, 0x1F, 0x00, 0x1D]); // RLL  1,1,X'1F'(12)  by 31
    a.put(&[0xB9, 0x8D, 0x00, 0xA0]); //             EPSW 10,0
    a.put(&[0x41, 0xB0, 0xC1, 0x00]); //             LA   11,X'100'(,12) X'1900'
    a.put(&[0xE3, 0x60, 0xBF, 0x00, 0xFF, 0x1E]); // LRV  6,-X'100'(,11) from X'1800'
    assert_eq!(a.here(), 0x107C);
    a.put(&[0xC0, 0xE5, 0x00, 0x00, 0x00, 0xC2]); // BRASL 14,X'1200'
    a.put(&[0x41, 0x30, 0x00, 0x03]); //             LA   3,3
    a.put(&[0x5B, 0x30, 0xC0, 0x14]); //             S    3,X'14'(,12)   at X'1086'
    a.put(&[0xC0, 0x24, 0xFF, 0xFF, 0xFF, 0xFE]); // BRCL 2,X'1086'      while positive
    assert_eq!(a.here(), 0x1090);
    a.put(&[0xC0, 0xF4, 0x00, 0x00, 0x00, 0x38]); // BRCL 15,X'1100'
    let mut b = Code::at(0x1100);
    b.put(&[0x44, 0x00, 0xC0, 0x30]); //             EX   0,X'30'(,12)   LARL 1,X'1850'
    b.put(&[0x44, 0x00, 0xC0, 0x36]); //             EX   0,X'36'(,12)   BRCL 15,X'1300'
    let mut c = Code::at(0x1300);
    c.program_new_psw(0xE00);
    c.put(&[0x1F, 0x88]); //                         SLR  8,8
    c.put(&[0x41, 0x90, 0x00, 0x05]); //             LA   9,5
    c.put(&[0xB9, 0x97, 0x00, 0x87]); //             DLR  8,7            by zero
    let mut d = Code::at(0x1400);
    d.program_new_psw(0xE08);
    d.put(&[0xE3, 0x30, 0xC0, 0x00, 0x00, 0x96]); // ML   3,0(,12)       an odd register
    let mut e = Code::at(0x1500);
    e.program_new_psw(0xE10);
    e.put(&[0xE3, 0x10, 0xC0, 0x00, 0x80, 0x1E]); // LRV  1,-X'80000'(,12)
    let mut data = Vec::new();
    for word in [
        0x1122_3344u32,
        0x5566_7788,
        0x0000_0001,
        0xFFFF_FFFF,
        0x0000_0000,
        0x0000_0001,
        0x0000_0001,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0xFFFF_FFFF,
        0x0000_0000,
    ] {
        data.extend_from_slice(&word.to_be_bytes());
    }
    // At X'1830' LARL 1,*+X'20', at X'1836' BRCL 15,X'1300'.
    data.extend_from_slice(&[0xC0, 0x10, 0x00, 0x00, 0x00, 0x10]);
    data.extend_from_slice(&[0xC0, 0xF4, 0xFF, 0xFF, 0xFD, 0x65]);
    let mut p = Program::new(
        "n3 instructions",
        vec![
            a.part(),
            b.part(),
            // LRVR 5,2 and back.
            (0x1200, vec![0xB9, 0x1F, 0x00, 0x52, 0x07, 0xFE]),
            c.part(),
            d.part(),
            e.part(),
            (0x1600, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x1800, data),
            (0x0E00, bc_psw(0x1400)),
            (0x0E08, bc_psw(0x1500)),
            (0x0E10, bc_psw(0x1600)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["n3-instructions", "long-displacement"];
    p
}

/// The text that [`etf2_instructions`] translates: 64 bytes of ASCII.
const ETF2_TEXT: &[u8; 64] = b"The quick brown fox jumps over the lazy dog. 0123456789 ABCDEF!!";

/// Extended-translation facility 2 as a program uses it, each
/// instruction again while it ends with condition code 3: TROO over a
/// multiple of 4K bytes and to its test character, TROT to Unicode and
/// TRTO back, TRTO with z/Architecture's C bit, TRTT over a multiple of
/// 4K bytes, MVCLU with a padding character from a displacement of 20
/// bits, CLCLU that finds the result equal and unequal at the padding,
/// PKA, UNPKA, UNPKU and PKU there and back with TP, the three signs of
/// an unpacked number, PKA and TROO by EXECUTE, and four exceptions:
/// specification for an odd length of TRTT, a length of 33 bytes of PKA
/// and an odd length of MVCLU, and addressing where TROO leaves
/// storage.
fn etf2_instructions() -> Program {
    const CONSTANTS: [u32; 17] = [
        0x0000_1000, //  0 the base of the branches
        0xAB00_5FF0, //  1 TROO's first operand, with ones in bits 0-7
        0x0000_0040, //  2 the text's length
        0x0000_3000, //  3 the text
        0x0000_2000, //  4 TROO's table
        0x0000_2107, //  5 TROT's table, with ones in bits 29-31
        0x0000_7000, //  6 the text in Unicode
        0x0000_8000, //  7 the text again
        0x0001_0000, //  8 TRTO's table
        0x0002_0000, //  9 TRTT's table
        0x0000_8FF8, // 10 TRTT's first operand
        0x0000_0080, // 11 the Unicode text's length
        0x0000_A004, // 12 MVCLU's first operand
        0x0000_1234, // 13 its length
        0x0000_B800, // 14 the area of the decimal numbers
        0x000F_FFC0, // 15 64 bytes before the end of storage
        0x0000_0041, // 16 an odd length
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // An instruction of six bytes, and BC 1 back to it.
    let until_done = |c: &mut Code, insn: [u8; 6]| {
        let again = c.here();
        c.put(&insn);
        c.bc_to(1, again);
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 15, 0);
    // TROO: the text complemented, over X'6000'; X'FF' is no function
    // character of it.
    a.put(&[0x41, 0x00, 0x00, 0xFF]); //       LA 0,X'FF'
    l(&mut a, 1, 4);
    l(&mut a, 2, 1);
    l(&mut a, 3, 2);
    l(&mut a, 4, 3);
    a.until_done([0xB9, 0x93, 0x00, 0x24]); // TROO 2,4
    // To the test character, the complement of "q".
    a.put(&[0x41, 0x00, 0x00, 0x8E]); //       LA 0,X'8E'
    l(&mut a, 2, 1);
    l(&mut a, 3, 2);
    l(&mut a, 4, 3);
    a.until_done([0xB9, 0x93, 0x00, 0x24]); // TROO 2,4
    // TROT: the text to Unicode.
    a.put(&[0x1B, 0x00]); //                   SR 0,0
    l(&mut a, 1, 5);
    l(&mut a, 6, 6);
    l(&mut a, 7, 2);
    l(&mut a, 8, 3);
    a.until_done([0xB9, 0x92, 0x00, 0x68]); // TROT 6,8
    // TRTO: back to bytes, which are the text.
    l(&mut a, 1, 8);
    l(&mut a, 6, 7);
    l(&mut a, 7, 11);
    l(&mut a, 8, 6);
    a.until_done([0xB9, 0x91, 0x00, 0x68]); // TRTO 6,8
    l(&mut a, 9, 7);
    l(&mut a, 10, 3);
    a.put(&[0xD5, 0x3F, 0x90, 0x00, 0xA0, 0x00]); // CLC 0(64,9),0(10)
    // TRTO with the C bit: "q" is no test character then; without the
    // bit it is.
    a.put(&[0x41, 0x00, 0x00, 0x71]); //       LA 0,X'71'
    for m3 in [0x10, 0x00] {
        l(&mut a, 6, 7);
        l(&mut a, 7, 11);
        l(&mut a, 8, 6);
        a.until_done([0xB9, 0x91, m3, 0x68]); // TRTO 6,8
    }
    // TRTT: the Unicode text with its bytes exchanged, over X'9000'.
    a.put(&[0x1B, 0x00]); //                   SR 0,0
    l(&mut a, 1, 9);
    l(&mut a, 6, 10);
    l(&mut a, 7, 11);
    l(&mut a, 8, 6);
    a.until_done([0xB9, 0x90, 0x00, 0x68]); // TRTT 6,8
    // MVCLU: the Unicode text and padding X'2041' to 4660 bytes.
    l(&mut a, 2, 12);
    l(&mut a, 3, 13);
    l(&mut a, 4, 6);
    l(&mut a, 5, 11);
    until_done(&mut a, [0xEB, 0x24, 0x00, 0x41, 0x02, 0x8E]); // MVCLU 2,4,X'2041'
    // CLCLU: equal with that padding, low at the padding with X'2042'.
    for dl in [0x41, 0x42] {
        l(&mut a, 2, 12);
        l(&mut a, 3, 13);
        l(&mut a, 4, 6);
        l(&mut a, 5, 11);
        until_done(&mut a, [0xEB, 0x24, 0x00, dl, 0x02, 0x8F]); // CLCLU 2,4,pad
    }
    // PKA of 32 digits, TP, UNPKA and UNPKU of the number, PKU back.
    l(&mut a, 13, 14);
    l(&mut a, 4, 3);
    a.put(&[0xE9, 0x1F, 0xD0, 0x00, 0x41, 0x00]); // PKA 0(13),X'100'(32,4)
    a.put(&[0xEB, 0xF0, 0xD0, 0x00, 0x00, 0xC0]); // TP 0(16,13)
    a.put(&[0xEA, 0x1F, 0xD0, 0x20, 0xD0, 0x00]); // UNPKA X'20'(32,13),0(13)
    a.put(&[0xE2, 0x3F, 0xD0, 0x40, 0xD0, 0x00]); // UNPKU X'40'(64,13),0(13)
    a.put(&[0xE1, 0x3F, 0xD0, 0xA0, 0xD0, 0x40]); // PKU X'A0'(13),X'40'(64,13)
    a.put(&[0xD5, 0x0F, 0xD0, 0xA0, 0xD0, 0x00]); // CLC X'A0'(16,13),0(13)
    // A minus sign, then no sign, then no digit either.
    a.put(&[0x92, 0x7D, 0xD0, 0x0F]); //       MVI X'F'(13),X'7D'
    a.put(&[0xEA, 0x07, 0xD0, 0x20, 0xD0, 0x00]); // UNPKA X'20'(8,13),0(13)
    a.put(&[0x92, 0x73, 0xD0, 0x0F]); //       MVI X'F'(13),X'73'
    a.put(&[0xE2, 0x07, 0xD0, 0x40, 0xD0, 0x00]); // UNPKU X'40'(8,13),0(13)
    a.put(&[0xEB, 0xF0, 0xD0, 0x00, 0x00, 0xC0]); // TP 0(16,13)
    a.put(&[0x92, 0xA1, 0xD0, 0x00]); //       MVI 0(13),X'A1'
    a.put(&[0xEB, 0xF0, 0xD0, 0x00, 0x00, 0xC0]); // TP 0(16,13)
    a.put(&[0x92, 0x7C, 0xD0, 0x0F]); //       MVI X'F'(13),X'7C'
    a.put(&[0xEB, 0xFF, 0xD0, 0x00, 0xFF, 0xC0]); // TP 0(16,13), ones where nothing is assigned
    // By EXECUTE: PKA with its length from register 5, and TROO.
    a.put(&[0x41, 0x50, 0x00, 0x04]); //       LA 5,4
    a.put(&[0x44, 0x50, 0x0D, 0xF0]); //       EX 5,X'DF0'
    a.put(&[0x41, 0x00, 0x00, 0xFF]); //       LA 0,X'FF'
    l(&mut a, 1, 4);
    l(&mut a, 2, 1);
    l(&mut a, 3, 2);
    l(&mut a, 4, 3);
    a.until_done([0x44, 0x00, 0x0D, 0xF8]); // EX 0,X'DF8'
    // An odd length of two-byte characters.
    a.program_new_psw(0xE00);
    l(&mut a, 7, 16);
    a.put(&[0xB9, 0x90, 0x00, 0x68]); //       TRTT 6,8
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&[0xE9, 0x20, 0xD0, 0x00, 0x41, 0x00]); // PKA 0(13),X'100'(33,4)
    let mut c = Code::at(0x1700);
    c.program_new_psw(0xE10);
    l(&mut c, 2, 12);
    l(&mut c, 3, 16);
    l(&mut c, 4, 6);
    l(&mut c, 5, 11);
    c.put(&[0xEB, 0x24, 0x00, 0x41, 0x00, 0x8E]); // MVCLU 2,4,X'41'
    let mut d = Code::at(0x1780);
    d.program_new_psw(0xE18);
    d.put(&[0x1B, 0x00]); //                   SR 0,0
    l(&mut d, 1, 4);
    l(&mut d, 2, 15);
    l(&mut d, 3, 11);
    l(&mut d, 4, 3);
    d.until_done([0xB9, 0x93, 0x00, 0x24]); // TROO 2,4: to the end, and on
    let complement: Vec<u8> = (0..=255u8).map(|b| !b).collect();
    let to_unicode: Vec<u8> = (0..=255u8).flat_map(|b| [0, b]).collect();
    let identity: Vec<u8> = (0..=255u8).collect();
    let exchanged: Vec<u8> = (0..=255u8).flat_map(|b| [b, 0]).collect();
    let mut p = Program::new(
        "etf2 instructions",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            (0x1800, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (
                0x0D00,
                CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect(),
            ),
            (0x0DF0, vec![0xE9, 0x00, 0xD0, 0xC0, 0x41, 0x1B]), // PKA X'C0'(13),X'11B'(1,4)
            (0x0DF8, vec![0xB9, 0x93, 0x00, 0x24]),             // TROO 2,4
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1780)),
            (0x0E18, bc_psw(0x1800)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x2000, complement),
            (0x2100, to_unicode),
            (0x3000, ETF2_TEXT.to_vec()),
            (0x3100, b"90000000000000000000000001234567".to_vec()),
            (0x1_0000, identity),
            (0x2_0000, exchanged),
        ],
    );
    p.facilities = vec![
        "extended-translation-2",
        "etf2-enhancement",
        "long-displacement",
    ];
    p
}

/// The three interruptible instructions as a program uses them: UPDATE
/// TREE that exchanges on the path to the root, that finds an equal
/// node, that ends with a negative key and with an index that the shift
/// makes zero; COMPARE AND FORM CODEWORD with both operand-control bits,
/// with the bases interchanged and back, and equal to the index limit;
/// COMPARE UNTIL SUBSTRING EQUAL that finds a substring, that ends with
/// fewer equal bytes and with unequal ones, with a shorter operand, over
/// more than 4K bytes in one execution, of an operand with itself and
/// with the substring length zero; each by EXECUTE; and six exceptions:
/// specification for each, and addressing where an operand of each
/// leaves storage, after two units of operation for CFC.
fn interruptible_instructions() -> Program {
    const CONSTANTS: [u32; 14] = [
        0x0000_1000, //  0 the base of the branches
        0xAB00_3000, //  1 the tree, with ones in bits 0-7
        0x8000_0001, //  2 a negative key
        0x0000_3100, //  3 the first key
        0x0000_3140, //  4 the second key
        0xCD00_3200, //  5 the text
        0xEF00_3300, //  6 the text with its first words in capitals
        0x0000_3400, //  7 the text complemented
        0x0000_4000, //  8 X'1800' bytes of X'11'
        0x0000_6000, //  9 X'1800' bytes of X'22', but four of X'11'
        0x0000_1800, // 10 their length
        0x000F_FFFC, // 11 four bytes before the end of storage
        0xAB0F_FF00, // 12 X'100' bytes before the end of storage
        0x000F_FFF0, // 13 a tree whose nodes are beyond storage
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    let la = |c: &mut Code, r: u8, value: u16| {
        c.put(&[0x41, r << 4, (value >> 8) as u8, value as u8]);
    };
    const UPT: [u8; 2] = [0x01, 0x02];
    let cfc = |d2: u8| [0xB2, 0x1A, 0x00, d2];
    const CUSE: [u8; 4] = [0xB2, 0x57, 0x00, 0x24];
    let texts = |c: &mut Code, second: u8, lengths: (u16, u16)| {
        l(c, 2, 5);
        la(c, 3, lengths.0);
        l(c, 4, second);
        la(c, 5, lengths.1);
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 15, 0);
    // UPT: the pair of 7 on the path of the nodes 5, 9 and 3.
    la(&mut a, 0, 7);
    la(&mut a, 1, 0x77);
    l(&mut a, 4, 1);
    la(&mut a, 5, 0x40);
    a.put(&UPT);
    // 7 again: now it is at the node of 9.
    la(&mut a, 0, 7);
    la(&mut a, 5, 0x40);
    a.put(&UPT);
    // A negative key, and an index that becomes zero.
    l(&mut a, 0, 2);
    la(&mut a, 5, 0x40);
    a.put(&UPT);
    la(&mut a, 5, 8);
    a.put(&UPT);
    // CFC: the first key is low in its last halfword. From the high
    // key; from the low one, which interchanges the bases; from the
    // high one again, which interchanges them back; and equal up to
    // the limit 4, twice, the second time with the index above it.
    l(&mut a, 1, 3);
    l(&mut a, 3, 4);
    for d2 in [6, 7, 6, 4] {
        a.put(&[0x1B, 0x22]); //               SR 2,2
        a.put(&cfc(d2));
    }
    a.put(&cfc(4));
    // CUSE: the texts are equal from " fox" on.
    la(&mut a, 0, 4);
    la(&mut a, 1, 0x40);
    texts(&mut a, 6, (64, 64));
    a.until_done(CUSE);
    // No 60 bytes are equal: the texts end with 49 equal ones.
    la(&mut a, 0, 60);
    texts(&mut a, 6, (64, 64));
    a.until_done(CUSE);
    // Nothing is equal to the complement.
    la(&mut a, 0, 2);
    texts(&mut a, 7, (64, 64));
    a.until_done(CUSE);
    // A second operand of 32 bytes.
    la(&mut a, 0, 4);
    texts(&mut a, 6, (64, 32));
    a.until_done(CUSE);
    // X'17F0' unequal bytes before four equal ones.
    l(&mut a, 2, 8);
    l(&mut a, 3, 10);
    l(&mut a, 4, 9);
    l(&mut a, 5, 10);
    a.until_done(CUSE);
    // What is left of the first operand with itself, and a substring
    // length of zero.
    a.put(&[0xB2, 0x57, 0x00, 0x22]); //       CUSE 2,2
    a.put(&[0x1B, 0x00]); //                   SR 0,0
    a.put(&CUSE);
    // By EXECUTE.
    la(&mut a, 0, 7);
    la(&mut a, 5, 0x40);
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); //       EX 0,X'DF0'
    l(&mut a, 1, 3);
    l(&mut a, 3, 4);
    a.put(&[0x1B, 0x22]); //                   SR 2,2
    a.put(&[0x44, 0x00, 0x0D, 0xF4]); //       EX 0,X'DF4'
    la(&mut a, 0, 4);
    la(&mut a, 1, 0x40);
    texts(&mut a, 6, (64, 64));
    a.until_done([0x44, 0x00, 0x0D, 0xF8]); // EX 0,X'DF8'
    // An index that is no multiple of 8.
    a.program_new_psw(0xE00);
    la(&mut a, 5, 0x44);
    a.put(&UPT);
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // An odd index.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    la(&mut b, 2, 1);
    b.put(&cfc(6));
    // An odd R1.
    let mut c = Code::at(0x1700);
    c.program_new_psw(0xE10);
    c.put(&[0xB2, 0x57, 0x00, 0x34]); //       CUSE 3,4
    // The first operand of CFC has two halfwords before storage ends.
    let mut d = Code::at(0x1780);
    d.program_new_psw(0xE18);
    l(&mut d, 1, 11);
    d.put(&[0x1B, 0x22]); //                   SR 2,2
    l(&mut d, 3, 7);
    d.put(&[0x41, 0x30, 0x30, 0x80]); //       LA 3,X'80'(,3): zeros
    d.put(&cfc(6));
    // The first operand of CUSE has X'100' bytes before storage ends.
    let mut e = Code::at(0x1800);
    e.program_new_psw(0xE20);
    la(&mut e, 0, 4);
    l(&mut e, 2, 12);
    la(&mut e, 3, 0x200);
    l(&mut e, 4, 8);
    la(&mut e, 5, 0x200);
    e.put(&CUSE);
    // The nodes of UPT are beyond storage.
    let mut f = Code::at(0x1880);
    f.program_new_psw(0xE28);
    la(&mut f, 0, 7);
    l(&mut f, 4, 13);
    la(&mut f, 5, 0x40);
    f.put(&UPT);
    let tree: Vec<u8> = [0, 0, 3, 0x33, 9, 0x99, 0, 0, 5, 0x55]
        .iter()
        .flat_map(|w: &u32| w.to_be_bytes())
        .collect();
    let mut capitals = ETF2_TEXT.to_vec();
    capitals[..15].make_ascii_uppercase();
    let mut long = vec![0x22u8; 0x1800];
    long[0x17F0..0x17F4].fill(0x11);
    let mut p = Program::new(
        "interruptible instructions",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            e.part(),
            f.part(),
            (0x1900, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (
                0x0D00,
                CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect(),
            ),
            (0x0DF0, UPT.to_vec()),
            (0x0DF4, cfc(6).to_vec()),
            (0x0DF8, CUSE.to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1780)),
            (0x0E18, bc_psw(0x1800)),
            (0x0E20, bc_psw(0x1880)),
            (0x0E28, bc_psw(0x1900)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3000, tree),
            (0x3100, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x80]),
            (0x3140, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]),
            (0x3200, ETF2_TEXT.to_vec()),
            (0x3300, capitals),
            (0x3400, ETF2_TEXT.iter().map(|b| !b).collect()),
            (0x4000, vec![0x11; 0x1800]),
            (0x6000, long),
        ],
    );
    p.facilities = vec!["hercules-cfc-upt", "hercules-cuse"];
    p
}

/// 27 instructions beyond S/370 as a program uses them: a base built by
/// LLILL, constants by LLILH and IILL and by IILH, masks by NILH and
/// NILL to a zero half, bits by OILL and OILH; then the
/// long-displacement facility's forms with operands below the base and
/// X'1000' above it: LY, AY, SY, ALY, SLY, CY, CLY, NY, OY, XY, MSY,
/// LHY, AHY, SHY, CHY, STY, CVDY and CVBY there and back, LB of a
/// negative and a positive byte; LY and IILL by EXECUTE; and four
/// exceptions: fixed-point overflow of AY, data and fixed-point divide
/// of CVBY, and addressing where LY's displacement leads below zero.
fn z_instructions() -> Program {
    const CONSTANTS: [u32; 2] = [
        0x0000_1000, // 0 the base of the branches
        0x0800_0000, // 1 the fixed-point-overflow mask for SPM
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // An instruction of X'A5': R1, the code's last four bits, I2.
    let ri = |c: &mut Code, r1: u8, ext: u8, i2: u16| {
        c.put(&[0xA5, r1 << 4 | ext, (i2 >> 8) as u8, i2 as u8]);
    };
    // An instruction of X'E3' with the base 13 and a signed displacement.
    let y = |op: u8, r1: u8, d: i32| -> [u8; 6] {
        [
            0xE3,
            r1 << 4,
            0xD0 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 15, 0);
    ri(&mut a, 13, 0xF, 0x4000); //            LLILL 13,X'4000'
    ri(&mut a, 1, 0xE, 0x1234); //             LLILH 1,X'1234'
    ri(&mut a, 1, 0x3, 0x5678); //             IILL 1,X'5678'
    ri(&mut a, 2, 0x2, 0xFFFF); //             IILH 2,X'FFFF'
    ri(&mut a, 2, 0x3, 0x0001); //             IILL 2,1
    ri(&mut a, 1, 0x6, 0xFF00); //             NILH 1,X'FF00'
    ri(&mut a, 1, 0x7, 0x00FF); //             NILL 1,X'00FF'
    ri(&mut a, 1, 0x6, 0x00FF); //             NILH 1,X'00FF': zero
    ri(&mut a, 1, 0xB, 0x8000); //             OILL 1,X'8000'
    ri(&mut a, 1, 0xA, 0x0000); //             OILH 1,0: zero
    ri(&mut a, 1, 0xA, 0x8000); //             OILH 1,X'8000'
    a.put(&y(0x58, 3, -4)); //                 LY 3,-4(,13)
    a.put(&y(0x58, 4, 0x1000)); //             LY 4,X'1000'(,13)
    a.put(&y(0x5A, 3, -8)); //                 AY 3,-8(,13)
    a.put(&y(0x5B, 3, -16)); //                SY 3,-16(,13): negative
    a.put(&y(0x5E, 3, -12)); //                ALY 3,-12(,13)
    a.put(&y(0x5F, 3, -16)); //                SLY 3,-16(,13)
    a.put(&y(0x59, 3, -4)); //                 CY 3,-4(,13)
    a.put(&y(0x55, 3, -16)); //                CLY 3,-16(,13)
    a.put(&y(0x54, 2, -12)); //                NY 2,-12(,13)
    a.put(&y(0x56, 2, -16)); //                OY 2,-16(,13)
    a.put(&y(0x57, 2, -16)); //                XY 2,-16(,13)
    a.put(&y(0x51, 4, -8)); //                 MSY 4,-8(,13)
    a.put(&y(0x78, 5, -20)); //                LHY 5,-20(,13)
    a.put(&y(0x7A, 5, -18)); //                AHY 5,-18(,13)
    a.put(&y(0x7B, 5, -20)); //                SHY 5,-20(,13)
    a.put(&y(0x79, 5, -18)); //                CHY 5,-18(,13)
    a.put(&y(0x50, 4, -0x100)); //             STY 4,-X'100'(,13)
    a.put(&y(0x26, 3, -0x110)); //             CVDY 3,-X'110'(,13)
    a.put(&y(0x06, 6, -0x110)); //             CVBY 6,-X'110'(,13)
    a.put(&y(0x76, 7, -9)); //                 LB 7,-9(,13): X'FF'
    a.put(&y(0x76, 7, -1)); //                 LB 7,-1(,13): X'64'
    // By EXECUTE: LY 8,-4(,13), and IILL with R1 from register 9.
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); //       EX 0,X'DF0'
    a.put(&[0x41, 0x90, 0x00, 0x80]); //       LA 9,X'80'
    a.put(&[0x44, 0x90, 0x0D, 0xF8]); //       EX 9,X'DF8'
    // The fixed-point-overflow mask on: X'7FFFFFFF' and 7 overflow.
    a.program_new_psw(0xE00);
    l(&mut a, 10, 1);
    a.put(&[0x04, 0xA0]); //                   SPM 10
    a.put(&y(0x58, 3, -12)); //                LY 3,-12(,13)
    a.put(&y(0x5A, 3, -8)); //                 AY 3,-8(,13)
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // No packed number.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&y(0x06, 6, -0x200)); //             CVBY 6,-X'200'(,13)
    // A number of fifteen digits.
    let mut c = Code::at(0x1700);
    c.program_new_psw(0xE10);
    c.put(&y(0x06, 6, -0x1F0)); //             CVBY 6,-X'1F0'(,13)
    // Four bytes below location 0.
    let mut d = Code::at(0x1780);
    d.program_new_psw(0xE18);
    d.put(&[0xE3, 0x10, 0x0F, 0xFC, 0xFF, 0x58]); // LY 1,-4
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "z instructions",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            (0x1800, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0DF0, y(0x58, 8, -4).to_vec()),
            (0x0DF8, vec![0xA5, 0x03, 0xAB, 0xCD]), // IILL 0,X'ABCD'
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1780)),
            (0x0E18, bc_psw(0x1800)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3E00, vec![0xFF; 8]),
            (0x3E10, vec![0x21, 0x47, 0x48, 0x36, 0x48, 0x21, 0x47, 0x4C]),
            (0x3FEC, vec![0xFF, 0xFE, 0x00, 0x03]),
            (0x3FF0, words(&[0x8000_0001, 0x7FFF_FFFF, 7, 100])),
            (0x5000, words(&[0x0001_0000])),
        ],
    );
    p.facilities = vec!["hercules-halfword-immediates", "long-displacement"];
    p
}

/// The seventeen instructions of the extended-immediate facility as a
/// program uses them: a register built by IILF and changed by AFI, ALFI
/// and SLFI through every condition code of each, compared by CFI and
/// CLFI, masked by NILF, OILF and XILF; its last byte and halfword
/// loaded by LBR, LHR, LLCR and LLHR; LT of a negative word, of zero
/// and of a positive word beyond 4K, LLC and LLH with a negative
/// displacement; AFI and LT by EXECUTE; and two exceptions: AFI's
/// fixed-point overflow, and addressing for LT below location 0.
fn extended_immediate_instructions() -> Program {
    const CONSTANTS: [u32; 2] = [
        0x0000_1000, // 0 the base of the branches
        0x0800_0000, // 1 the fixed-point-overflow mask for SPM
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // An instruction of X'C2' or X'C0': R1, the code's last four bits, I2.
    let ril = |c: &mut Code, first: u8, r1: u8, ext: u8, i2: u32| {
        let i = i2.to_be_bytes();
        c.put(&[first, r1 << 4 | ext, i[0], i[1], i[2], i[3]]);
    };
    let rre = |c: &mut Code, op: u8, r1: u8, r2: u8| c.put(&[0xB9, op, 0x00, r1 << 4 | r2]);
    // An instruction of X'E3' with the base 13 and a signed displacement.
    let y = |op: u8, r1: u8, d: i32| -> [u8; 6] {
        [
            0xE3,
            r1 << 4,
            0xD0 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    let mut a = Code::at(0x1000);
    ril(&mut a, 0xC0, 13, 0xF, 0x0000_4000); // LLILF 13,X'4000'
    ril(&mut a, 0xC0, 1, 0x9, 0x1234_5678); //  IILF 1,X'12345678'
    ril(&mut a, 0xC2, 1, 0x9, 0x1234_5678); //  AFI 1,X'12345678': greater
    ril(&mut a, 0xC2, 1, 0x9, 0xDB97_5310); //  AFI 1,-X'2468ACF0': zero
    ril(&mut a, 0xC2, 1, 0x9, 0xFFFF_FFFF); //  AFI 1,-1: less
    ril(&mut a, 0xC2, 1, 0xB, 0x0000_0001); //  ALFI 1,1: zero, carry
    ril(&mut a, 0xC2, 1, 0xB, 0x0000_0000); //  ALFI 1,0: zero, no carry
    ril(&mut a, 0xC2, 1, 0xB, 0x8000_0001); //  ALFI 1,X'80000001': no carry
    ril(&mut a, 0xC2, 1, 0xB, 0x8000_0000); //  ALFI 1,X'80000000': carry
    ril(&mut a, 0xC2, 1, 0x5, 0x0000_0002); //  SLFI 1,2: a borrow
    ril(&mut a, 0xC2, 1, 0x5, 0xFFFF_FFFF); //  SLFI 1,X'FFFFFFFF': zero
    ril(&mut a, 0xC0, 1, 0x9, 0x8000_0000); //  IILF 1,X'80000000'
    ril(&mut a, 0xC2, 1, 0x5, 0x0000_0001); //  SLFI 1,1: no borrow
    ril(&mut a, 0xC2, 1, 0xD, 0x7FFF_FFFF); //  CFI 1,X'7FFFFFFF': equal
    ril(&mut a, 0xC2, 1, 0xD, 0x8000_0000); //  CFI 1,X'80000000': high
    ril(&mut a, 0xC2, 1, 0xD, 0x7FFF_FFFF); //  CFI again, for the code
    ril(&mut a, 0xC2, 1, 0xF, 0x8000_0000); //  CLFI 1,X'80000000': low
    ril(&mut a, 0xC2, 1, 0xF, 0x7FFF_FFFE); //  CLFI 1,X'7FFFFFFE': high
    ril(&mut a, 0xC0, 1, 0xB, 0xFF00_FF0F); //  NILF 1,X'FF00FF0F'
    ril(&mut a, 0xC0, 1, 0xD, 0x0034_0070); //  OILF 1,X'00340070'
    ril(&mut a, 0xC0, 1, 0x7, 0x7F34_FF7F); //  XILF 1,X'7F34FF7F': zero
    ril(&mut a, 0xC0, 1, 0xD, 0x0000_0000); //  OILF 1,0: zero
    ril(&mut a, 0xC0, 1, 0xB, 0xFFFF_FFFF); //  NILF 1,X'FFFFFFFF': zero
    ril(&mut a, 0xC0, 1, 0x7, 0xFFFF_80F1); //  XILF 1,X'FFFF80F1'
    rre(&mut a, 0x26, 2, 1); //                  LBR 2,1
    rre(&mut a, 0x27, 3, 1); //                  LHR 3,1
    rre(&mut a, 0x94, 4, 1); //                  LLCR 4,1
    rre(&mut a, 0x95, 5, 1); //                  LLHR 5,1
    rre(&mut a, 0x95, 1, 1); //                  LLHR 1,1
    rre(&mut a, 0x27, 1, 1); //                  LHR 1,1
    a.put(&y(0x12, 6, -4)); //                   LT 6,-4(,13): negative
    a.put(&y(0x12, 6, -8)); //                   LT 6,-8(,13): zero
    a.put(&y(0x12, 6, 0x1000)); //               LT 6,X'1000'(,13): positive
    a.put(&y(0x94, 7, -4)); //                   LLC 7,-4(,13)
    a.put(&y(0x95, 8, -3)); //                   LLH 8,-3(,13)
    // By EXECUTE: AFI with R1 from register 9, and LT 11,-4(,13).
    a.put(&[0x41, 0x90, 0x00, 0xA0]); //         LA 9,X'A0'
    a.put(&[0x44, 0x90, 0x0D, 0xF0]); //         EX 9,X'DF0'
    a.put(&[0x44, 0x00, 0x0D, 0xF8]); //         EX 0,X'DF8'
    // The fixed-point-overflow mask on: X'7FFFFFFF' and 1 overflow.
    a.program_new_psw(0xE00);
    l(&mut a, 12, 1);
    a.put(&[0x04, 0xC0]); //                     SPM 12
    ril(&mut a, 0xC0, 1, 0x9, 0x7FFF_FFFF); //  IILF 1,X'7FFFFFFF'
    ril(&mut a, 0xC2, 1, 0x9, 0x0000_0001); //  AFI 1,1
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // Four bytes below location 0.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&[0xE3, 0x60, 0x0F, 0xFC, 0xFF, 0x12]); // LT 6,-4
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "extended immediate",
        vec![
            a.part(),
            b.part(),
            (0x1700, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0DF0, vec![0xC2, 0x09, 0x00, 0x00, 0x00, 0x10]), // AFI 0,16
            (0x0DF8, y(0x12, 11, -4).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3FF8, words(&[0, 0x80A1_B2C3])),
            (0x5000, words(&[0x0001_0000])),
        ],
    );
    p.facilities = vec!["extended-immediate", "long-displacement"];
    p
}

/// The thirteen instructions of the distinct-operands facility as a
/// program uses them, with the facility alone: ARK, SRK, ALRK and SLRK
/// through every condition code of each, with the operands in both
/// orders; NRK, ORK and XRK with and without a bit in the result; a
/// result in the register of an operand; AHIK and ALHSIK with positive
/// and negative immediate operands; the four shifts by 0 to 68
/// positions, with a base register and with something in the
/// displacement's high part; AHIK, SRLK and ARK by EXECUTE; and the
/// four fixed-point overflows with the mask on: ARK, SRK, AHIK, SLAK.
fn distinct_operands_instructions() -> Program {
    const CONSTANTS: [u32; 6] = [
        0x1234_5678, // 0 register 1
        0x8000_0008, // 1 register 2
        0x7FFF_FFFF, // 2 register 3
        0x0000_0001, // 3 register 4
        0xFFFF_FFFF, // 4 register 6
        0x0800_0000, // 5 the fixed-point-overflow mask for SPM
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // RRF-a: R1 = R2 op R3.
    let rrf = |op: u8, r1: u8, r2: u8, r3: u8| [0xB9, op, r3 << 4, r1 << 4 | r2];
    // RIE-d: R1 = R3 + I2.
    let rie = |op: u8, r1: u8, r3: u8, i2: i16| {
        let i = i2.to_be_bytes();
        [0xEC, r1 << 4 | r3, i[0], i[1], 0x00, op]
    };
    // RSY-a: R1 = R3 shifted by D2(B2).
    let rsy = |op: u8, r1: u8, r3: u8, b2: u8, dl: u16, dh: u8| {
        [
            0xEB,
            r1 << 4 | r3,
            b2 << 4 | (dl >> 8) as u8,
            dl as u8,
            dh,
            op,
        ]
    };
    const ARK: u8 = 0xF8;
    const SRK: u8 = 0xF9;
    const ALRK: u8 = 0xFA;
    const SLRK: u8 = 0xFB;
    const NRK: u8 = 0xF4;
    const ORK: u8 = 0xF6;
    const XRK: u8 = 0xF7;
    const AHIK: u8 = 0xD8;
    const ALHSIK: u8 = 0xDA;
    const SRAK: u8 = 0xDC;
    const SLAK: u8 = 0xDD;
    const SRLK: u8 = 0xDE;
    const SLLK: u8 = 0xDF;
    let mut a = Code::at(0x1000);
    for (r, k) in [(1, 0), (2, 1), (3, 2), (4, 3), (6, 4)] {
        l(&mut a, r, k);
    }
    // Register 7 stays zero.
    for text in [
        rrf(ARK, 5, 1, 2),  //  less than zero
        rrf(ARK, 5, 6, 4),  //  zero
        rrf(ARK, 5, 1, 4),  //  greater than zero
        rrf(ARK, 5, 3, 4),  //  overflow, without the mask
        rrf(SRK, 5, 1, 2),  //  overflow
        rrf(SRK, 5, 2, 4),  //  less than zero
        rrf(SRK, 5, 4, 2),  //  greater than zero
        rrf(SRK, 5, 1, 1),  //  zero
        rrf(ALRK, 5, 1, 2), // not zero, no carry
        rrf(ALRK, 5, 6, 4), // zero, carry
        rrf(ALRK, 5, 2, 6), // not zero, carry
        rrf(ALRK, 5, 7, 7), // zero, no carry
        rrf(SLRK, 5, 1, 2), // not zero, borrow
        rrf(SLRK, 5, 2, 1), // not zero, no borrow
        rrf(SLRK, 5, 1, 1), // zero, no borrow
        rrf(NRK, 5, 1, 2),
        rrf(NRK, 5, 2, 4), //  zero
        rrf(ORK, 5, 1, 2),
        rrf(ORK, 5, 7, 7), //  zero
        rrf(XRK, 5, 1, 2),
        rrf(XRK, 5, 1, 1), //  zero
    ] {
        a.put(&text);
    }
    // A result in the register of an operand.
    a.put(&[0x18, 0x81]); //            LR 8,1
    a.put(&[0x18, 0x94]); //            LR 9,4
    a.put(&rrf(SRK, 8, 8, 9)); //       SRK 8,8,9
    a.put(&rrf(SRK, 9, 8, 9)); //       SRK 9,8,9
    a.put(&rrf(SLRK, 9, 4, 9)); //      SLRK 9,4,9
    a.put(&rrf(ARK, 8, 8, 8)); //       ARK 8,8,8
    for text in [
        rie(AHIK, 5, 1, 1),
        rie(AHIK, 5, 1, -1),
        rie(AHIK, 5, 4, -1), //   zero
        rie(AHIK, 5, 2, -8), //   less than zero
        rie(AHIK, 5, 3, 1),  //    overflow, without the mask
        rie(AHIK, 8, 8, 0x7FFF),
        rie(ALHSIK, 5, 1, 1),  //  not zero, no carry
        rie(ALHSIK, 5, 6, 1),  //  zero, carry
        rie(ALHSIK, 5, 7, 0),  //  zero, no carry
        rie(ALHSIK, 5, 4, -1), // zero, no borrow
        rie(ALHSIK, 5, 6, -1), // not zero, no borrow
        rie(ALHSIK, 5, 7, -1), // not zero, borrow
        rie(ALHSIK, 5, 2, i16::MIN),
    ] {
        a.put(&text);
    }
    a.put(&[0x41, 0xA0, 0x00, 0x03]); // LA 10,3
    for text in [
        rsy(SRAK, 5, 2, 0, 4, 0),
        rsy(SRAK, 5, 1, 0, 4, 0),
        rsy(SRAK, 5, 4, 0, 1, 0), //     zero
        rsy(SRAK, 5, 2, 0, 31, 0),
        rsy(SRAK, 5, 2, 0, 63, 0),
        rsy(SRAK, 5, 2, 0, 64, 0), //    no position
        rsy(SLAK, 5, 4, 0, 4, 0),
        rsy(SLAK, 5, 6, 0, 4, 0),
        rsy(SLAK, 5, 7, 0, 4, 0), //     zero
        rsy(SLAK, 5, 1, 0, 4, 0), //     overflow, without the mask
        rsy(SLAK, 5, 4, 0, 30, 0),
        rsy(SLAK, 5, 4, 0, 31, 0), //    overflow: zero
        rsy(SLAK, 5, 6, 0, 31, 0), //    the maximum negative number
        rsy(SLAK, 5, 4, 0, 68, 0), //    four positions
        rsy(SRLK, 5, 2, 0, 4, 0),
        rsy(SRLK, 5, 6, 0, 31, 0),
        rsy(SRLK, 5, 6, 0, 32, 0), //    nothing left
        rsy(SRLK, 5, 6, 0, 63, 0),
        rsy(SRLK, 5, 6, 0, 68, 0),
        rsy(SLLK, 5, 1, 0, 4, 0),
        rsy(SLLK, 5, 6, 0, 31, 0),
        rsy(SLLK, 5, 6, 0, 33, 0), //    nothing left
        rsy(SLLK, 5, 6, 0, 68, 0),
        rsy(SLLK, 5, 4, 10, 5, 0),        //    eight positions: 5(10)
        rsy(SRAK, 5, 2, 10, 0x03D, 0),    // 64 positions: none
        rsy(SLLK, 5, 4, 0, 4, 0x01),      //  the displacement's high part
        rsy(SLLK, 5, 4, 10, 0xFFF, 0xFF), // two positions either way
        rsy(SLLK, 4, 4, 0, 1, 0),         //     in the operand's register
        rsy(SRLK, 4, 4, 0, 1, 0),
    ] {
        a.put(&text);
    }
    // By EXECUTE: AHIK and SRLK with R1 and R3 from register 9, ARK.
    a.put(&[0x41, 0x90, 0x00, 0x53]); // LA 9,X'53'
    a.put(&[0x44, 0x90, 0x0D, 0xE0]); // EX 9,X'DE0'
    a.put(&[0x44, 0x90, 0x0D, 0xE8]); // EX 9,X'DE8'
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); // EX 0,X'DF0'
    // The fixed-point-overflow mask on: each of the four overflows.
    let overflow = |c: &mut Code, new_psw: u32, text: &[u8]| {
        c.program_new_psw(new_psw);
        c.put(&[0x58, 0xC0, 0x0D, 0x14]); // L 12,X'D14'
        c.put(&[0x04, 0xC0]); //             SPM 12
        c.put(text);
    };
    overflow(&mut a, 0xE00, &rrf(ARK, 5, 3, 4));
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    let mut b = Code::at(0x1600);
    overflow(&mut b, 0xE08, &rrf(SRK, 5, 2, 3));
    let mut c = Code::at(0x1700);
    overflow(&mut c, 0xE10, &rie(AHIK, 5, 3, 1));
    let mut d = Code::at(0x1800);
    overflow(&mut d, 0xE18, &rsy(SLAK, 5, 1, 0, 4, 0));
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "distinct operands",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            (0x1900, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0DE0, rie(AHIK, 0, 0, -2).to_vec()),
            (0x0DE8, rsy(SRLK, 0, 0, 0, 8, 0).to_vec()),
            (0x0DF0, rrf(ARK, 11, 1, 2).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1800)),
            (0x0E18, bc_psw(0x1900)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["distinct-operands"];
    p
}

/// The three instructions of the load/store-on-condition facility 1 as
/// a program uses them: with each of the four condition codes LOCR
/// with each bit of the mask, LOC and STOC with a mask that the code
/// meets and with the others; LOC with a negative displacement of 20
/// bits; LOC and LOCR by EXECUTE; and what the manual leaves to the
/// model, as on the oracle: LOC with a condition that is not met and
/// an operand beyond the storage is an addressing exception, STOC with
/// one is nothing, and STOC with the condition met is the exception.
fn load_store_on_condition() -> Program {
    const CONSTANTS: [u32; 8] = [
        0x1111_1111, // 0 register 1
        0x2222_2222, // 1 register 2
        0x0000_0000, // 2 condition code 0 for SPM
        0x1000_0000, // 3 condition code 1
        0x2000_0000, // 4 condition code 2
        0x3000_0000, // 5 condition code 3
        0x00F0_0000, // 6 an address beyond the storage
        0x0000_4000, // 7 a base
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    let locr = |r1: u8, r2: u8, m3: u8| [0xB9, 0xF2, m3 << 4, r1 << 4 | r2];
    // LOC (X'F2') or STOC (X'F3'): R1, the mask, D2(B2) with a signed
    // displacement.
    let rsy = |op: u8, r1: u8, m3: u8, b2: u8, d: i32| {
        [
            0xEB,
            r1 << 4 | m3,
            b2 << 4 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 1, 0);
    l(&mut a, 2, 1);
    l(&mut a, 13, 7);
    for cc in 0..4u8 {
        let met = 8 >> cc;
        l(&mut a, 12, 2 + cc);
        a.put(&[0x04, 0xC0]); //                        SPM 12
        for (r1, m3) in [(4, 8), (5, 4), (6, 2), (7, 1)] {
            a.put(&locr(r1, 2, m3));
        }
        a.put(&rsy(0xF2, 8, met, 0, 0xD40)); //          LOC 8,X'D40': met
        a.put(&rsy(0xF2, 9, 15 ^ met, 0, 0xD40)); //     LOC 9,X'D40': not met
        let word = 0xD44 + 4 * i32::from(cc);
        a.put(&rsy(0xF3, 1, met, 0, word)); //           STOC 1: met
        a.put(&rsy(0xF3, 2, 15 ^ met, 0, word)); //      STOC 2: not met
    }
    // The condition code is 3 now. A negative displacement of 20 bits.
    a.put(&rsy(0xF2, 10, 1, 13, -4)); //                 LOC 10,-4(13),1
    a.put(&rsy(0xF3, 10, 15, 13, -8)); //                STOC 10,-8(13),15
    // By EXECUTE: LOC with R1 = 14 and the mask 1 from register 3, LOCR.
    a.put(&[0x41, 0x30, 0x00, 0xE1]); //                 LA 3,X'E1'
    a.put(&[0x44, 0x30, 0x0D, 0xE0]); //                 EX 3,X'DE0'
    a.put(&[0x44, 0x00, 0x0D, 0xE8]); //                 EX 0,X'DE8'
    // An operand beyond the storage. LOC's is fetched though the mask
    // 0 is never met.
    l(&mut a, 13, 6);
    a.program_new_psw(0xE00);
    a.put(&rsy(0xF2, 8, 0, 13, 0)); //                   LOC 8,0(13),0
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // STOC with the mask 0 does not touch its; with the condition met
    // (the code is 0 after the interruption) it stores.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&rsy(0xF3, 1, 0, 13, 0)); //                   STOC 1,0(13),0
    b.put(&rsy(0xF3, 1, 7, 13, 0)); //                   STOC 1,0(13),7
    b.put(&rsy(0xF3, 1, 8, 13, 0)); //                   STOC 1,0(13),8
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "load store on condition",
        vec![
            a.part(),
            b.part(),
            (0x1700, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0D40, words(&[0xAABB_CCDD, 0, 0, 0, 0])),
            (0x0DE0, rsy(0xF2, 0, 0, 0, 0xD40).to_vec()),
            (0x0DE8, locr(11, 2, 1).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3FF8, words(&[0, 0x0102_0304])),
        ],
    );
    p.facilities = vec!["load-store-on-condition-1", "long-displacement"];
    p
}

/// The six instructions of the interlocked-access facility 1 as a
/// program uses them: LAA, LAAL, LAN, LAX and LAO with their condition
/// codes, LAA with a negative displacement of 20 bits and with one
/// register for both operands; LPD from two places; ASI, ALSI, AGSI
/// and ALGSI of the general-instructions extension, which the facility
/// makes interlocked updates on their boundaries, and ASI off its; LAA
/// and LPD by EXECUTE; an overflow of LAA with its mask on, which
/// stores the sum and loads the register first; an operand off a word
/// boundary and one beyond the storage; LPD with an odd register and
/// with an operand beyond the storage. Not LPD with an operand off a
/// word boundary, which Hercules loads (H63).
fn interlocked_access() -> Program {
    const CONSTANTS: [u32; 5] = [
        0x0000_0005, // 0 register 3
        0x8000_00FF, // 1 register 4
        0x0000_4000, // 2 a base
        0x0800_0000, // 3 the fixed-point-overflow mask for SPM
        0x00F0_0000, // 4 an address beyond the storage
    ];
    const DATA: [u32; 12] = [
        0x0000_0010, // X'D40' LAA
        0x1234_5678, // X'D44' LAN
        0x1234_5678, // X'D48' LAX
        0x1234_5678, // X'D4C' LAO
        0xFFFF_FFFF, // X'D50' LAAL
        0x7FFF_FFFF, // X'D54' LAA with an overflow
        0xAAAA_AAAA, // X'D58' LPD
        0xBBBB_BBBB, // X'D5C' LPD
        0x0000_0000, // X'D60' AGSI and ALGSI
        0xFFFF_FFFF,
        0x0000_00FF, // X'D68' ASI at X'D69'
        0xFF00_0000,
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // One of the five: R1, R3, D2(B2) with a signed displacement.
    let rsy = |op: u8, r1: u8, r3: u8, b2: u8, d: i32| {
        [
            0xEB,
            r1 << 4 | r3,
            b2 << 4 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    let lpd = |r3: u8, b1: u8, d1: u16, b2: u8, d2: u16| {
        [
            0xC8,
            r3 << 4 | 0x4,
            b1 << 4 | (d1 >> 8) as u8,
            d1 as u8,
            b2 << 4 | (d2 >> 8) as u8,
            d2 as u8,
        ]
    };
    // ASI (X'6A'), ALSI (X'6E'), AGSI (X'7A') or ALGSI (X'7E').
    let siy = |op: u8, i2: u8, d: u16| [0xEB, i2, (d >> 8) as u8, d as u8, 0x00, op];
    const LAA: u8 = 0xF8;
    const LAAL: u8 = 0xFA;
    const LAN: u8 = 0xF4;
    const LAX: u8 = 0xF7;
    const LAO: u8 = 0xF6;
    let mut a = Code::at(0x1000);
    l(&mut a, 3, 0);
    l(&mut a, 4, 1);
    l(&mut a, 13, 2);
    a.put(&rsy(LAA, 1, 3, 0, 0xD40)); //                 LAA 1,3,X'D40'
    a.put(&rsy(LAA, 1, 3, 0, 0xD40));
    a.put(&rsy(LAAL, 2, 3, 0, 0xD50)); //                LAAL 2,3,X'D50': a carry
    a.put(&rsy(LAAL, 2, 3, 0, 0xD50)); //                and none
    a.put(&rsy(LAN, 5, 4, 0, 0xD44)); //                 LAN 5,4,X'D44'
    a.put(&rsy(LAX, 6, 4, 0, 0xD48)); //                 LAX 6,4,X'D48'
    a.put(&rsy(LAO, 7, 4, 0, 0xD4C)); //                 LAO 7,4,X'D4C'
    a.put(&rsy(LAX, 0, 6, 0, 0xD48)); //                 LAX 0,6,X'D48'
    a.put(&rsy(LAX, 0, 4, 0, 0xD48)); //                 LAX 0,4,X'D48': zero
    a.put(&rsy(LAA, 8, 3, 13, -4)); //                   LAA 8,3,-4(13)
    a.put(&rsy(LAA, 3, 3, 0, 0xD40)); //                 LAA 3,3,X'D40'
    a.put(&lpd(10, 0, 0xD58, 13, 4)); //                 LPD 10,X'D58',4(13)
    a.put(&siy(0x6A, 0x01, 0xD40)); //                   ASI X'D40',1
    a.put(&siy(0x6E, 0xFF, 0xD40)); //                   ALSI X'D40',-1
    a.put(&siy(0x7A, 0x01, 0xD60)); //                   AGSI X'D60',1
    a.put(&siy(0x7E, 0x01, 0xD60)); //                   ALGSI X'D60',1
    a.put(&siy(0x6A, 0x03, 0xD69)); //                   ASI X'D69',3
    // By EXECUTE: LAA with R1 = 12 and R3 = 3, LPD with R3 = 14.
    a.put(&[0x41, 0x90, 0x00, 0xC3]); //                 LA 9,X'C3'
    a.put(&[0x44, 0x90, 0x0D, 0xE0]); //                 EX 9,X'DE0'
    a.put(&[0x41, 0x90, 0x00, 0xE0]); //                 LA 9,X'E0'
    a.put(&[0x44, 0x90, 0x0D, 0xE8]); //                 EX 9,X'DE8'
    // An overflow with its mask on.
    l(&mut a, 0, 3);
    a.put(&[0x04, 0x00]); //                             SPM 0
    a.put(&[0x41, 0x30, 0x00, 0x01]); //                 LA 3,1
    a.program_new_psw(0xE00);
    a.put(&rsy(LAA, 1, 3, 0, 0xD54)); //                 LAA 1,3,X'D54'
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // An operand off a word boundary.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&rsy(LAN, 1, 3, 0, 0xD41)); //                 LAN 1,3,X'D41'
    // One beyond the storage.
    let mut c = Code::at(0x1700);
    l(&mut c, 13, 4);
    c.program_new_psw(0xE10);
    c.put(&rsy(LAO, 1, 3, 13, 0)); //                    LAO 1,3,0(13)
    // LPD with an odd register, and with an operand beyond the storage.
    let mut d = Code::at(0x1800);
    d.program_new_psw(0xE18);
    d.put(&lpd(11, 0, 0xD58, 0, 0xD5C)); //              LPD 11,X'D58',X'D5C'
    let mut e = Code::at(0x1900);
    e.program_new_psw(0xE20);
    e.put(&lpd(10, 0, 0xD58, 13, 0)); //                 LPD 10,X'D58',0(13)
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "interlocked access",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            e.part(),
            (0x1A00, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0D40, words(&DATA)),
            (0x0DE0, rsy(LAA, 0, 0, 0, 0xD40).to_vec()),
            (0x0DE8, lpd(0, 0, 0xD5C, 0, 0xD58).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1800)),
            (0x0E18, bc_psw(0x1900)),
            (0x0E20, bc_psw(0x1A00)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3FFC, words(&[0x0102_0304, 0x0A0B_0C0D, 0xC1C2_C3C4])),
        ],
    );
    p.facilities = vec![
        "interlocked-access-1",
        "long-displacement",
        "general-instructions-extension",
    ];
    p
}

/// COMPARE AND SWAP AND STORE as a program uses it: equal with each
/// store characteristic and the store value of 1, 2, 4 and 8 bytes,
/// unequal with R3 loaded and nothing stored, the reserved bits of
/// the registers 0 and 1 set, R3 the register that has the function
/// code, and by EXECUTE; then what is refused: a store characteristic
/// that is not assigned, the first operand off a word boundary, the
/// second off its boundary, the parameter list beyond the storage,
/// and the second operand beyond the storage with the comparison
/// unequal. Not the function code 1, which Hercules executes with a
/// register of 64 bits (N17).
fn compare_and_swap_and_store() -> Program {
    const CONSTANTS: [u32; 6] = [
        0x0000_0005, // 0 register 3: what the first operand has
        0x0000_0D80, // 1 the parameter list
        0x00F0_0000, // 2 an address beyond the storage
        0xFFFF_0200, // 3 register 0 with its reserved bits
        0xFF00_0D8F, // 4 register 1 with its reserved bits
        0x0000_0007, // 5
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // LA 0,sc * X'100': the store characteristic, the function code 0.
    let sc = |c: &mut Code, sc: u8| c.put(&[0x41, 0x00, sc, 0x00]);
    let csst = |b1: u8, d1: u16, b2: u8, d2: u16, r3: u8| {
        [
            0xC8,
            r3 << 4 | 0x2,
            b1 << 4 | (d1 >> 8) as u8,
            d1 as u8,
            b2 << 4 | (d2 >> 8) as u8,
            d2 as u8,
        ]
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 1, 1);
    l(&mut a, 3, 0);
    sc(&mut a, 0);
    a.put(&csst(0, 0xD40, 0, 0xD50, 3)); //              equal: swapped, one byte
    sc(&mut a, 1);
    a.put(&csst(0, 0xD40, 0, 0xD52, 3)); //              unequal: R3 loaded
    a.put(&csst(0, 0xD40, 0, 0xD52, 3)); //              equal: two bytes
    sc(&mut a, 2);
    a.put(&csst(0, 0xD40, 0, 0xD54, 3)); //              four bytes
    sc(&mut a, 3);
    a.put(&csst(0, 0xD40, 0, 0xD58, 3)); //              eight bytes
    // The reserved bits of the registers 0 and 1.
    l(&mut a, 0, 3);
    l(&mut a, 1, 4);
    a.put(&csst(0, 0xD44, 0, 0xD60, 5)); //              unequal with register 5
    a.put(&csst(0, 0xD44, 0, 0xD60, 5)); //              equal: four bytes
    // R3 is register 0: the function code is compared, and replaced.
    sc(&mut a, 0);
    a.put(&csst(0, 0xD48, 0, 0xD64, 0));
    // By EXECUTE: R3 = 3 from register 9.
    sc(&mut a, 2);
    a.put(&[0x41, 0x90, 0x00, 0x30]); //                 LA 9,X'30'
    a.put(&[0x44, 0x90, 0x0D, 0xE0]); //                 EX 9,X'DE0'
    // A store characteristic that is not assigned.
    sc(&mut a, 4);
    a.program_new_psw(0xE00);
    a.put(&csst(0, 0xD40, 0, 0xD50, 3));
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // The first operand off a word boundary; the second off its.
    let mut b = Code::at(0x1600);
    sc(&mut b, 0);
    b.program_new_psw(0xE08);
    b.put(&csst(0, 0xD42, 0, 0xD50, 3));
    let mut c = Code::at(0x1700);
    sc(&mut c, 2);
    c.program_new_psw(0xE10);
    c.put(&csst(0, 0xD40, 0, 0xD52, 3));
    // The parameter list beyond the storage.
    let mut d = Code::at(0x1800);
    l(&mut d, 1, 2);
    d.program_new_psw(0xE18);
    d.put(&csst(0, 0xD40, 0, 0xD54, 3));
    // The second operand beyond the storage, the comparison unequal.
    let mut e = Code::at(0x1900);
    l(&mut e, 1, 1);
    l(&mut e, 13, 2);
    l(&mut e, 3, 5);
    e.program_new_psw(0xE20);
    e.put(&csst(0, 0xD40, 13, 0, 3));
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut p = Program::new(
        "compare and swap and store",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            e.part(),
            (0x1A00, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0D40, words(&[5, 0xA1A2_A3A4, 0xB1B2_B3B4, 0])),
            (0x0D50, vec![0xF0; 0x18]),
            (
                0x0D80,
                vec![
                    0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0, 0, 0, 0, 0, 0, 0, 0, 0xD1,
                    0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0, 0, 0, 0, 0, 0, 0, 0,
                ],
            ),
            (0x0DE0, csst(0, 0xD40, 0, 0xD64, 0).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1800)),
            (0x0E18, bc_psw(0x1900)),
            (0x0E20, bc_psw(0x1A00)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["compare-and-swap-and-store"];
    p
}

/// The thirty-nine instructions of the general-instructions extension
/// and EXECUTE RELATIVE LONG as a program uses them, in the EC mode: the
/// eight compare-and-branch instructions taken and not taken, to a
/// relative address and to D4(B4), with signed and logical comparisons
/// that differ; the four compare-and-trap instructions without a trap;
/// loads, stores and comparisons of operands relative to the
/// instruction, PFDRL and PFD; MSFI, MHY and MFY with a negative
/// displacement; an immediate halfword moved to storage and compared
/// with it, as a halfword, a word and a doubleword; ASI, ALSI, AGSI and
/// ALGSI through their condition codes, one with a negative displacement
/// of 20 bits; EXECUTE RELATIVE LONG of LA, with and without a byte of
/// R1, and of a CRJ that branches from its own address; ASI and LRL by
/// EXECUTE; and five exceptions: ASI's fixed-point overflow, a decimal
/// data exception, which has zeros stored at locations 144-147,
/// specification for LRL off a word boundary, EXECUTE RELATIVE LONG of
/// itself, and CRT's trap, which has the data-exception code X'FF'
/// stored there.
fn general_instructions_extension() -> Program {
    const CONSTANTS: [u32; 4] = [
        0x0000_1000, // 0 the base of CRB's and CIB's branches
        0x0000_4000, // 1 the data
        0x0000_5000, // 2 a base for a negative displacement
        0x0800_0000, // 3 the fixed-point-overflow mask for SPM
    ];
    // The operands relative to the instructions, and the targets of
    // EXECUTE RELATIVE LONG.
    const NEAR: u32 = 0x1C00;
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    // LA 9,1(,9), which a branch that is taken passes over: register 9
    // counts the branches not taken.
    const COUNT: [u8; 4] = [0x41, 0x90, 0x90, 0x01];
    // CRJ and CLRJ, CIJ and CLIJ: over the count.
    let rj = |c: &mut Code, op: u8, r1: u8, r2: u8, m3: u8| {
        c.put(&[0xEC, r1 << 4 | r2, 0x00, 0x05, m3 << 4, op]);
        c.put(&COUNT);
    };
    let ij = |c: &mut Code, op: u8, r1: u8, i2: u8, m3: u8| {
        c.put(&[0xEC, r1 << 4 | m3, 0x00, 0x05, i2, op]);
        c.put(&COUNT);
    };
    // CRB and CLRB, CIB and CLIB: over the count, by the base 12.
    let rb = |c: &mut Code, op: u8, r1: u8, r2: u8, m3: u8| {
        let d = c.here() + 10 - 0x1000;
        c.put(&[
            0xEC,
            r1 << 4 | r2,
            0xC0 | (d >> 8) as u8,
            d as u8,
            m3 << 4,
            op,
        ]);
        c.put(&COUNT);
    };
    let ib = |c: &mut Code, op: u8, r1: u8, i2: u8, m3: u8| {
        let d = c.here() + 10 - 0x1000;
        c.put(&[0xEC, r1 << 4 | m3, 0xC0 | (d >> 8) as u8, d as u8, i2, op]);
        c.put(&COUNT);
    };
    // An instruction of X'C4' or X'C6' with its operand at `target`.
    let rl = |c: &mut Code, first: u8, r1: u8, ext: u8, target: u32| {
        let i = ((i64::from(target) - i64::from(c.here())) / 2) as i32;
        let i = i.to_be_bytes();
        c.put(&[first, r1 << 4 | ext, i[0], i[1], i[2], i[3]]);
    };
    // An instruction of X'E5': D1(13), I2.
    let sil = |c: &mut Code, op: u8, d1: u8, i2: u16| {
        c.put(&[0xE5, op, 0xD0, d1, (i2 >> 8) as u8, i2 as u8]);
    };
    // An instruction of X'EB' with an immediate byte: D1(B1) of 20 bits.
    let siy = |op: u8, i2: u8, b1: u8, d: i32| -> [u8; 6] {
        [
            0xEB,
            i2,
            b1 << 4 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    // An instruction of X'E3' with the base 13 and a signed displacement.
    let y = |op: u8, r1: u8, d: i32| -> [u8; 6] {
        [
            0xE3,
            r1 << 4,
            0xD0 | (d >> 8 & 0xF) as u8,
            d as u8,
            (d >> 12) as u8,
            op,
        ]
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 12, 0);
    l(&mut a, 13, 1);
    l(&mut a, 14, 2);
    a.put(&[0x41, 0x10, 0x00, 0x05]); // LA 1,5
    a.put(&[0x41, 0x20, 0x00, 0x05]); // LA 2,5
    a.put(&[0x41, 0x30, 0x00, 0x07]); // LA 3,7
    a.put(&[0x06, 0x40]); //             BCTR 4,0: -1
    rj(&mut a, 0x76, 1, 2, 8); //  CRJ 1,2,8: equal
    rj(&mut a, 0x76, 1, 3, 8); //  CRJ 1,3,8: not taken
    rj(&mut a, 0x76, 1, 3, 4); //  CRJ 1,3,4: low
    rj(&mut a, 0x76, 1, 4, 2); //  CRJ 1,4,2: 5 is above -1
    rj(&mut a, 0x77, 1, 4, 2); //  CLRJ 1,4,2: not above X'FFFFFFFF'
    rj(&mut a, 0x77, 1, 4, 4); //  CLRJ 1,4,4: low
    ij(&mut a, 0x7E, 1, 0x05, 8); // CIJ 1,5,8: equal
    ij(&mut a, 0x7E, 1, 0xFF, 2); // CIJ 1,-1,2: high
    ij(&mut a, 0x7E, 1, 0x05, 6); // CIJ 1,5,6: not taken
    ij(&mut a, 0x7F, 1, 0xFF, 4); // CLIJ 1,255,4: low
    ij(&mut a, 0x7F, 1, 0x05, 8); // CLIJ 1,5,8: equal
    rb(&mut a, 0xF6, 1, 2, 8); //  CRB 1,2,8
    rb(&mut a, 0xF6, 1, 3, 2); //  CRB 1,3,2: not taken
    rb(&mut a, 0xF7, 4, 1, 2); //  CLRB 4,1,2: high
    ib(&mut a, 0xFE, 1, 0x05, 8); // CIB 1,5,8
    ib(&mut a, 0xFE, 4, 0xFF, 8); // CIB 4,-1,8: equal
    ib(&mut a, 0xFF, 4, 0xFF, 2); // CLIB 4,255,2: high
    ib(&mut a, 0xFF, 1, 0x06, 2); // CLIB 1,6,2: not taken
    a.put(&[0xB9, 0x72, 0x80, 0x13]); //             CRT 1,3,8: no trap
    a.put(&[0xB9, 0x73, 0x20, 0x14]); //             CLRT 1,4,2: none
    a.put(&[0xEC, 0x10, 0x00, 0x07, 0x80, 0x72]); // CIT 1,7,8: none
    a.put(&[0xEC, 0x10, 0xFF, 0xFF, 0x20, 0x73]); // CLFIT 1,X'FFFF',2
    rl(&mut a, 0xC4, 5, 0xD, NEAR); //      LRL 5: X'8001FFFE'
    rl(&mut a, 0xC4, 6, 0x5, NEAR); //      LHRL 6: X'FFFF8001'
    rl(&mut a, 0xC4, 7, 0x2, NEAR + 2); //  LLHRL 7: X'0000FFFE'
    rl(&mut a, 0xC4, 5, 0xF, NEAR + 8); //  STRL 5
    rl(&mut a, 0xC4, 7, 0x7, NEAR + 12); // STHRL 7
    rl(&mut a, 0xC6, 1, 0xD, NEAR + 4); //  CRL 1: equal
    rl(&mut a, 0xC6, 5, 0xD, NEAR + 4); //  CRL 5: low
    rl(&mut a, 0xC6, 5, 0xF, NEAR + 4); //  CLRL 5: high
    rl(&mut a, 0xC6, 6, 0x5, NEAR); //      CHRL 6: equal
    rl(&mut a, 0xC6, 7, 0x7, NEAR + 2); //  CLHRL 7: equal
    rl(&mut a, 0xC6, 6, 0x7, NEAR + 2); //  CLHRL 6: high
    rl(&mut a, 0xC6, 1, 0x2, NEAR); //      PFDRL 1
    a.put(&y(0x36, 2, 0)); //               PFD 2,0(,13)
    a.put(&[0x41, 0x70, 0x00, 0x06]); //    LA 7,6
    a.put(&[0xC2, 0x71, 0x00, 0x01, 0x86, 0xA0]); // MSFI 7,100000
    a.put(&y(0x7C, 7, -4)); //              MHY 7,-4(,13): by -2
    a.put(&y(0x5C, 6, -8)); //              MFY 6,-8(,13): by 3
    sil(&mut a, 0x44, 0, 0x1234); // MVHHI 0(13),X'1234'
    sil(&mut a, 0x4C, 4, 0xFFFE); // MVHI 4(13),-2
    sil(&mut a, 0x48, 8, 0xFFFD); // MVGHI 8(13),-3
    sil(&mut a, 0x54, 0, 0x1234); // CHHSI: equal
    sil(&mut a, 0x5C, 4, 0xFFFF); // CHSI 4(13),-1: low
    sil(&mut a, 0x58, 8, 0xFFFC); // CGHSI 8(13),-4: high
    sil(&mut a, 0x55, 0, 0x1235); // CLHHSI: low
    sil(&mut a, 0x5D, 4, 0xFFFE); // CLFHSI: high
    sil(&mut a, 0x59, 8, 0xFFFD); // CLGHSI: high
    a.put(&siy(0x6A, 0x01, 13, 16)); // ASI 16(13),1: X'7FFFFFFF'
    a.put(&siy(0x6A, 0xFF, 13, 16)); // ASI 16(13),-1
    a.put(&siy(0x6E, 0x01, 13, 20)); // ALSI 20(13),1: zero, a carry
    a.put(&siy(0x6E, 0xFF, 13, 20)); // ALSI 20(13),-1: no carry
    a.put(&siy(0x7A, 0x01, 13, 24)); // AGSI 24(13),1: into the left word
    a.put(&siy(0x7A, 0x80, 13, 24)); // AGSI 24(13),-128
    a.put(&siy(0x7E, 0x01, 13, 32)); // ALGSI 32(13),1: zero, a carry
    a.put(&siy(0x7E, 0xFF, 14, -0xFE0)); // ALGSI -X'FE0'(14),-1
    rl(&mut a, 0xC6, 0, 0x0, NEAR + 0x10); // EXRL 0 of LA 10,X'123'
    a.put(&[0x41, 0x50, 0x00, 0xB0]); //       LA 5,X'B0'
    rl(&mut a, 0xC6, 5, 0x0, NEAR + 0x14); // EXRL 5 of LA 0,X'321': LA 11
    rl(&mut a, 0xC6, 0, 0x0, NEAR + 0x18); // EXRL 0 of CRJ 1,2,8
    a.put(&COUNT);
    let after = a.here();
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); // EX 0,X'DF0': ASI 16(13),1
    a.put(&[0x44, 0x00, 0x0D, 0xF8]); // EX 0,X'DF8': LRL 8
    // The fixed-point-overflow mask on: X'7FFFFFFF' and 1 overflow.
    a.program_new_psw(0xE00);
    l(&mut a, 0, 3);
    a.put(&[0x04, 0x00]); //              SPM 0
    a.put(&siy(0x6A, 0x01, 13, 16)); //   ASI 16(13),1
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    // AP of two bytes without a sign.
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&[0xFA, 0x00, 0x0D, 0x80, 0x0D, 0x81]);
    // LRL off a word boundary.
    let mut c = Code::at(0x1700);
    c.program_new_psw(0xE10);
    rl(&mut c, 0xC4, 1, 0xD, NEAR + 2);
    // EXECUTE RELATIVE LONG of itself.
    let mut d = Code::at(0x1800);
    d.program_new_psw(0xE18);
    d.put(&[0xC6, 0x00, 0x00, 0x00, 0x00, 0x00]);
    // The trap: 5 is 5.
    let mut e = Code::at(0x1900);
    e.program_new_psw(0xE20);
    e.put(&[0xB9, 0x72, 0x80, 0x12]); // CRT 1,2,8
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let ec_psw = |address: u32| -> Vec<u8> {
        let a = address.to_be_bytes();
        vec![0x00, 0x08, 0, 0, 0, a[1], a[2], a[3]]
    };
    // The targets of EXECUTE RELATIVE LONG: LA 10,X'123', LA 0,X'321',
    // and CRJ 1,2,8 to the instruction after the count.
    let mut near = words(&[0x8001_FFFE, 5, 0, 0, 0x41A0_0123, 0x4100_0321]);
    let back = (((i64::from(after) - i64::from(NEAR + 0x18)) / 2) as i16).to_be_bytes();
    near.extend_from_slice(&[0xEC, 0x12, back[0], back[1], 0x80, 0x76]);
    // LRL 8 with its operand at NEAR + 4, counted from X'DF8'.
    let mut by_execute = Code::at(0x0DF8);
    rl(&mut by_execute, 0xC4, 8, 0xD, NEAR + 4);
    let mut p = Program::new(
        "general instructions extension",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            e.part(),
            (0x1A00, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0DF0, siy(0x6A, 0x01, 13, 16).to_vec()),
            by_execute.part(),
            (0x0E00, ec_psw(0x1600)),
            (0x0E08, ec_psw(0x1700)),
            (0x0E10, ec_psw(0x1800)),
            (0x0E18, ec_psw(0x1900)),
            (0x0E20, ec_psw(0x1A00)),
            (0x0F00, WAIT_PASSED.to_vec()),
            (u64::from(NEAR), near),
            (0x3FF8, words(&[3, 0xFFFE_0000])),
            (
                0x4010,
                words(&[
                    0x7FFF_FFFE,
                    0xFFFF_FFFF,
                    0,
                    0xFFFF_FFFF,
                    0xFFFF_FFFF,
                    0xFFFF_FFFF,
                ]),
            ),
        ],
    );
    p.start_psw = [0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];
    p.facilities = vec![
        "general-instructions-extension",
        "execute-extensions",
        "long-displacement",
    ];
    p
}

/// Nine instructions beyond S/370 as a program uses them, each again
/// while it ends with condition code 3: MVCLE that fills and that copies
/// with padding, CLCLE that finds them equal and unequal with the
/// padding byte, MVST, CLST and SRST on a string of 2544 bytes, CKSM
/// over 6147 bytes, TRE with and without its test byte, CUTFU and CUUTF
/// there and back, MVCLE by EXECUTE, and three exceptions: specification
/// for general register 0 and for an odd register, and addressing where
/// SRST leaves storage.
fn storage_instructions() -> Program {
    const CONSTANTS: [u32; 24] = [
        0x0000_1000, //  0 the base of the branches
        0xAB00_4010, //  1 an area, with ones in bits 0-7
        0x0000_2345, //  2 its length
        0x0000_8008, //  3 a second area
        0x0000_1800, //  4 its length
        0x0000_4010, //  5 the first area
        0x0000_1000, //  6 a part of it
        0x0000_4000, //  7 a base
        0x0000_9900, //  8 a third area, for the string
        0x0000_A000, //  9 a base
        0x0000_5000, // 10 an end for SRST
        0x0000_1803, // 11 CKSM's length
        0x0000_0900, // 12 TRE's length
        0x0000_2000, // 13 TRE's table
        0x0000_8F00, // 14 where the second TRE begins
        0x0000_0200, // 15 its length
        0x0000_B000, // 16 Unicode
        0x0000_0100, // 17 the room for it
        0x0000_0E80, // 18 UTF-8 text
        0x0000_0014, // 19 its length
        0x0000_B100, // 20 UTF-8 again
        0x0000_C010, // 21 the area of the MVCLE by EXECUTE
        0x0000_1234, // 22 its length
        0x000F_FF00, // 23 256 bytes before the end of storage
    ];
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    let mut a = Code::at(0x1000);
    l(&mut a, 15, 0);
    // MVCLE: 9029 bytes of padding X'5C'.
    l(&mut a, 2, 1);
    l(&mut a, 3, 2);
    a.put(&[0x1B, 0x44, 0x1B, 0x55]); //       SR 4,4; SR 5,5
    a.until_done([0xA8, 0x24, 0x00, 0x5C]); // MVCLE 2,4,X'5C'
    // MVCLE: 4096 of them to a second area of 6144, padding X'40'.
    l(&mut a, 6, 3);
    l(&mut a, 7, 4);
    l(&mut a, 8, 5);
    l(&mut a, 9, 6);
    a.until_done([0xA8, 0x68, 0x00, 0x40]); // MVCLE 6,8,X'40'
    // CLCLE: the first area against 4096 bytes of the second and
    // padding X'5C': equal. With padding X'40': high.
    for pad in [0x5C, 0x40] {
        l(&mut a, 2, 5);
        l(&mut a, 3, 2);
        l(&mut a, 4, 3);
        l(&mut a, 5, 6);
        a.until_done([0xA9, 0x24, 0x00, pad]); // CLCLE 2,4,pad
    }
    // A string: the first area to a zero at X'4A00'. MVST copies it.
    l(&mut a, 10, 7);
    a.put(&[0x92, 0x00, 0xAA, 0x00]); //       MVI X'A00'(10),0
    a.put(&[0x1B, 0x00]); //                   SR 0,0
    l(&mut a, 1, 8);
    l(&mut a, 2, 5);
    a.until_done([0xB2, 0x55, 0x00, 0x12]); // MVST 1,2
    // CLST: the copy is equal; with one byte lower in it, low.
    l(&mut a, 1, 8);
    l(&mut a, 2, 5);
    a.until_done([0xB2, 0x5D, 0x00, 0x12]); // CLST 1,2
    l(&mut a, 11, 9);
    a.put(&[0x92, 0x5B, 0xB1, 0x00]); //       MVI X'100'(11),X'5B'
    l(&mut a, 1, 8);
    l(&mut a, 2, 5);
    a.until_done([0xB2, 0x5D, 0x00, 0x12]); // CLST 1,2
    // SRST finds the zero; X'FF' is not there before it.
    l(&mut a, 1, 10);
    l(&mut a, 2, 5);
    a.until_done([0xB2, 0x5E, 0x00, 0x12]); // SRST 1,2
    a.put(&[0x41, 0x00, 0x00, 0xFF]); //       LA 0,X'FF'
    l(&mut a, 2, 5);
    a.until_done([0xB2, 0x5E, 0x00, 0x12]); // SRST 1,2
    // CKSM over the second area and three bytes more.
    a.put(&[0x1B, 0x11]); //                   SR 1,1
    l(&mut a, 2, 3);
    l(&mut a, 3, 11);
    a.until_done([0xB2, 0x41, 0x00, 0x12]); // CKSM 1,2
    // TRE: 2304 bytes without the test byte X'40'; then on to it.
    a.put(&[0x41, 0x00, 0x00, 0x40]); //       LA 0,X'40'
    l(&mut a, 2, 3);
    l(&mut a, 3, 12);
    l(&mut a, 4, 13);
    a.until_done([0xB2, 0xA5, 0x00, 0x24]); // TRE 2,4
    l(&mut a, 2, 14);
    l(&mut a, 3, 15);
    a.until_done([0xB2, 0xA5, 0x00, 0x24]); // TRE 2,4
    // CUTFU: twenty bytes of UTF-8 to Unicode, and CUUTF back; CLCLE
    // finds the text again.
    l(&mut a, 2, 16);
    l(&mut a, 3, 17);
    l(&mut a, 4, 18);
    l(&mut a, 5, 19);
    a.until_done([0xB2, 0xA7, 0x00, 0x24]); // CUTFU 2,4
    l(&mut a, 6, 20);
    l(&mut a, 7, 17);
    l(&mut a, 8, 16);
    l(&mut a, 9, 17);
    a.put(&[0x1B, 0x93]); //                   SR 9,3: the bytes stored
    a.until_done([0xB2, 0xA6, 0x00, 0x68]); // CUUTF 6,8
    l(&mut a, 2, 20);
    l(&mut a, 3, 17);
    a.put(&[0x1B, 0x37]); //                   SR 3,7
    l(&mut a, 4, 18);
    l(&mut a, 5, 19);
    a.until_done([0xA9, 0x24, 0x00, 0x00]); // CLCLE 2,4,0
    // CUTFU: a byte that begins no character.
    l(&mut a, 2, 16);
    l(&mut a, 3, 17);
    l(&mut a, 4, 18);
    a.put(&[0x41, 0x40, 0x40, 0x20]); //       LA 4,X'20'(,4)
    a.put(&[0x41, 0x50, 0x00, 0x03]); //       LA 5,3
    a.put(&[0xB2, 0xA7, 0x10, 0x24]); //       CUTFU 2,4 with a one where M3 is
    // MVCLE by EXECUTE: the branch goes back to EXECUTE.
    l(&mut a, 2, 21);
    l(&mut a, 3, 22);
    l(&mut a, 4, 5);
    l(&mut a, 5, 22);
    a.until_done([0x44, 0x00, 0x0D, 0xF0]); // EX 0,X'DF0'
    // General register 0 with a one in bits 0-23.
    a.program_new_psw(0xE00);
    l(&mut a, 0, 6);
    a.put(&[0xB2, 0x5D, 0x00, 0x12]); //       CLST 1,2
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&[0xA8, 0x34, 0x00, 0x00]); //       MVCLE 3,4,0
    let mut c = Code::at(0x1700);
    c.program_new_psw(0xE10);
    c.put(&[0x41, 0x00, 0x00, 0xFF]); //       LA 0,X'FF'
    c.put(&[0x1B, 0x11]); //                   SR 1,1
    l(&mut c, 2, 23);
    c.until_done([0xB2, 0x5E, 0x00, 0x12]); // SRST 1,2: to the end, and on
    let table: Vec<u8> = (0..=255u8).map(|b| !b).collect();
    let text = "Größe: 10 € 😀".as_bytes().to_vec();
    assert_eq!(text.len(), 0x14);
    let mut p = Program::new(
        "storage instructions",
        vec![
            a.part(),
            b.part(),
            c.part(),
            (0x1800, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (
                0x0D00,
                CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect(),
            ),
            (0x0DF0, vec![0xA8, 0x24, 0x00, 0x00]), // MVCLE 2,4,0
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1800)),
            (0x0E80, text),
            (0x0EA0, vec![0x41, 0xBF, 0x42]),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x2000, table),
        ],
    );
    p.facilities = vec![
        "string-instruction",
        "compare-and-move-extended",
        "checksum",
        "extended-translation-1",
    ];
    p
}

/// IPM and DXR as Hercules has them without its option, on the oracle of
/// the other programs: the program mask and condition code inserted, a
/// quotient, and DXR with a register that is no extended pair, which is a
/// specification exception as in 370-XA.
fn ipm_and_dxr() -> Program {
    let mut p = Program::new(
        "ipm and dxr",
        vec![
            (
                0x1000,
                vec![
                    0x58, 0x30, 0x0D, 0x10, // L    3,X'D10'      X'2B000000'
                    0x04, 0x30, //             SPM  3
                    0x58, 0xA0, 0x0D, 0x14, // L    10,X'D14'     X'FFFFFFFF'
                    0xB2, 0x22, 0xFF, 0xAF, // IPM  10            X'2BFFFFFF'
                    0x68, 0x00, 0x0D, 0x80, // LD   0,X'D80'      1
                    0x68, 0x20, 0x0D, 0x88, // LD   2,X'D88'
                    0x68, 0x40, 0x0D, 0x90, // LD   4,X'D90'      3
                    0x68, 0x60, 0x0D, 0x98, // LD   6,X'D98'
                    0xB2, 0x2D, 0x00, 0x04, // DXR  0,4           1/3
                    0xB2, 0x2D, 0x00, 0x40, // DXR  4,0           9
                    0xB2, 0x2D, 0x00, 0x01, // DXR  0,1           specification
                ],
            ),
            (0x0D10, vec![0x2B, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]),
            (
                0x0D80,
                [
                    0x4110_0000_0000_0000u64,
                    0x3300_0000_0000_0000,
                    0x4130_0000_0000_0000,
                    0x3300_0000_0000_0000,
                ]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect(),
            ),
            (0x0068, WAIT_PROGRAM_CHECK.to_vec()),
        ],
    );
    p.facilities = vec!["hercules-ipm-dxr"];
    p
}

/// Extended-translation facility 3 and the parsing-enhancement
/// facility: CU14 with characters of one to four bytes, an invalid one
/// and a first operand that is full; CU24 with a low surrogate alone,
/// a pair and half a pair; CU42 and CU41 with a character of each size
/// and an invalid one; SRSTU found, not found and with an odd end;
/// TRTR with its three condition codes and by EXECUTE; TRTE with
/// function codes of one and two bytes, characters of two bytes and
/// the L bit; TRTRE; both through the end of a block of 2K bytes,
/// which ends an execution. Then what is refused: an odd register, a
/// search character with bits beside it, an odd length for characters
/// of two bytes, a table, a first operand and an operand beyond the
/// storage.
///
/// Not what Hercules does otherwise than the manual: CU41 with a
/// character of two bytes or of X'DC00' to X'DCFF', CU24 with a pair
/// whose halves differ in their low ten bits (H65), a table off a
/// doubleword boundary, a length of zero (H67).
fn extended_translation_3() -> Program {
    const CONSTANTS: [u32; 17] = [
        0x0000_2000, // 0 UTF-8 text
        0x0000_3000, // 1 the first operand
        0x0000_2100, // 2 a string of two-byte characters
        0x0000_2200, // 3 arguments X'30' to X'3F'
        0x0000_4000, // 4 a table: X'38' has the function byte X'22'
        0x0000_4100, // 5 a table of zeros
        0x0000_4200, // 6 a table of function codes of two bytes
        0x00F0_0000, // 7 an address beyond the storage
        0x0001_0043, // 8 a search character with a bit beside it
        0x0000_27F0, // 9 sixteen bytes before the end of a block
        0x0000_280F, // 10 sixteen bytes behind it, from the right
        0x0000_2040, // 11 UTF-16 text
        0x0000_2080, // 12 UTF-32 text for CU42
        0x0000_20C0, // 13 UTF-32 text for CU41
        0x0000_220F, // 14 the rightmost argument
        0x0000_5000, // 15 a table for characters of two bytes
        0x0000_1000, // 16 the base of the branches
    ];
    const CU14: u8 = 0xB0;
    const CU24: u8 = 0xB1;
    const CU41: u8 = 0xB2;
    const CU42: u8 = 0xB3;
    const TRTRE: u8 = 0xBD;
    const SRSTU: u8 = 0xBE;
    const TRTE: u8 = 0xBF;
    let l = |c: &mut Code, r: u8, k: u8| c.put(&[0x58, r << 4, 0x0D, 4 * k]);
    let la = |c: &mut Code, r: u8, v: u16| c.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
    let rre = |op: u8, m3: u8, r1: u8, r2: u8| [0xB9, op, m3 << 4, r1 << 4 | r2];
    // The first operand at X'3000' with X'40' bytes, the second where
    // the constant says with `n` bytes.
    let pairs = |c: &mut Code, source: u8, n: u16| {
        l(c, 2, 1);
        la(c, 3, 0x40);
        l(c, 4, source);
        la(c, 5, n);
    };
    let trtr = |l: u8| [0xD0, l, 0x60, 0x0F, 0x70, 0x00];
    // TRTE or TRTRE 2,4 with the table of constant `table`, the first
    // operand at constant `at` with `n` bytes.
    let test = |c: &mut Code, table: u8, at: u8, n: u16| {
        l(c, 1, table);
        l(c, 2, at);
        la(c, 3, n);
    };
    let mut a = Code::at(0x1000);
    l(&mut a, 15, 16);
    // CU14: four characters; then one and an invalid one; then one for
    // which there is room and one for which there is not.
    pairs(&mut a, 0, 10);
    a.put(&rre(CU14, 0, 2, 4));
    la(&mut a, 5, 3);
    a.put(&rre(CU14, 1, 2, 4)); //                       M3 is ignored
    a.put(&[0x41, 0x40, 0x40, 0x01]); //                 LA 4,1(4)
    la(&mut a, 5, 2);
    la(&mut a, 3, 7);
    a.put(&rre(CU14, 0, 2, 4));
    // CU24: two characters, a low surrogate alone, a pair, half a pair.
    pairs(&mut a, 11, 12);
    a.put(&rre(CU24, 0, 2, 4));
    // CU42 and CU41: a character of each size, then an invalid one.
    pairs(&mut a, 12, 16);
    a.put(&rre(CU42, 0, 2, 4));
    pairs(&mut a, 13, 24);
    a.put(&rre(CU41, 0, 2, 4));
    // SRSTU: found, not found, and with an odd end.
    l(&mut a, 7, 2);
    la(&mut a, 0, 0x43);
    a.put(&[0x41, 0x60, 0x70, 0x06]); //                 LA 6,6(7)
    a.put(&rre(SRSTU, 0, 6, 7));
    la(&mut a, 0, 0x46);
    a.put(&[0x41, 0x60, 0x70, 0x06]);
    a.put(&rre(SRSTU, 0, 6, 7));
    la(&mut a, 0, 0x43);
    a.put(&[0x41, 0x60, 0x70, 0x05]); //                 LA 6,5(7)
    a.put(&rre(SRSTU, 0, 6, 7));
    // TRTR: a function byte in the middle, at the leftmost byte, none;
    // and by EXECUTE with the length from register 9.
    l(&mut a, 6, 3);
    l(&mut a, 7, 4);
    a.put(&trtr(15));
    a.put(&trtr(7));
    l(&mut a, 7, 5);
    a.put(&trtr(15));
    l(&mut a, 7, 4);
    la(&mut a, 9, 15);
    a.put(&[0x44, 0x90, 0x0D, 0xE0]); //                 EX 9,X'DE0'
    // TRTE: a function code of one byte, none, one of two bytes,
    // characters of two bytes, and those above 255 left out.
    test(&mut a, 4, 3, 16);
    a.put(&rre(TRTE, 0, 2, 4));
    test(&mut a, 5, 3, 16);
    a.put(&rre(TRTE, 0, 2, 4));
    test(&mut a, 6, 3, 16);
    a.put(&rre(TRTE, 4, 2, 4));
    test(&mut a, 15, 3, 16);
    a.put(&rre(TRTE, 8, 2, 4));
    test(&mut a, 15, 3, 16);
    a.put(&rre(TRTE, 10, 2, 4));
    // TRTRE from the rightmost argument.
    test(&mut a, 4, 14, 16);
    a.put(&rre(TRTRE, 0, 2, 4));
    // Through the end of a block of 2K bytes: condition code 3 there.
    test(&mut a, 5, 9, 0x20);
    a.until_done(rre(TRTE, 0, 2, 4));
    test(&mut a, 5, 10, 0x20);
    a.until_done(rre(TRTRE, 0, 2, 4));
    // An odd register.
    a.program_new_psw(0xE00);
    a.put(&rre(CU14, 0, 3, 4));
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    // Bits 0-15 of general register 0.
    let mut b = Code::at(0x1400);
    l(&mut b, 0, 8);
    b.program_new_psw(0xE08);
    b.put(&rre(SRSTU, 0, 6, 7));
    // Characters of two bytes and an odd length.
    let mut c = Code::at(0x1500);
    test(&mut c, 4, 3, 15);
    c.program_new_psw(0xE10);
    c.put(&rre(TRTE, 8, 2, 4));
    // The table beyond the storage.
    let mut d = Code::at(0x1600);
    test(&mut d, 7, 3, 16);
    d.program_new_psw(0xE18);
    d.put(&rre(TRTE, 0, 2, 4));
    // The first operand of a conversion beyond the storage.
    let mut e = Code::at(0x1700);
    pairs(&mut e, 12, 4);
    l(&mut e, 2, 7);
    e.program_new_psw(0xE20);
    e.put(&rre(CU42, 0, 2, 4));
    // TRTR's first operand beyond the storage.
    let mut f = Code::at(0x1800);
    l(&mut f, 6, 7);
    l(&mut f, 7, 4);
    f.program_new_psw(0xE28);
    f.put(&trtr(15));
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let halves = |h: &[u16]| -> Vec<u8> { h.iter().flat_map(|h| h.to_be_bytes()).collect() };
    let mut p = Program::new(
        "extended translation 3",
        vec![
            a.part(),
            b.part(),
            c.part(),
            d.part(),
            e.part(),
            f.part(),
            (0x1900, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, words(&CONSTANTS)),
            (0x0DE0, trtr(0).to_vec()),
            (
                0x2000,
                vec![
                    0x41, 0xC3, 0xA4, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80, // four
                    0x41, 0x80, // one, and an invalid first byte
                    0x42, 0x43,
                ],
            ),
            (
                0x2040,
                halves(&[0x0041, 0xD7FF, 0xDC00, 0xD841, 0xDC41, 0xD800]),
            ),
            (0x2080, words(&[0x41, 0xDC00, 0x1_0441, 0xD800])),
            (
                0x20C0,
                words(&[0x41, 0x800, 0xFFFF, 0x1_0441, 0xDFFF, 0x11_0000]),
            ),
            (0x2100, halves(&[0x41, 0x42, 0x43])),
            (0x2200, (0x30..0x40).collect()),
            (0x3000, vec![0xEE; 0x40]),
            (0x4038, vec![0x22]),
            (0x4270, vec![0x12, 0x34]),
            (0x8839, vec![0x55]),
            (0x0E00, bc_psw(0x1400)),
            (0x0E08, bc_psw(0x1500)),
            (0x0E10, bc_psw(0x1600)),
            (0x0E18, bc_psw(0x1700)),
            (0x0E20, bc_psw(0x1800)),
            (0x0E28, bc_psw(0x1900)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["extended-translation-3", "parsing-enhancement"];
    p
}

/// ESA/390's square-root facility as a program uses it: SQDR and SQER
/// of numbers whose roots round up and down, of zeros with a
/// characteristic and with a sign, of unnormalized numbers and of the
/// ends of the range; a register as its own operand; by EXECUTE; then
/// an operand less than zero for each, and one by EXECUTE (the
/// HFP-square-root exception, code X'1D'). The registers are 0, 2, 4
/// and 6: the others come with the basic floating-point extensions,
/// and are in the program of [`additional_registers`].
fn square_root() -> Program {
    const NUMBERS: [u64; 16] = [
        0x4120_0000_0000_0000, // 2: the long root rounds up
        0x4130_0000_0000_0000, // 3: the short root rounds up
        0x4150_0000_0000_0000, // 5: a carry
        0x4140_0000_0000_0000, // 4
        0x4210_0000_0000_0000, // 16, an even characteristic
        0x3F10_0000_0000_0000, // 1/256
        0x4500_0000_0000_0000, // zero with a characteristic
        0xC500_0000_0000_0000, // and with a sign
        0x4204_0000_0000_0000, // 4, unnormalized
        0x4E00_0000_0000_0004, // 4, unnormalized by 13 digits: zero when short
        0x7FFF_FFFF_FFFF_FFFF, // the largest
        0x0000_0000_0000_0001, // the smallest
        0x0010_0000_0000_0000, // the smallest normalized
        0x41FF_FFFF_FFFF_FFFF, // all ones with an odd characteristic
        0x40FF_FFFF_FFFF_FFFF, // and with an even one
        0x4140_0000_FFFF_FFFF, // a right half that the short form ignores
    ];
    const NEGATIVE: u8 = 16;
    const SQDR: u8 = 0x44;
    const SQER: u8 = 0x45;
    // LD r,number k
    let ld = |c: &mut Code, r: u8, k: u8| c.put(&[0x68, r << 4, 0x0D, 8 * k]);
    let rre = |op: u8, r1: u8, r2: u8| [0xB2, op, 0x00, r1 << 4 | r2];
    let mut a = Code::at(0x1000);
    for k in 0..NUMBERS.len() as u8 {
        ld(&mut a, 0, k);
        a.put(&rre(SQDR, 2, 0));
        a.put(&rre(SQER, 4, 0));
    }
    // A register is its own operand.
    ld(&mut a, 6, 0);
    a.put(&rre(SQDR, 6, 6));
    ld(&mut a, 6, 1);
    a.put(&rre(SQER, 6, 6));
    // By EXECUTE: SQDR 4,2, and with X'01' from register 9 SQER 4,2.
    a.put(&[0x41, 0x90, 0x00, 0x01]); //                 LA 9,1
    a.put(&[0x44, 0x00, 0x0D, 0xE0]); //                 EX 0,X'DE0'
    a.put(&[0x44, 0x90, 0x0D, 0xE0]); //                 EX 9,X'DE0'
    // An operand less than zero: long, short, and by EXECUTE.
    ld(&mut a, 0, NEGATIVE);
    a.program_new_psw(0xE00);
    a.put(&rre(SQDR, 2, 0));
    assert!(a.here() <= 0x1600, "{:X}", a.here());
    let mut b = Code::at(0x1600);
    b.program_new_psw(0xE08);
    b.put(&rre(SQER, 4, 0));
    let mut c = Code::at(0x1700);
    ld(&mut c, 2, NEGATIVE);
    c.program_new_psw(0xE10);
    c.put(&[0x44, 0x00, 0x0D, 0xE0]); //                 EX 0,X'DE0'
    let mut numbers: Vec<u8> = NUMBERS.iter().flat_map(|n| n.to_be_bytes()).collect();
    numbers.extend_from_slice(&0xC140_0000_0000_0000u64.to_be_bytes());
    let mut p = Program::new(
        "square root",
        vec![
            a.part(),
            b.part(),
            c.part(),
            (0x1800, vec![0x82, 0x00, 0x0F, 0x00]), // LPSW X'F00'
            (0x0D00, numbers),
            (0x0DE0, rre(SQDR, 4, 2).to_vec()),
            (0x0E00, bc_psw(0x1600)),
            (0x0E08, bc_psw(0x1700)),
            (0x0E10, bc_psw(0x1800)),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["square-root"];
    p
}

/// ESA/390's basic floating-point extensions: the twelve additional
/// floating-point registers and the AFP-register-control bit, bit 13
/// of control register 0. The state that the oracle shows has S/370's
/// four registers only, so the program loads every register by an
/// instruction and stores it by one: the stores are what is compared.
///
/// In the BC mode and without the bit, an additional register is a
/// data exception, and nothing is stored at 144-147. With the bit, set
/// by LCTL: each of the sixteen is loaded and stored; short loads; the
/// extended operands in the pairs 1/3, 5/7, 8/10, 9/11, 12/14 and 13/15
/// (AXR, MXR, DXR, LRDR, MXDR, MXD, SXR); long and short arithmetic,
/// the square roots; a register that is no pair as an extended operand
/// (specification exception). In the EC mode and without the bit again:
/// the data-exception code 1 at 144-147, by EXECUTE too, and before the
/// storage operand is reached; a decimal data exception stores the code
/// zero there, with the bit zero and with it one. Last, SIGNAL PROCESSOR
/// store extended status at address (X'11'), which the facility brings:
/// to the CPU itself, which is not stopped (incorrect state, cc 1), and
/// to a CPU 1 that the configuration does not have (cc 3).
fn additional_registers() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    // Register r has the number r + 1, with digits to its right that
    // tell the registers apart in both halves.
    let number = |r: u64| {
        let whole = if r < 15 {
            0x4100_0000_0000_0000 | (r + 1) << 52
        } else {
            0x4210_0000_0000_0000
        };
        whole | 0x0000_0123_4567_8900 | r
    };
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    let rr = |op: u8, r1: u8, r2: u8| [op, r1 << 4 | r2];
    let rre = |op: u8, r1: u8, r2: u8| [0xB2, op, 0x00, r1 << 4 | r2];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    // STD r into the next place of the output.
    let mut std = |a: &mut Code, r: u8| {
        a.put(&rx(0x60, r, out));
        out += 8;
    };
    // An instruction that ends with a program interruption: the new
    // PSW leads to the instruction after it, in the mode `ec`.
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };

    // The BC mode, the bit zero.
    fault(&mut a, &rr(0x28, 1, 0), false); //              LDR 1,0
    fault(&mut a, &rx(0x60, 9, OUT + 0x1F8), false); //     STD 9,...
    fault(&mut a, &rre(0x44, 0, 15), false); //            SQDR 0,15
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    for r in 0..16u8 {
        a.put(&rx(0x68, r, NUMBERS + 8 * u32::from(r))); // LD r,number r
    }
    for r in 0..16u8 {
        std(&mut a, r);
    }
    // Short loads: the left half, the right half stays.
    a.put(&rx(0x78, 9, NUMBERS + 0x18)); //                LE 9,number 3
    a.put(&rx(0x70, 9, OUT + 0x1F0)); //                    STE 9,...
    a.put(&rr(0x38, 13, 9)); //                            LER 13,9
    a.put(&rr(0x38, 2, 15)); //                            LER 2,15
    a.put(&rr(0x28, 15, 1)); //                            LDR 15,1
    a.put(&rr(0x28, 4, 10)); //                            LDR 4,10
    for r in [9, 13, 2, 15, 4] {
        std(&mut a, r);
    }
    // Extended operands in the pairs.
    a.put(&rr(0x36, 1, 5)); //                             AXR 1,5
    a.put(&rr(0x26, 8, 12)); //                            MXR 8,12
    a.put(&rre(0x2D, 9, 13)); //                           DXR 9,13
    for r in [1, 3, 8, 10, 9, 11] {
        std(&mut a, r);
    }
    // LRDR of an operand whose bits 71 and 72 are equal: the oracle
    // rounds by the one, the manual by the other (H7). MXDR's
    // low-order part is in register R1 + 1 on the oracle and not in
    // R1 + 2 (H6): neither is stored, and both are loaded again.
    a.put(&rx(0x68, 9, NUMBERS + 0x48)); //                LD 9,number 9
    a.put(&rx(0x68, 11, NUMBERS + 0x58)); //               LD 11,number 11
    a.put(&rr(0x25, 15, 9)); //                            LRDR 15,9
    std(&mut a, 15);
    a.put(&rr(0x27, 13, 7)); //                            MXDR 13,7
    std(&mut a, 13);
    a.put(&rx(0x68, 14, NUMBERS + 0x70)); //               LD 14,number 14
    a.put(&rx(0x68, 15, NUMBERS + 0x78)); //               LD 15,number 15
    a.put(&rx(0x67, 5, NUMBERS + 0x10)); //                MXD 5,number 2
    a.put(&rr(0x37, 12, 1)); //                            SXR 12,1
    for r in [5, 7, 12, 14] {
        std(&mut a, r);
    }
    // Long and short operands in any register.
    a.put(&rr(0x2A, 1, 8)); //                             ADR 1,8
    a.put(&rr(0x2C, 9, 3)); //                             MDR 9,3
    a.put(&rr(0x2D, 11, 15)); //                           DDR 11,15
    a.put(&rr(0x29, 7, 10)); //                            CDR 7,10
    a.put(&rr(0x3A, 14, 12)); //                           AER 14,12
    a.put(&rr(0x22, 3, 5)); //                             LTDR 3,5
    a.put(&rr(0x23, 10, 11)); //                           LCDR 10,11
    a.put(&rr(0x31, 7, 3)); //                             LNER 7,3
    a.put(&rr(0x24, 8, 9)); //                             HDR 8,9
    a.put(&rr(0x35, 14, 11)); //                           LRER 14,11
    for r in [1, 9, 11, 14, 3, 10, 7, 8] {
        std(&mut a, r);
    }
    a.put(&rre(0x44, 7, 8)); //                            SQDR 7,8
    a.put(&rre(0x45, 10, 12)); //                          SQER 10,12
    a.put(&rx(0x6A, 13, NUMBERS)); //                      AD 13,number 0
    a.put(&rx(0x7C, 11, NUMBERS + 8)); //                  ME 11,number 1
    a.put(&rx(0x79, 9, NUMBERS + 0x10)); //                CE 9,number 2
    a.put(&rx(0x7F, 15, NUMBERS + 0x28)); //               SU 15,number 5
    for r in [7, 10, 13, 11, 15] {
        std(&mut a, r);
    }
    // No pair as an extended operand.
    fault(&mut a, &rr(0x36, 3, 0), false); //              AXR 3,0
    fault(&mut a, &rx(0x67, 10, NUMBERS), false); //       MXD 10,number 0
    fault(&mut a, &rr(0x25, 1, 2), false); //              LRDR 1,2
    fault(&mut a, &rre(0x2D, 8, 15), false); //            DXR 8,15
    // The EC mode, and the bit zero again.
    a.put(&[0x82, 0x00, 0x0F, 0x08]); //                   LPSW X'F08'
    let ec = a.here().to_be_bytes();
    a.put(&[0xB7, 0x00, 0x0D, 0xF4]); //                   LCTL 0,0,X'DF4'
    fault(&mut a, &rx(0x68, 8, NUMBERS), true); //         LD 8,number 0
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xE0], true); //     EX 0,X'DE0'
    a.put(&[0x58, 0x50, 0x0D, 0xFC]); //                   L 5,X'DFC'
    fault(&mut a, &[0x6A, 0x10, 0x50, 0x00], true); //     AD 1,0(,5)
    // A decimal operand that is no number: AP X'DE8'(1),X'DE8'(1).
    let ap = [0xFA, 0x00, 0x0D, 0xE8, 0x0D, 0xE8];
    fault(&mut a, &ap, true);
    // The bit one again: the registers have what they had.
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    for r in [9, 12, 5] {
        std(&mut a, r);
    }
    fault(&mut a, &ap, true);
    // Store extended status at address, the parameter zero.
    a.put(&[0x41, 0x50, 0x00, 0x00]); //                   LA 5,0
    a.put(&[0x41, 0x60, 0x00, 0x00]); //                   LA 6,0
    a.put(&[0xAE, 0x46, 0x00, 0x11]); //                   SIGP 4,6,X'11'
    a.put(&[0x41, 0x60, 0x00, 0x01]); //                   LA 6,1
    a.put(&[0xAE, 0x46, 0x00, 0x11]); //                   SIGP 4,6,X'11'
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    assert!(out <= OUT + 0x1F0, "{out:X}");
    assert!(psws.len() <= 0x100);
    let numbers: Vec<u8> = (0..16).flat_map(|r| number(r).to_be_bytes()).collect();
    let mut p = Program::new(
        "additional registers",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (0x0DE0, rr(0x28, 1, 0).to_vec()),
            (0x0DE8, vec![0xFF]),
            // Control register 0 with the AFP-register-control bit and
            // without; an address beyond storage.
            (0x0DF0, vec![0x00, 0x04, 0x00, 0x00, 0, 0, 0, 0]),
            (0x0DFC, vec![0x00, 0xFF, 0xF0, 0x00]),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x08, 0, 0, 0, ec[1], ec[2], ec[3]]),
        ],
    );
    p.facilities = vec![
        "basic-floating-point-extensions",
        "hercules-ipm-dxr",
        "square-root",
    ];
    p
}

/// z/Architecture's floating-point-support sign-handling facility:
/// LPDFR, LNDFR, CPSDR and LCDFR. In S/370's registers, which the
/// oracle's state shows: each of six numbers (a number and its negative,
/// the zeros, all ones, a NaN of the binary floating point) with its
/// sign set to zero, set to one, inverted and copied from another
/// register, the condition code 1 before; the third byte that is no
/// field; a register as its own operand; by EXECUTE, whose R1 byte makes
/// each of the four. An additional register without the
/// AFP-register-control bit is a data exception. With the bit: through
/// the additional registers, loaded and stored by instructions. In the
/// EC mode without the bit: the data-exception code 1 at 144-147 for an
/// additional register in each of CPSDR's fields, and by EXECUTE.
fn sign_handling() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const VALUES: [u64; 6] = [
        0x4212_3456_789A_BCDE,
        0xC212_3456_789A_BCDE,
        0,
        0x8000_0000_0000_0000,
        0xFFFF_FFFF_FFFF_FFFF,
        0x7FF8_0000_0000_0001,
    ];
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    // The three loads, and CPSDR R1,R3,R2 with R3 in bits 16-19.
    let rre = |op: u8, r1: u8, r2: u8| [0xB3, op, 0x00, r1 << 4 | r2];
    let cpsdr = |r1: u8, r3: u8, r2: u8| [0xB3, 0x72, r3 << 4, r1 << 4 | r2];
    let (lpdfr, lndfr, lcdfr) = (0x70u8, 0x71u8, 0x73u8);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut std = |a: &mut Code, r: u8| {
        a.put(&rx(0x60, r, out));
        out += 8;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };

    // The BC mode, the bit zero: S/370's registers. The condition code
    // is 1 (a number less than zero is loaded and tested).
    a.put(&rx(0x68, 6, NUMBERS + 8)); //                   LD 6,number 1
    a.put(&[0x22, 0x66]); //                               LTDR 6,6
    for k in 0..VALUES.len() as u32 {
        a.put(&rx(0x68, 0, NUMBERS + 8 * k)); //           LD 0,number k
        a.put(&rre(lpdfr, 2, 0));
        a.put(&rre(lndfr, 4, 0));
        a.put(&rre(lcdfr, 2, 0));
        a.put(&cpsdr(4, 2, 0)); //                         CPSDR 4,2,0
        a.put(&cpsdr(2, 6, 4)); //                         CPSDR 2,6,4
    }
    // The bits that are no field; a register as its own operand.
    a.put(&[0xB3, lpdfr, 0xFF, 0x26]); //                  LPDFR 2,6
    a.put(&[0xB3, lndfr, 0x9F, 0x42]); //                  LNDFR 4,2
    a.put(&[0xB3, lcdfr, 0xF9, 0x44]); //                  LCDFR 4,4
    a.put(&[0xB3, 0x72, 0x6F, 0x04]); //                   CPSDR 0,6,4
    a.put(&cpsdr(6, 6, 6));
    a.put(&cpsdr(2, 2, 0));
    // By EXECUTE: R1's byte makes each of the four of X'B370'.
    for k in 0..4u8 {
        a.put(&[0x41, 0x90, 0x00, k]); //                  LA 9,k
        a.put(&[0x44, 0x90, 0x0D, 0xE0]); //               EX 9,X'DE0'
    }
    // An additional register without the bit, in the BC mode.
    fault(&mut a, &rre(lpdfr, 1, 0), false);
    fault(&mut a, &cpsdr(0, 9, 2), false);
    // With the bit: through the additional registers.
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    a.put(&rx(0x68, 9, NUMBERS)); //                       LD 9,number 0
    a.put(&rre(lcdfr, 11, 9));
    a.put(&cpsdr(13, 11, 9));
    a.put(&rre(lndfr, 1, 13));
    a.put(&rre(lpdfr, 3, 1));
    a.put(&cpsdr(15, 15, 15));
    a.put(&rx(0x68, 8, NUMBERS + 0x28)); //                LD 8,number 5
    a.put(&cpsdr(10, 1, 8));
    a.put(&rre(lcdfr, 14, 10));
    a.put(&rre(lpdfr, 5, 14));
    a.put(&rre(lndfr, 7, 5));
    a.put(&cpsdr(12, 0, 7));
    for r in [11, 13, 1, 3, 15, 10, 14, 5, 7, 12] {
        std(&mut a, r);
    }
    // The EC mode, and the bit zero again.
    a.put(&[0x82, 0x00, 0x0F, 0x08]); //                   LPSW X'F08'
    let ec = a.here().to_be_bytes();
    a.put(&[0xB7, 0x00, 0x0D, 0xF4]); //                   LCTL 0,0,X'DF4'
    fault(&mut a, &rre(lndfr, 0, 9), true);
    fault(&mut a, &rre(lcdfr, 15, 2), true);
    fault(&mut a, &cpsdr(1, 0, 2), true);
    fault(&mut a, &cpsdr(0, 8, 2), true);
    fault(&mut a, &cpsdr(0, 2, 13), true);
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xE8], true); //     EX 0,X'DE8'
    // S/370's registers need no bit in the EC mode either.
    a.put(&cpsdr(0, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    let numbers: Vec<u8> = VALUES.iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut p = Program::new(
        "sign handling",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (0x0DE0, rre(lpdfr, 4, 2).to_vec()),
            (0x0DE8, rre(lpdfr, 9, 2).to_vec()),
            (0x0DF0, vec![0x00, 0x04, 0x00, 0x00, 0, 0, 0, 0]),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x08, 0, 0, 0, ec[1], ec[2], ec[3]]),
        ],
    );
    p.facilities = vec!["basic-floating-point-extensions", "fps-sign-handling"];
    p
}

/// ESA/390's HFP multiply-add/subtract facility: MAER, MSER, MADR,
/// MSDR, MAE, MSE, MAD and MSD. In S/370's registers, which the
/// oracle's state shows: sums, differences and zeros of small numbers,
/// the condition code 1 before; factors and a first operand that are
/// not normalized; the storage forms; the short ones with other things
/// in the registers' right halves; the bits that are no field; by
/// EXECUTE. An exponent overflow by the sum's carry in the three forms;
/// an exponent underflow without the mask, a true zero, and with it, an
/// interruption; a zero with the significance mask. An additional
/// register without the AFP-register-control bit. With the bit: through
/// the additional registers, loaded and stored by instructions. In the
/// EC mode without the bit: the data-exception code 1 for an additional
/// register in each field, and an exponent overflow with the lengths of
/// both forms.
///
/// The numbers are those for which the exact result is also that of a
/// multiplication and an addition as S/370's instructions compute them,
/// which is what the oracle does (H68), and no product has a
/// characteristic beyond 127 (H69).
fn multiply_add() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const VALUES: [u64; 16] = [
        0x4110_0000_0000_0000, //  0: 1
        0x4120_0000_0000_0000, //  1: 2
        0x4130_0000_0000_0000, //  2: 3
        0x4160_0000_0000_0000, //  3: 6
        0x7FF0_0000_0000_0000, //  4: 15 * 16^62
        0x0010_0000_0000_0000, //  5: 16^-65
        0x4000_0000_0000_0001, //  6: 16^-14, not normalized
        0x4D10_0000_0000_0000, //  7: 16^12
        0x4E00_0000_0000_0001, //  8: 1, not normalized
        0x000F_0000_0000_0000, //  9: 15 * 16^-66
        0x4110_0000_DEAD_BEEF, // 10: a short 1
        0x4120_0000_1234_5678, // 11: a short 2
        0x4130_0000_9ABC_DEF0, // 12: a short 3
        0x7FF0_0000_0BAD_F00D, // 13: a short 15 * 16^62
        0x0010_0000_FFFF_FFFF, // 14: a short 16^-65
        0x0000_0000_DEAD_BEEF, // 15: a short zero
    ];
    let n = |k: u32| NUMBERS + 8 * k;
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    let ld = |r: u8, k: u32| rx(0x68, r, n(k));
    // R1,R3,R2 with R1 in bits 16-19; R1,R3,D2 with R3 in bits 8-11
    // and R1 in bits 32-35.
    let rrd = |code: u8, r1: u8, r3: u8, r2: u8| [0xB3, code, r1 << 4, r3 << 4 | r2];
    let rxf = |code: u8, r1: u8, r3: u8, k: u32| {
        [0xED, r3 << 4, (n(k) >> 8) as u8, n(k) as u8, r1 << 4, code]
    };
    let (maer, mser, madr, msdr) = (0x2Eu8, 0x2Fu8, 0x3Eu8, 0x3Fu8);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut std = |a: &mut Code, r: u8| {
        a.put(&rx(0x60, r, out));
        out += 8;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };
    // SET PROGRAM MASK from a word at X'DC0' (the exponent-underflow
    // mask), X'DC4' (the significance mask) or X'DC8' (none).
    let mask = |a: &mut Code, at: u8| {
        a.put(&[0x58, 0x10, 0x0D, at]); //                 L 1,mask
        a.put(&[0x04, 0x10]); //                           SPM 1
    };

    // The BC mode, the bit zero: S/370's registers. The condition code
    // is 1 (a number less than zero is loaded and tested).
    a.put(&ld(6, 1));
    a.put(&[0x23, 0x66]); //                               LCDR 6,6
    a.put(&ld(0, 0));
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&rrd(madr, 0, 2, 4)); //                         3 * 2 + 1
    a.put(&rrd(msdr, 0, 2, 4)); //                         3 * 2 - 7
    a.put(&rrd(madr, 0, 2, 4)); //                         3 * 2 - 1
    a.put(&ld(6, 3));
    a.put(&rrd(msdr, 6, 2, 4)); //                         3 * 2 - 6: a zero
    a.put(&ld(6, 3));
    a.put(&[0x23, 0x44]); //                               LCDR 4,4
    a.put(&rrd(madr, 6, 2, 4)); //                         3 * -2 + 6: a zero
    // Operands that are not normalized.
    a.put(&[0x2B, 0x00]); //                               SDR 0,0
    a.put(&ld(2, 6));
    a.put(&ld(4, 7));
    a.put(&rrd(madr, 0, 2, 4)); //                         16^-14 * 16^12
    a.put(&ld(0, 8));
    a.put(&ld(2, 0));
    a.put(&ld(4, 0));
    a.put(&rrd(madr, 0, 2, 4)); //                         1 * 1 + 1
    // The second operand in storage.
    a.put(&ld(0, 0));
    a.put(&ld(2, 2));
    a.put(&rxf(madr, 0, 2, 1)); //                         MAD 0,2,two
    a.put(&rxf(msdr, 0, 2, 1)); //                         MSD 0,2,two
    // The short ones: the registers' right halves stay.
    a.put(&ld(0, 10));
    a.put(&ld(2, 12));
    a.put(&ld(4, 11));
    a.put(&rrd(maer, 0, 2, 4));
    a.put(&rrd(mser, 0, 2, 4));
    a.put(&rxf(maer, 0, 2, 11)); //                        MAE 0,2,two
    a.put(&rxf(mser, 0, 2, 11)); //                        MSE 0,2,two
    // The bits that are no field; one register for all.
    a.put(&ld(0, 0));
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&[0xB3, madr, 0x0F, 0x24]); //                   MADR 0,2,4
    a.put(&[0xED, 0x20, 0x0C, 0x08, 0x0F, madr]); //       MAD 0,2,two
    a.put(&rrd(madr, 2, 2, 2)); //                         3 * 3 + 3
    // By EXECUTE.
    a.put(&ld(0, 0));
    a.put(&ld(2, 2));
    a.put(&[0x44, 0x00, 0x0D, 0xE0]); //                   EX 0,X'DE0'
    a.put(&[0x44, 0x00, 0x0D, 0xE8]); //                   EX 0,X'DE8'
    // An exponent overflow by the sum's carry: 1 * 15 * 16^62 + 15 *
    // 16^62.
    a.put(&ld(0, 4));
    a.put(&ld(2, 0));
    a.put(&ld(4, 4));
    fault(&mut a, &rrd(madr, 0, 2, 4), false);
    a.put(&ld(0, 4));
    fault(&mut a, &rxf(madr, 0, 2, 4), false);
    a.put(&ld(0, 13));
    fault(&mut a, &rrd(maer, 0, 2, 4), false);
    // An exponent underflow without the mask: a true zero.
    a.put(&[0x2B, 0x00]); //                               SDR 0,0
    a.put(&ld(2, 5));
    a.put(&ld(4, 5));
    a.put(&rrd(madr, 0, 2, 4)); //                         16^-65 * 16^-65
    a.put(&ld(0, 9));
    a.put(&ld(2, 0));
    a.put(&rrd(msdr, 0, 2, 4)); //                         16^-65 - 15 * 16^-66
    a.put(&ld(0, 15));
    a.put(&rxf(maer, 0, 4, 14)); //                        MAE 0,4,16^-65
    // With the mask: the interruption, which leaves the mask zero.
    mask(&mut a, 0xC0);
    a.put(&[0x2B, 0x00]); //                               SDR 0,0
    a.put(&ld(2, 5));
    fault(&mut a, &rrd(madr, 0, 2, 4), false);
    mask(&mut a, 0xC0);
    a.put(&ld(0, 9));
    a.put(&ld(2, 0));
    fault(&mut a, &rrd(msdr, 0, 2, 4), false);
    mask(&mut a, 0xC0);
    a.put(&ld(0, 15));
    fault(&mut a, &rxf(maer, 0, 4, 14), false);
    // A zero with the significance mask is no exception.
    mask(&mut a, 0xC4);
    a.put(&ld(6, 3));
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&rrd(msdr, 6, 2, 4));
    mask(&mut a, 0xC8);
    // An additional register without the bit, in the BC mode.
    fault(&mut a, &rrd(madr, 1, 0, 2), false);
    fault(&mut a, &rxf(mser, 0, 9, 1), false);
    // With the bit: through the additional registers.
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    a.put(&ld(9, 0));
    a.put(&ld(11, 2));
    a.put(&ld(13, 1));
    a.put(&rrd(madr, 9, 11, 13)); //                       3 * 2 + 1
    a.put(&ld(15, 3));
    a.put(&rrd(msdr, 15, 9, 13)); //                       7 * 2 - 6
    a.put(&ld(1, 0));
    a.put(&rxf(madr, 1, 9, 1)); //                         7 * 2 + 1
    a.put(&ld(8, 10));
    a.put(&ld(10, 12));
    a.put(&rrd(maer, 8, 10, 13)); //                       3 * 2 + 1
    a.put(&rxf(mser, 8, 15, 11)); //                       8 * 2 - 7
    a.put(&ld(3, 0));
    a.put(&ld(5, 2));
    a.put(&ld(7, 1));
    a.put(&rrd(mser, 3, 5, 7)); //                         3 * 2 - 1
    a.put(&rrd(madr, 12, 14, 12)); //                      0 * 0 + 0
    for r in [9, 15, 1, 8, 3, 12] {
        std(&mut a, r);
    }
    // The EC mode, and the bit zero again.
    a.put(&[0x82, 0x00, 0x0F, 0x08]); //                   LPSW X'F08'
    let ec = a.here().to_be_bytes();
    a.put(&[0xB7, 0x00, 0x0D, 0xF4]); //                   LCTL 0,0,X'DF4'
    fault(&mut a, &rrd(madr, 0, 9, 2), true);
    fault(&mut a, &rrd(mser, 1, 0, 2), true);
    fault(&mut a, &rrd(msdr, 0, 2, 15), true);
    fault(&mut a, &rxf(madr, 0, 8, 1), true);
    fault(&mut a, &rxf(mser, 13, 0, 1), true);
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xD8], true); //     EX 0,X'DD8'
    // An exponent overflow there, with the lengths of both forms.
    a.put(&ld(0, 4));
    a.put(&ld(2, 0));
    a.put(&ld(4, 4));
    fault(&mut a, &rrd(madr, 0, 2, 4), true);
    a.put(&ld(0, 4));
    fault(&mut a, &rxf(madr, 0, 2, 4), true);
    // S/370's registers need no bit in the EC mode either.
    a.put(&ld(0, 0));
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&rrd(msdr, 0, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    let numbers: Vec<u8> = VALUES.iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut p = Program::new(
        "multiply and add",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (0x0DC0, vec![0x02, 0, 0, 0, 0x01, 0, 0, 0, 0, 0, 0, 0]),
            (0x0DD8, rrd(msdr, 9, 2, 4).to_vec()),
            (0x0DE0, rrd(madr, 0, 2, 4).to_vec()),
            (0x0DE8, rxf(msdr, 0, 2, 1).to_vec()),
            (0x0DF0, vec![0x00, 0x04, 0x00, 0x00, 0, 0, 0, 0]),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x08, 0, 0, 0, ec[1], ec[2], ec[3]]),
        ],
    );
    p.facilities = vec![
        "basic-floating-point-extensions",
        "hfp-multiply-add-subtract",
    ];
    p
}

/// z/Architecture's HFP-unnormalized-extensions facility: MYR, MYHR,
/// MYLR, MY, MYH, MYL and MAYR, MAYHR, MAYLR, MAY, MAYH, MAYL. In
/// S/370's registers, which the oracle's state shows, with the
/// condition code 1 before: the product in a pair and its parts alone;
/// the sum, with R1 the pair's lower and its higher register; signs, a
/// product of -0, sums of zero; factors that are not normalized; a
/// carry out of the 28 digits; a first operand with digits to the left
/// and to the right of them; the low-order characteristic's wrap; all
/// the PSW's masks; the bits that are no field; one register for all;
/// by EXECUTE. A pair that is none, and an additional register without
/// the AFP-register-control bit. With the bit: through the additional
/// registers, loaded and stored by instructions. In the EC mode without
/// the bit: the data-exception code 1 for an additional register in
/// each field, and the pair that is none with the lengths of both forms
/// and before a register.
///
/// The numbers are those for which the oracle computes what the manual
/// says: no high-order part is placed whose characteristic is not in
/// 0 to 127 (H70), no difference has digits to the left of the 28
/// (H71), and none is less than one unit of the last of them (H72);
/// MYHR has the lower-numbered register of a pair (H73).
fn multiply_unnormalized() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const VALUES: [u64; 18] = [
        0x4110_0000_0000_0000, //  0: 1
        0x4120_0000_0000_0000, //  1: 2
        0x4130_0000_0000_0000, //  2: 3
        0x40FF_FFFF_FFFF_FFFF, //  3: 1 - 16^-14
        0x4000_0000_0000_0001, //  4: 16^-14, not normalized
        0x4D10_0000_0000_0000, //  5: 16^12
        0x7F10_0000_0000_0000, //  6: 16^62
        0x0010_0000_0000_0000, //  7: 16^-65
        0xC170_0000_0000_0000, //  8: -7
        0xC160_0000_0000_0000, //  9: -6
        0x4612_3456_789A_BCDE, // 10: digits to the left of 2 * 3's 28
        0x33FF_FFFF_FFFF_FFFF, // 11: a digit to the right of them
        0xB3FF_FFFF_FFFF_FFFF, // 12: the same, negative
        0x4F10_0000_0000_0000, // 13: 16^14, to the left of them
        0x8000_0000_0000_0000, // 14: -0
        0xB100_0000_0000_0025, // 15: -2.5 * 16^-28
        0xC310_0000_0000_0000, // 16: -16^2
        0x0000_0000_0000_0000, // 17: 0
    ];
    let n = |k: u32| NUMBERS + 8 * k;
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    let ld = |r: u8, k: u32| rx(0x68, r, n(k));
    // R1,R3,R2 with R1 in bits 16-19; R1,R3,D2 with R3 in bits 8-11
    // and R1 in bits 32-35.
    let rrd = |code: u8, r1: u8, r3: u8, r2: u8| [0xB3, code, r1 << 4, r3 << 4 | r2];
    let rxf = |code: u8, r1: u8, r3: u8, k: u32| {
        [0xED, r3 << 4, (n(k) >> 8) as u8, n(k) as u8, r1 << 4, code]
    };
    // The low-order part, both parts, the high-order part; of the sum
    // and of the product.
    let (mayl, myl, may, my, mayh, myh) = (0x38u8, 0x39u8, 0x3Au8, 0x3Bu8, 0x3Cu8, 0x3Du8);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut std = |a: &mut Code, r: u8| {
        a.put(&rx(0x60, r, out));
        out += 8;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };
    // SET PROGRAM MASK from a word at X'DC0' (all four masks) or X'DC4'
    // (none), both with the condition code 1.
    let mask = |a: &mut Code, at: u8| {
        a.put(&[0x58, 0x10, 0x0D, at]); //                 L 1,mask
        a.put(&[0x04, 0x10]); //                           SPM 1
    };

    // The BC mode, the bit zero: S/370's registers. The condition code
    // is 1 (a number less than zero is loaded and tested).
    a.put(&ld(6, 1));
    a.put(&[0x23, 0x66]); //                               LCDR 6,6
    // The product: in a pair, and its parts alone.
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&rrd(my, 0, 2, 4)); //                           3 * 2 in 0 and 2
    a.put(&ld(2, 2));
    a.put(&rrd(myh, 0, 2, 4));
    a.put(&rrd(myl, 6, 2, 4));
    a.put(&rxf(myh, 6, 2, 1)); //                          MYH 6,2,two
    a.put(&rxf(my, 4, 2, 1)); //                           MY 4,2,two
    a.put(&ld(4, 1));
    a.put(&rxf(myh, 0, 2, 1));
    a.put(&rxf(myl, 0, 2, 1));
    // The sum: R1 is the pair's lower register, and its higher one,
    // which then has the first operand.
    a.put(&ld(0, 0));
    a.put(&rrd(may, 0, 2, 4)); //                          3 * 2 + 1
    a.put(&ld(0, 3));
    a.put(&ld(2, 0));
    a.put(&ld(6, 2));
    a.put(&rrd(may, 2, 6, 4)); //                          MAYR 2,6,4
    a.put(&ld(6, 0));
    a.put(&ld(0, 2));
    a.put(&rrd(may, 6, 0, 4)); //                          MAYR 6,0,4
    a.put(&ld(4, 1));
    a.put(&ld(2, 2));
    a.put(&ld(0, 0));
    a.put(&rrd(mayh, 0, 2, 4));
    a.put(&ld(0, 0));
    a.put(&rrd(mayl, 0, 2, 4));
    a.put(&ld(0, 0));
    a.put(&rxf(may, 0, 2, 1)); //                          MAY 0,2,two
    a.put(&ld(2, 2));
    a.put(&ld(6, 0));
    a.put(&rxf(may, 6, 2, 1)); //                          MAY 6,2,two
    a.put(&ld(0, 0));
    a.put(&rxf(mayh, 0, 2, 1));
    a.put(&ld(0, 0));
    a.put(&rxf(mayl, 0, 2, 1));
    // Signs: 3 * -2, with -7 and with 1 added.
    a.put(&ld(4, 1));
    a.put(&[0x23, 0x44]); //                               LCDR 4,4
    a.put(&rrd(my, 0, 2, 4));
    a.put(&ld(2, 2));
    a.put(&ld(0, 8));
    a.put(&rrd(may, 0, 2, 4));
    a.put(&ld(2, 2));
    a.put(&ld(0, 0));
    a.put(&rrd(may, 0, 2, 4));
    // A product of -0 keeps its sign; a sum of zeros is positive, and
    // so is 3 * 2 - 6.
    a.put(&ld(2, 2));
    a.put(&ld(4, 14));
    a.put(&rrd(my, 0, 2, 4));
    a.put(&ld(2, 2));
    a.put(&ld(0, 17));
    a.put(&rrd(may, 0, 2, 4));
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&ld(0, 9));
    a.put(&rrd(may, 0, 2, 4));
    // Factors that are not normalized, and a carry out of the 28
    // digits.
    a.put(&ld(2, 4));
    a.put(&ld(4, 5));
    a.put(&rrd(my, 0, 2, 4)); //                           16^-14 * 16^12
    a.put(&ld(2, 3));
    a.put(&ld(4, 3));
    a.put(&rrd(my, 0, 2, 4));
    a.put(&ld(2, 3));
    a.put(&ld(0, 3));
    a.put(&rrd(may, 0, 2, 4));
    // 3 * 2 and a first operand with digits to the left of the 28, to
    // the right of them with either sign, and wholly to the left.
    a.put(&ld(4, 1));
    for k in [10, 11, 12, 13, 16] {
        a.put(&ld(2, 2));
        a.put(&ld(0, k));
        a.put(&rrd(may, 0, 2, 4));
    }
    // 16^-28 less 2.5 times that.
    a.put(&ld(2, 4));
    a.put(&ld(4, 4));
    a.put(&ld(0, 15));
    a.put(&rrd(may, 0, 2, 4));
    // The low-order characteristic wraps: 190 - 14 and -64 - 14.
    a.put(&ld(2, 6));
    a.put(&ld(4, 6));
    a.put(&rrd(myl, 0, 2, 4));
    a.put(&ld(0, 17));
    a.put(&rrd(mayl, 0, 2, 4));
    a.put(&ld(2, 7));
    a.put(&ld(4, 7));
    a.put(&rrd(myl, 0, 2, 4));
    a.put(&rxf(myl, 0, 2, 7)); //                          MYL 0,2,16^-65
    // With all the masks nothing is an exception: that, and a zero.
    mask(&mut a, 0xC0);
    a.put(&rrd(myl, 0, 2, 4));
    a.put(&ld(2, 17));
    a.put(&ld(4, 2));
    a.put(&rrd(my, 0, 2, 4)); //                           0 * 3
    a.put(&ld(2, 17));
    a.put(&ld(0, 17));
    a.put(&rrd(may, 0, 2, 4)); //                          0 * 3 + 0
    mask(&mut a, 0xC4);
    // The bits that are no field; one register for all.
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&[0xB3, my, 0x0F, 0x24]); //                     MYR 0,2,4
    a.put(&ld(2, 2));
    a.put(&ld(0, 0));
    a.put(&[0xED, 0x20, 0x0C, 0x08, 0x0F, may]); //        MAY 0,2,two
    a.put(&rrd(my, 4, 4, 4)); //                           2 * 2
    a.put(&ld(2, 1));
    a.put(&rrd(may, 2, 2, 2)); //                          2 * 2 + 2
    // By EXECUTE.
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&[0x44, 0x00, 0x0D, 0xE0]); //                   EX 0,X'DE0'
    a.put(&ld(2, 2));
    a.put(&ld(0, 0));
    a.put(&[0x44, 0x00, 0x0D, 0xE8]); //                   EX 0,X'DE8'
    // A pair that is none.
    fault(&mut a, &rrd(my, 2, 0, 4), false);
    fault(&mut a, &rxf(my, 6, 0, 1), false);
    // An additional register without the bit, in the BC mode.
    fault(&mut a, &rrd(my, 1, 0, 2), false);
    fault(&mut a, &rxf(mayl, 0, 9, 1), false);
    fault(&mut a, &rrd(may, 3, 0, 2), false);
    // With the bit: through the additional registers.
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    a.put(&ld(11, 2));
    a.put(&ld(13, 1));
    a.put(&rrd(my, 9, 11, 13)); //                         3 * 2 in 9 and 11
    std(&mut a, 9);
    std(&mut a, 11);
    a.put(&ld(15, 0));
    a.put(&ld(8, 2));
    a.put(&ld(10, 1));
    a.put(&rrd(may, 15, 8, 10)); //                        3 * 2 + 1 in 13 and 15
    std(&mut a, 13);
    std(&mut a, 15);
    a.put(&ld(3, 0));
    a.put(&rrd(may, 3, 8, 10)); //                         in 1 and 3
    std(&mut a, 1);
    std(&mut a, 3);
    a.put(&rrd(myh, 5, 8, 10));
    a.put(&rrd(myl, 7, 8, 10));
    std(&mut a, 5);
    std(&mut a, 7);
    a.put(&rxf(my, 12, 8, 1)); //                          MY 12,8,two
    std(&mut a, 12);
    std(&mut a, 14);
    a.put(&ld(14, 0));
    a.put(&rxf(mayh, 14, 8, 1)); //                        MAYH 14,8,two
    std(&mut a, 14);
    a.put(&ld(1, 0));
    a.put(&rxf(mayl, 1, 10, 2)); //                        MAYL 1,10,three
    std(&mut a, 1);
    a.put(&rxf(may, 14, 8, 1)); //                         3 * 2 + 7 in 12 and 14
    std(&mut a, 12);
    std(&mut a, 14);
    // The EC mode, and the bit zero again.
    a.put(&[0x82, 0x00, 0x0F, 0x08]); //                   LPSW X'F08'
    let ec = a.here().to_be_bytes();
    a.put(&[0xB7, 0x00, 0x0D, 0xF4]); //                   LCTL 0,0,X'DF4'
    fault(&mut a, &rrd(my, 0, 9, 2), true);
    fault(&mut a, &rrd(myl, 1, 0, 2), true);
    fault(&mut a, &rrd(mayh, 0, 2, 15), true);
    fault(&mut a, &rxf(may, 3, 0, 1), true);
    fault(&mut a, &rxf(myl, 13, 0, 1), true);
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xD8], true); //     EX 0,X'DD8'
    // A pair that is none, with the lengths of both forms, and before
    // an additional register in another field.
    fault(&mut a, &rrd(my, 6, 0, 2), true);
    fault(&mut a, &rxf(my, 6, 0, 1), true);
    fault(&mut a, &rrd(my, 2, 9, 6), true);
    // S/370's registers need no bit in the EC mode either.
    a.put(&ld(2, 2));
    a.put(&ld(4, 1));
    a.put(&ld(6, 0));
    a.put(&rrd(may, 6, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    let numbers: Vec<u8> = VALUES.iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut p = Program::new(
        "multiply unnormalized",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (0x0DC0, vec![0x1F, 0, 0, 0, 0x10, 0, 0, 0]),
            (0x0DD8, rrd(may, 9, 2, 4).to_vec()),
            (0x0DE0, rrd(my, 0, 2, 4).to_vec()),
            (0x0DE8, rxf(may, 0, 2, 1).to_vec()),
            (0x0DF0, vec![0x00, 0x04, 0x00, 0x00, 0, 0, 0, 0]),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x08, 0, 0, 0, ec[1], ec[2], ec[3]]),
        ],
    );
    p.facilities = vec![
        "basic-floating-point-extensions",
        "hfp-unnormalized-extensions",
    ];
    p
}

/// ESA/390's HFP-extensions facility: its 26 instructions. In S/370's
/// registers, which the oracle's state shows: the four that load an
/// extended number with a sign, with a low-order part to make anew, in
/// place, and with a fraction of zero; LEXR with its rounding and its
/// overflow; the integer of a number in the three formats; CXR; the
/// lengthenings with registers and from storage; the square roots, and
/// those of a number less than zero; MEER and MEE with an overflow and
/// an underflow with and without the mask; a general register to the
/// three formats, and the three formats to a general register by the
/// modifiers, out of the range and with a modifier that is none; the
/// bits that are no field; by EXECUTE. A register that is no pair, and
/// an additional register without the AFP-register-control bit. With
/// the bit: through the additional registers, loaded and stored by
/// instructions. In the EC mode without the bit: the data-exception
/// code 1, the pair that is none before a register, the square-root
/// exception and the overflow with their lengths.
///
/// LXER has a fraction of zero alone: with another the oracle's
/// low-order characteristic is not the manual's (H74).
fn hfp_extensions() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const VALUES: [u64; 17] = [
        0xC112_3456_789A_BCDE, //  0: -1.123...
        0x7AFE_DCBA_9876_5432, //  1: a low-order part to make anew
        0x4118_0000_0000_0000, //  2: 1.5
        0x4128_0000_0000_0000, //  3: 2.5
        0x4140_0000_0000_0000, //  4: 4
        0x4120_0000_0000_0000, //  5: 2
        0xC100_0000_0000_0000, //  6: a fraction of zero
        0x7FFF_FFFF_8000_0000, //  7: rounds beyond the characteristic 127
        0x451E_240C_9FBE_76C9, //  8: 123456.789
        0xC140_0000_0000_0000, //  9: -4
        0x7F10_0000_1234_5678, // 10: a short 16^62
        0x0010_0000_9ABC_DEF0, // 11: a short 16^-65
        0x4880_0000_0000_0000, // 12: 2^31
        0xC880_0000_0080_0000, // 13: -2^31 - 0.5
        0x4130_0000_0000_0000, // 14: 3
        0x0000_0000_0000_0000, // 15: zero
        0x4112_3456_8000_0000, // 16: rounds up to a short number
    ];
    let n = |k: u32| NUMBERS + 8 * k;
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    let ld = |r: u8, k: u32| rx(0x68, r, n(k));
    let rre = |code: u8, r1: u8, r2: u8| [0xB3, code, 0x00, r1 << 4 | r2];
    let rrf = |code: u8, r1: u8, m3: u8, r2: u8| [0xB3, code, m3 << 4, r1 << 4 | r2];
    let rxe = |code: u8, r1: u8, k: u32| [0xED, r1 << 4, (n(k) >> 8) as u8, n(k) as u8, 0x00, code];
    let (lpxr, lnxr, ltxr, lcxr, lexr, fixr, cxr) =
        (0x60u8, 0x61u8, 0x62u8, 0x63u8, 0x66u8, 0x67u8, 0x69u8);
    let (lder, lxdr, lxer, sqxr, meer, fier, fidr) =
        (0x24u8, 0x25u8, 0x26u8, 0x36u8, 0x37u8, 0x77u8, 0x7Fu8);
    let (cefr, cdfr, cxfr, cfer, cfdr, cfxr) = (0xB4u8, 0xB5u8, 0xB6u8, 0xB8u8, 0xB9u8, 0xBAu8);
    let (lde, lxd, lxe, sqe, sqd, mee) = (0x24u8, 0x25u8, 0x26u8, 0x34u8, 0x35u8, 0x37u8);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut std = |a: &mut Code, r: u8| {
        a.put(&rx(0x60, r, out));
        out += 8;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };
    // SET PROGRAM MASK from a word at X'DC0' (the exponent-underflow
    // mask) or X'DC4' (none).
    let mask = |a: &mut Code, at: u8| {
        a.put(&[0x58, 0x10, 0x0D, at]); //                 L 1,mask
        a.put(&[0x04, 0x10]); //                           SPM 1
    };

    // The BC mode, the bit zero: S/370's registers. An extended number
    // with a sign.
    a.put(&ld(4, 0));
    a.put(&ld(6, 1));
    for code in [ltxr, lpxr, lnxr, lcxr] {
        a.put(&rre(code, 0, 4));
    }
    a.put(&rre(lcxr, 4, 4)); //                            in place
    a.put(&rre(ltxr, 4, 4));
    a.put(&ld(4, 6));
    for code in [ltxr, lcxr, lpxr, lnxr] {
        a.put(&rre(code, 0, 4)); //                        a fraction of zero
    }
    // LEXR: the rounding, and beyond the characteristic 127.
    a.put(&ld(4, 16));
    a.put(&ld(6, 15));
    a.put(&rre(lexr, 2, 4));
    a.put(&ld(4, 7));
    fault(&mut a, &rre(lexr, 0, 4), false);
    // The integer of a number.
    a.put(&ld(4, 8));
    a.put(&ld(6, 1));
    a.put(&rre(fidr, 0, 4));
    a.put(&rre(fier, 2, 4));
    a.put(&rre(fixr, 0, 4));
    a.put(&ld(4, 2));
    a.put(&rre(fixr, 4, 4)); //                            1.5, in place
    a.put(&ld(4, 6));
    a.put(&rre(fidr, 0, 4)); //                            a positive true zero
    // CXR: 1.5 and 2.5.
    a.put(&ld(0, 2));
    a.put(&ld(2, 15));
    a.put(&ld(4, 3));
    a.put(&ld(6, 1));
    a.put(&rre(cxr, 0, 4));
    a.put(&rre(cxr, 4, 0));
    a.put(&rre(cxr, 4, 4));
    // The lengthenings: with registers, and from storage.
    a.put(&ld(4, 0));
    a.put(&rre(lder, 0, 4));
    a.put(&rre(lxdr, 0, 4));
    a.put(&ld(4, 6));
    a.put(&rre(lder, 0, 4));
    a.put(&rre(lxdr, 0, 4));
    a.put(&rre(lxer, 0, 4)); //                            a fraction of zero
    a.put(&rxe(lde, 0, 0));
    a.put(&rxe(lxd, 0, 0));
    a.put(&rxe(lxe, 0, 0));
    a.put(&rxe(lxd, 4, 6));
    a.put(&rxe(lxe, 4, 15));
    // The square roots: of 4, of 2, and of -4.
    a.put(&ld(4, 4));
    a.put(&ld(6, 15));
    a.put(&rre(sqxr, 0, 4));
    a.put(&ld(4, 5));
    a.put(&rre(sqxr, 0, 4));
    a.put(&rxe(sqd, 0, 5));
    a.put(&rxe(sqe, 2, 4));
    fault(&mut a, &rxe(sqd, 0, 9), false);
    fault(&mut a, &rxe(sqe, 0, 9), false);
    a.put(&ld(4, 9));
    fault(&mut a, &rre(sqxr, 0, 4), false);
    // MEER and MEE: 2 * 3 * 3, an overflow, an underflow without the
    // mask and with it.
    a.put(&ld(0, 5));
    a.put(&ld(4, 14));
    a.put(&rre(meer, 0, 4));
    a.put(&rxe(mee, 0, 14));
    a.put(&ld(0, 10));
    a.put(&ld(4, 10));
    fault(&mut a, &rre(meer, 0, 4), false);
    a.put(&ld(0, 11));
    a.put(&rxe(mee, 0, 11));
    mask(&mut a, 0xC0);
    a.put(&ld(0, 11));
    fault(&mut a, &rxe(mee, 0, 11), false);
    mask(&mut a, 0xC4);
    // A general register to the three formats.
    a.put(&[0x58, 0x50, 0x0D, 0xC8]); //                   L 5,X'DC8'
    a.put(&rre(cefr, 0, 5));
    a.put(&rre(cdfr, 2, 5));
    a.put(&rre(cxfr, 4, 5));
    a.put(&[0x58, 0x50, 0x0D, 0xCC]); //                   L 5,X'DCC'
    a.put(&rre(cefr, 0, 5));
    a.put(&rre(cdfr, 0, 5));
    a.put(&rre(cxfr, 0, 5));
    a.put(&[0x1B, 0x55]); //                               SR 5,5
    a.put(&rre(cxfr, 0, 5));
    // The three formats to a general register: 2.5 by the modifiers,
    // 2^31, -2^31 - 0.5, and a fraction of zero.
    a.put(&ld(4, 3));
    a.put(&ld(6, 15));
    for m3 in [0, 1, 4, 5, 6, 7] {
        a.put(&rrf(cfdr, 5, m3, 4));
    }
    a.put(&rrf(cfer, 7, 1, 4));
    a.put(&rrf(cfxr, 8, 4, 4));
    a.put(&ld(4, 12));
    a.put(&rrf(cfdr, 5, 0, 4));
    a.put(&rrf(cfxr, 5, 7, 4));
    a.put(&ld(4, 13));
    a.put(&rrf(cfdr, 5, 4, 4));
    a.put(&rrf(cfdr, 5, 1, 4));
    a.put(&ld(4, 6));
    a.put(&rrf(cfdr, 5, 6, 4));
    fault(&mut a, &rrf(cfdr, 5, 2, 4), false);
    // The bits that are no field.
    a.put(&ld(4, 0));
    a.put(&ld(6, 1));
    a.put(&[0xB3, ltxr, 0xFF, 0x04]); //                   LTXR 0,4
    a.put(&[0xB3, cfdr, 0x1F, 0x54]); //                   CFDR 5,1,4
    a.put(&[0xED, 0x00, 0x0C, 0x00, 0xFF, lxd]); //        LXD 0,number 0
    // By EXECUTE.
    a.put(&[0x44, 0x00, 0x0D, 0xE0]); //                   EX 0,X'DE0'
    a.put(&[0x44, 0x00, 0x0D, 0xE8]); //                   EX 0,X'DE8'
    // A register that is no pair.
    fault(&mut a, &rre(ltxr, 2, 4), false);
    fault(&mut a, &rre(cxr, 0, 6), false);
    fault(&mut a, &rxe(lxd, 6, 0), false);
    fault(&mut a, &rrf(cfxr, 5, 0, 6), false);
    // An additional register without the bit, in the BC mode.
    fault(&mut a, &rre(lder, 1, 0), false);
    fault(&mut a, &rxe(sqe, 9, 4), false);
    // With the bit: through the additional registers.
    a.put(&[0xB7, 0x00, 0x0D, 0xF0]); //                   LCTL 0,0,X'DF0'
    a.put(&ld(9, 0));
    a.put(&ld(11, 1));
    a.put(&rre(ltxr, 13, 9));
    std(&mut a, 13);
    std(&mut a, 15);
    a.put(&rre(lxdr, 1, 13));
    std(&mut a, 1);
    std(&mut a, 3);
    a.put(&ld(8, 4));
    a.put(&ld(10, 15));
    a.put(&rre(sqxr, 12, 8));
    std(&mut a, 12);
    std(&mut a, 14);
    a.put(&[0x58, 0x50, 0x0D, 0xC8]); //                   L 5,X'DC8'
    a.put(&rre(cxfr, 9, 5));
    std(&mut a, 9);
    std(&mut a, 11);
    a.put(&rre(lexr, 15, 9));
    std(&mut a, 15);
    a.put(&rre(fidr, 7, 13));
    std(&mut a, 7);
    a.put(&rre(meer, 3, 7));
    std(&mut a, 3);
    a.put(&rxe(lxe, 5, 0));
    std(&mut a, 5);
    std(&mut a, 7);
    a.put(&rrf(cfxr, 6, 1, 9));
    a.put(&rre(cxr, 9, 13));
    // The EC mode, and the bit zero again.
    a.put(&[0x82, 0x00, 0x0F, 0x08]); //                   LPSW X'F08'
    let ec = a.here().to_be_bytes();
    a.put(&[0xB7, 0x00, 0x0D, 0xF4]); //                   LCTL 0,0,X'DF4'
    fault(&mut a, &rre(ltxr, 0, 9), true);
    fault(&mut a, &rre(lexr, 9, 4), true);
    fault(&mut a, &rre(cefr, 1, 5), true);
    fault(&mut a, &rrf(cfdr, 5, 0, 3), true);
    fault(&mut a, &rxe(lxe, 5, 0), true);
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xD8], true); //     EX 0,X'DD8'
    // A pair that is none, and a modifier that is none, before an
    // additional register.
    fault(&mut a, &rre(lxdr, 2, 9), true);
    fault(&mut a, &rrf(cfdr, 5, 2, 9), true);
    // The square-root exception and the overflow, with their lengths.
    fault(&mut a, &rxe(sqd, 0, 9), true);
    a.put(&ld(4, 9));
    fault(&mut a, &rre(sqxr, 0, 4), true);
    a.put(&ld(4, 7));
    fault(&mut a, &rre(lexr, 0, 4), true);
    // S/370's registers need no bit in the EC mode either.
    a.put(&ld(4, 0));
    a.put(&ld(6, 1));
    a.put(&rre(lnxr, 0, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1400, "{:X}", a.here());
    let numbers: Vec<u8> = VALUES.iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut p = Program::new(
        "hfp extensions",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (
                0x0DC0,
                vec![
                    0x02, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x34, 0x56, 0x78, 0x80, 0, 0, 0,
                ],
            ),
            (0x0DD8, rre(meer, 9, 4).to_vec()),
            (0x0DE0, rre(ltxr, 0, 4).to_vec()),
            (0x0DE8, rxe(lxd, 0, 0).to_vec()),
            (0x0DF0, vec![0x00, 0x04, 0x00, 0x00, 0, 0, 0, 0]),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x0F08, vec![0x00, 0x08, 0, 0, 0, ec[1], ec[2], ec[3]]),
        ],
    );
    p.facilities = vec!["basic-floating-point-extensions", "hfp-extensions"];
    p
}

/// ESA/390's binary floating point: the floating-point-control register
/// with its five instructions, and each of the 82 instructions on
/// binary floating-point numbers once at the least, with registers 0,
/// 2, 4 and 6, which the oracle's state shows; the register is stored
/// after each group. The interruptions: the code 2 without the control
/// bit, in the BC mode and in the EC mode; an invalid operation, a
/// division by zero, an inexact result, an overflow and an underflow
/// with their masks; a register that is no pair, a modifier that is
/// none, DIVIDE TO INTEGER with one register twice, and SET FPC of a
/// bit that the register does not assign.
///
/// What the oracle does otherwise than the manual is not in it (H75 to
/// H86), nor what it has as the floating-point extension has it (N18).
fn binary_floating_point() -> Program {
    const NUMBERS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const VALUES: [u64; 20] = [
        0x4008_0000_0000_0000, //  0: 3
        0x4000_0000_0000_0000, //  1: 2
        0xBFF8_0000_0000_0000, //  2: -1.5
        0x4040_0000_4000_0000, //  3: short 3, short 2
        0x3FF0_0000_0000_0001, //  4: 1 and a last bit
        0x7FF0_0000_0000_0000, //  5: +infinity
        0xFFF8_1234_5678_9ABC, //  6: a quiet NaN
        0x7FF4_0000_0000_0000, //  7: a signaling NaN
        0x0000_0000_0000_0000, //  8: +0
        0x7FEF_FFFF_FFFF_FFFF, //  9: the greatest number
        0x0010_0000_0000_0000, // 10: the least normalized number
        0x4004_0000_0000_0000, // 11: 2.5
        0x3FFF_8000_0000_0000, // 12: extended 1.5, the first part
        0x0000_0000_0000_0001, // 13: an extended number's last bit
        0x401C_0000_0000_0000, // 14: 7
        0x7F81_2345_4020_0000, // 15: a short signaling NaN, short 2.5
        0x4630_0000_0000_0000, // 16: 2^100
        0x41E0_0000_0000_0000, // 17: 2^31
        0x3FF0_0000_0000_0000, // 18: 1
        0x3F80_0000_3EAA_AAAB, // 19: short 1, short 1/3
    ];
    // The control words at X'DC0': control register 0 with the
    // AFP-register-control bit and without, then values of the
    // floating-point-control register.
    const WORDS: [u32; 10] = [
        0x0004_00E0, // DC0
        0x0000_00E0, // DC4
        0x0000_0000, // DC8
        0x8000_0000, // DCC: the invalid-operation mask
        0x4000_0000, // DD0: the division-by-zero mask
        0x0800_0000, // DD4: the inexact mask
        0x2000_0000, // DD8: the overflow mask
        0x1000_0000, // DDC: the underflow mask
        0x0000_0080, // DE0: a bit that is not assigned
        0xF8F8_5503, // DE4
    ];
    let n = |k: u32| NUMBERS + 8 * k;
    let rx = |op: u8, r: u8, at: u32| [op, r << 4, (at >> 8) as u8, at as u8];
    let ld = |r: u8, k: u32| rx(0x68, r, n(k));
    let rre = |code: u8, r1: u8, r2: u8| [0xB3, code, 0x00, r1 << 4 | r2];
    let rrf = |code: u8, high: u8, r1: u8, r2: u8| [0xB3, code, high, r1 << 4 | r2];
    let rxe = |code: u8, r1: u8, at: u32| [0xED, r1 << 4, (at >> 8) as u8, at as u8, 0x00, code];
    let rxf = |code: u8, r1: u8, r3: u8, at: u32| {
        [0xED, r3 << 4, (at >> 8) as u8, at as u8, r1 << 4, code]
    };
    let lfpc = |word: u32| [0xB2, 0x9D, 0x0D, 0xC0 + 4 * word as u8];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut stfpc = |a: &mut Code| {
        a.put(&[0xB2, 0x9C, (out >> 8) as u8, out as u8]);
        out += 4;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };

    // The BC mode, the control bit zero: the code 2, which is not
    // stored.
    a.put(&ld(0, 0));
    a.put(&ld(2, 1));
    fault(&mut a, &rre(0x1A, 0, 2), false); //             ADBR 0,2
    fault(&mut a, &[0xB2, 0x9C, 0x09, 0x00], false); //    STFPC X'900'
    // The bit one: the loads with a sign, long, short and extended.
    a.put(&[0xB7, 0x00, 0x0D, 0xC0]); //                   LCTL 0,0,X'DC0'
    a.put(&ld(4, 2));
    for code in [0x12u8, 0x13, 0x10, 0x11] {
        a.put(&rre(code, 0, 4)); //                        LTDBR, LCDBR, LPDBR, LNDBR
    }
    a.put(&ld(4, 3));
    for code in [0x02u8, 0x03, 0x01, 0x00] {
        a.put(&rre(code, 2, 4)); //                        LTEBR, LCEBR, LNEBR, LPEBR
    }
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    for code in [0x42u8, 0x43, 0x41, 0x40] {
        a.put(&rre(code, 0, 4)); //                        LTXBR, LCXBR, LNXBR, LPXBR
    }
    a.put(&ld(4, 6));
    a.put(&rre(0x12, 0, 4)); //                            a quiet NaN: the code 3
    a.put(&ld(4, 7));
    a.put(&rre(0x12, 0, 4)); //                            a signaling one: the flag
    a.put(&rre(0x13, 2, 4)); //                            LCDBR leaves it
    stfpc(&mut a);
    // LOAD LENGTHENED and LOAD ROUNDED.
    a.put(&ld(4, 3));
    a.put(&rre(0x04, 0, 4)); //                            LDEBR
    a.put(&rre(0x06, 0, 4)); //                            LXEBR
    a.put(&ld(4, 2));
    a.put(&rre(0x05, 0, 4)); //                            LXDBR
    a.put(&rxe(0x04, 2, n(3) + 4)); //                     LDEB
    a.put(&rxe(0x05, 0, n(11))); //                        LXDB
    a.put(&rxe(0x06, 0, n(19))); //                        LXEB
    a.put(&rxe(0x04, 2, n(15))); //                        a signaling NaN
    a.put(&ld(4, 4));
    a.put(&rre(0x44, 0, 4)); //                            LEDBR, inexact
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    a.put(&rre(0x45, 0, 4)); //                            LDXBR
    a.put(&rre(0x46, 0, 4)); //                            LEXBR
    a.put(&ld(4, 6));
    a.put(&rre(0x44, 2, 4)); //                            a NaN shortened
    stfpc(&mut a);
    // The comparisons and TEST DATA CLASS.
    a.put(&lfpc(2));
    a.put(&ld(0, 0));
    a.put(&ld(2, 1));
    a.put(&rre(0x19, 0, 2)); //                            CDBR
    a.put(&rre(0x18, 2, 0)); //                            KDBR
    a.put(&rxe(0x19, 0, n(0))); //                         CDB
    a.put(&rxe(0x18, 0, n(5))); //                         KDB
    a.put(&ld(4, 6));
    a.put(&rre(0x19, 0, 4)); //                            unordered
    a.put(&rre(0x18, 0, 4)); //                            and the flag
    a.put(&ld(0, 3));
    a.put(&rxe(0x09, 0, n(3) + 4)); //                     CEB
    a.put(&rxe(0x08, 0, n(3))); //                         KEB
    a.put(&ld(2, 19));
    a.put(&rre(0x09, 2, 0)); //                            CEBR
    a.put(&rre(0x08, 0, 2)); //                            KEBR
    a.put(&ld(0, 12));
    a.put(&ld(2, 8));
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    a.put(&rre(0x49, 0, 4)); //                            CXBR
    a.put(&rre(0x48, 4, 0)); //                            KXBR
    a.put(&[0xED, 0x00, 0x02, 0x00, 0x00, 0x10]); //       TCEB 0,X'200'
    a.put(&[0xED, 0x00, 0x04, 0x00, 0x00, 0x12]); //       TCXB 0,X'400'
    a.put(&ld(0, 7));
    a.put(&[0xED, 0x00, 0x00, 0x02, 0x00, 0x11]); //       TCDB 0,2
    stfpc(&mut a);
    // The arithmetic, long: 3 and 2 with registers, and with storage.
    a.put(&lfpc(2));
    for code in [0x1Au8, 0x1B, 0x1C, 0x1D] {
        a.put(&ld(0, 0));
        a.put(&ld(2, 1));
        a.put(&rre(code, 0, 2)); //                        ADBR, SDBR, MDBR, DDBR
        a.put(&rxe(code, 0, n(2))); //                     ADB, SDB, MDB, DDB
    }
    a.put(&rre(0x1B, 0, 0)); //                            a difference of zero
    // Short.
    for code in [0x0Au8, 0x0B, 0x17, 0x0D] {
        a.put(&ld(0, 3));
        a.put(&ld(2, 19));
        a.put(&rre(code, 0, 2)); //                        AEBR, SEBR, MEEBR, DEBR
        a.put(&rxe(code, 0, n(3) + 4)); //                 AEB, SEB, MEEB, DEB
    }
    // Extended.
    for code in [0x4Au8, 0x4B, 0x4C, 0x4D] {
        a.put(&ld(0, 12));
        a.put(&ld(2, 8));
        a.put(&ld(4, 12));
        a.put(&ld(6, 13));
        a.put(&rre(code, 0, 4)); //                        AXBR, SXBR, MXBR, DXBR
    }
    // To the next wider format.
    a.put(&ld(0, 3));
    a.put(&ld(2, 19));
    a.put(&rre(0x0C, 0, 2)); //                            MDEBR
    a.put(&ld(0, 3));
    a.put(&rxe(0x0C, 0, n(3) + 4)); //                     MDEB
    a.put(&ld(0, 0));
    a.put(&ld(4, 4));
    a.put(&rre(0x07, 0, 4)); //                            MXDBR
    a.put(&ld(0, 0));
    a.put(&rxe(0x07, 0, n(4))); //                         MXDB
    stfpc(&mut a);
    // The square roots.
    a.put(&ld(4, 1));
    a.put(&rre(0x15, 0, 4)); //                            SQDBR
    a.put(&rxe(0x15, 2, n(0))); //                         SQDB
    a.put(&ld(4, 3));
    a.put(&rre(0x14, 0, 4)); //                            SQEBR
    a.put(&rxe(0x14, 2, n(3) + 4)); //                     SQEB
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    a.put(&rre(0x16, 0, 4)); //                            SQXBR
    a.put(&ld(4, 2));
    a.put(&rre(0x15, 0, 4)); //                            of -1.5: the default NaN
    stfpc(&mut a);
    // MULTIPLY AND ADD and MULTIPLY AND SUBTRACT.
    a.put(&lfpc(2));
    for code in [0x1Eu8, 0x1F] {
        a.put(&ld(0, 18));
        a.put(&ld(2, 0));
        a.put(&ld(4, 4));
        a.put(&rrf(code, 0x00, 2, 4)); //                  MADBR, MSDBR 0,2,4
        a.put(&rxf(code, 0, 2, n(11))); //                 MADB, MSDB
    }
    for code in [0x0Eu8, 0x0F] {
        a.put(&ld(0, 19));
        a.put(&ld(2, 3));
        a.put(&ld(4, 15));
        a.put(&rrf(code, 0x00, 2, 2)); //                  MAEBR, MSEBR 0,2,2
        a.put(&rxf(code, 0, 2, n(19) + 4)); //             MAEB, MSEB
    }
    stfpc(&mut a);
    // LOAD FP INTEGER, by the modifiers and the register's mode.
    a.put(&ld(4, 11));
    for modifier in [0u8, 1, 4, 5, 6, 7] {
        a.put(&rrf(0x5F, modifier << 4, 0, 4)); //         FIDBR
    }
    a.put(&ld(4, 15));
    a.put(&ld(6, 3));
    a.put(&rrf(0x57, 0x10, 2, 6)); //                      FIEBR
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    a.put(&rrf(0x47, 0x70, 0, 4)); //                      FIXBR
    stfpc(&mut a);
    // DIVIDE TO INTEGER: 7 by 2, final; 2^100 by 3, partial.
    a.put(&lfpc(2));
    for modifier in [4u8, 5] {
        a.put(&ld(0, 14));
        a.put(&ld(2, 1));
        a.put(&rrf(0x5B, 0x40 | modifier, 0, 2)); //       DIDBR 0,4,2
    }
    a.put(&ld(0, 16));
    a.put(&ld(2, 0));
    a.put(&rrf(0x5B, 0x44, 0, 2));
    a.put(&ld(0, 3));
    a.put(&ld(2, 19));
    a.put(&rrf(0x53, 0x41, 0, 2)); //                      DIEBR
    a.put(&ld(0, 5));
    a.put(&rrf(0x5B, 0x44, 0, 2)); //                      of an infinity
    stfpc(&mut a);
    // The conversions.
    a.put(&lfpc(2));
    a.put(&[0x58, 0x50, 0x0D, 0xE4]); //                   L 5,X'DE4'
    a.put(&rre(0x94, 0, 5)); //                            CEFBR
    a.put(&rre(0x95, 2, 5)); //                            CDFBR
    a.put(&rre(0x96, 4, 5)); //                            CXFBR
    a.put(&ld(4, 11));
    for modifier in [0u8, 1, 4, 5, 6, 7] {
        a.put(&rrf(0x99, modifier << 4, 5, 4)); //         CFDBR
    }
    a.put(&ld(4, 15));
    a.put(&ld(6, 3));
    a.put(&rrf(0x98, 0x50, 6, 6)); //                      CFEBR
    a.put(&ld(4, 12));
    a.put(&ld(6, 13));
    a.put(&rrf(0x9A, 0x60, 7, 4)); //                      CFXBR
    a.put(&ld(4, 17));
    a.put(&rrf(0x99, 0x50, 5, 4)); //                      2^31: the special case
    a.put(&ld(4, 6));
    a.put(&rrf(0x99, 0x50, 5, 4)); //                      a NaN
    stfpc(&mut a);
    // The register's instructions, and a rounding mode at work.
    a.put(&lfpc(9));
    a.put(&rre(0x8C, 6, 0)); //                            EFPC 6
    a.put(&[0x41, 0x70, 0x00, 0x02]); //                   LA 7,2
    a.put(&rre(0x84, 7, 0)); //                            SFPC 7
    a.put(&ld(0, 18));
    a.put(&ld(2, 0));
    a.put(&rre(0x1D, 0, 2)); //                            1 / 3 toward +infinity
    a.put(&[0xB2, 0x99, 0x00, 0x03]); //                   SRNM 3
    a.put(&ld(0, 18));
    a.put(&rre(0x1D, 0, 2)); //                            toward -infinity
    a.put(&[0xB2, 0x99, 0x70, 0x0F]); //                   SRNM 15(7)
    stfpc(&mut a);
    // The interruptions, in the EC mode: an invalid operation.
    a.put(&lfpc(3));
    a.put(&ld(0, 0));
    a.put(&ld(4, 6));
    fault(&mut a, &rre(0x18, 0, 4), true); //              KDBR with a quiet NaN
    a.put(&ld(4, 7));
    fault(&mut a, &rre(0x1A, 0, 4), true); //              ADBR with a signaling one
    stfpc(&mut a);
    // A division by zero.
    a.put(&lfpc(4));
    a.put(&ld(2, 8));
    fault(&mut a, &rre(0x1D, 0, 2), true);
    stfpc(&mut a);
    // An inexact result.
    a.put(&lfpc(5));
    a.put(&ld(0, 18));
    a.put(&ld(2, 0));
    fault(&mut a, &rre(0x1D, 0, 2), true);
    stfpc(&mut a);
    // An overflow and an underflow: the wrapped results.
    a.put(&lfpc(6));
    a.put(&ld(0, 9));
    a.put(&ld(2, 9));
    fault(&mut a, &rre(0x1C, 0, 2), true);
    stfpc(&mut a);
    a.put(&lfpc(7));
    a.put(&ld(0, 10));
    a.put(&ld(2, 10));
    fault(&mut a, &rre(0x1C, 0, 2), true);
    stfpc(&mut a);
    // Specification exceptions.
    a.put(&lfpc(2));
    fault(&mut a, &rre(0x42, 2, 4), true); //              LTXBR 2,4
    fault(&mut a, &rrf(0x5F, 0x20, 0, 4), true); //        FIDBR with the modifier 2
    fault(&mut a, &rrf(0x5B, 0x04, 0, 2), true); //        DIDBR 0,0,2
    a.put(&[0x58, 0x50, 0x0D, 0xE0]); //                   L 5,X'DE0'
    fault(&mut a, &rre(0x84, 5, 0), true); //              SFPC 5
    fault(&mut a, &[0xB2, 0x9D, 0x0D, 0xE0], true); //     LFPC X'DE0'
    // By EXECUTE, and without the control bit: the code 2, stored.
    a.put(&ld(0, 0));
    a.put(&ld(2, 1));
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); //                   EX 0,X'DF0'
    a.put(&[0xB7, 0x00, 0x0D, 0xC4]); //                   LCTL 0,0,X'DC4'
    fault(&mut a, &rre(0x1A, 0, 2), true);
    fault(&mut a, &[0xB2, 0x99, 0x00, 0x01], true); //     SRNM 1
    fault(&mut a, &rre(0x42, 2, 4), true); //              the code 2 before the pair
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(psws.len() <= 0x100);
    let numbers: Vec<u8> = VALUES.iter().flat_map(|n| n.to_be_bytes()).collect();
    let words: Vec<u8> = WORDS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "binary floating point",
        vec![
            a.part(),
            (u64::from(NUMBERS), numbers),
            (0x0DC0, words),
            (0x0DF0, rre(0x1A, 0, 2).to_vec()),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["basic-floating-point-extensions", "binary-floating-point"];
    p
}

/// z/Architecture's IEEE-exception simulation: LOAD FPC AND SIGNAL
/// and SET FPC AND SIGNAL, with the floating-point-control register
/// stored after each. Without the control bit, in the BC mode and in
/// the EC mode, the code 3; a signal in the BC mode, which stores no
/// code; no signaling flag; flags without their masks, and a flag of
/// the source's own with its mask; each of the five flags with its
/// mask, by both instructions; several at once, and an overflow and
/// an underflow with and without the inexact flag; a source with a
/// bit that the register does not assign, with a signal due; an
/// operand that is not in storage; by EXECUTE.
fn ieee_exception_simulation() -> Program {
    const WORDS: u32 = 0xC00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    let at = |op: [u8; 2], address: u32| [op[0], op[1], (address >> 8) as u8, address as u8];
    let mut words: Vec<u32> = Vec::new();
    let mut word = |value: u32| {
        let k = words.iter().position(|&w| w == value).unwrap_or_else(|| {
            words.push(value);
            words.len() - 1
        });
        WORDS + 4 * k as u32
    };
    let lctl = |address: u32| at([0xB7, 0x00], address);
    let lfpc = |address: u32| at([0xB2, 0x9D], address);
    let lfas = |address: u32| at([0xB2, 0xBD], address);
    let l = |r: u8, address: u32| at([0x58, r << 4], address);
    const SFASR_5: [u8; 4] = [0xB3, 0x85, 0x00, 0x50];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut stfpc = |a: &mut Code| {
        a.put(&[0xB2, 0x9C, (out >> 8) as u8, out as u8]);
        out += 4;
    };
    let mut fault = |a: &mut Code, insn: &[u8], ec: bool| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, if ec { 0x08 } else { 0 }, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let (on, off) = (word(0x0004_00E0), word(0x0000_00E0));

    // The BC mode. The control bit zero: the code 3, which is not
    // stored. Then a signal: the register has the source's code.
    fault(&mut a, &SFASR_5, false);
    a.put(&lctl(on));
    a.put(&lfpc(word(0x0080_0000)));
    fault(&mut a, &lfas(word(0x8000_5501)), false);
    stfpc(&mut a);
    // The EC mode from the next interruption on; the control bit zero:
    // the code 3, stored, and the register as it was.
    a.put(&lctl(off));
    fault(&mut a, &SFASR_5, true);
    fault(&mut a, &lfas(word(0xF8F8_5503)), true);
    a.put(&lctl(on));
    stfpc(&mut a);
    // No signaling flag: the source.
    a.put(&lfpc(word(0)));
    a.put(&lfas(word(0xF8F8_5503)));
    stfpc(&mut a);
    // Flags without their masks: ORed.
    a.put(&lfpc(word(0x00F8_0000)));
    a.put(&lfas(word(0x0000_AA01)));
    stfpc(&mut a);
    a.put(&l(5, word(0x0040_0002)));
    a.put(&SFASR_5);
    stfpc(&mut a);
    // A flag of the source's own with its mask: no signal.
    a.put(&lfpc(word(0)));
    a.put(&l(5, word(0x8080_0000)));
    a.put(&SFASR_5);
    stfpc(&mut a);
    // Each flag with its mask: by LFAS with a code and a mode in the
    // source, and by SFASR.
    for bit in 0..5 {
        a.put(&lfpc(word(0x0080_0000 >> bit)));
        fault(&mut a, &lfas(word(0x8000_0000 >> bit | 0x5502)), true);
        stfpc(&mut a);
    }
    for bit in 0..5 {
        a.put(&lfpc(word(0x0080_0000 >> bit)));
        a.put(&l(5, word(0x8000_0000 >> bit)));
        fault(&mut a, &SFASR_5, true);
        stfpc(&mut a);
    }
    // Several: the leftmost, an overflow with the inexact flag; an
    // overflow before an underflow, without it; an underflow whose
    // source has the inexact flag and its mask.
    a.put(&lfpc(word(0x00F8_0000)));
    fault(&mut a, &lfas(word(0x3800_0000)), true);
    stfpc(&mut a);
    a.put(&lfpc(word(0x0030_0000)));
    a.put(&l(5, word(0x3000_0000)));
    fault(&mut a, &SFASR_5, true);
    stfpc(&mut a);
    a.put(&lfpc(word(0x0010_0000)));
    fault(&mut a, &lfas(word(0x1808_0000)), true);
    stfpc(&mut a);
    // A bit that the register does not assign, with a signal due:
    // nothing changes.
    a.put(&lfpc(word(0x0080_0000)));
    fault(&mut a, &lfas(word(0x8000_0080)), true);
    stfpc(&mut a);
    a.put(&l(5, word(0x0200_0000)));
    fault(&mut a, &SFASR_5, true);
    stfpc(&mut a);
    // An operand beyond storage.
    a.put(&l(6, word(0x00FF_FFFC)));
    fault(&mut a, &[0xB2, 0xBD, 0x60, 0x00], true); //     LFAS 0(6)
    stfpc(&mut a);
    // By EXECUTE.
    a.put(&lfpc(word(0x0040_0000)));
    a.put(&l(5, word(0x4000_0000)));
    fault(&mut a, &[0x44, 0x00, 0x0D, 0xF0], true); //     EX 0,X'DF0'
    stfpc(&mut a);
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(psws.len() <= 0x100);
    assert!(words.len() <= 0x60);
    let words: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "ieee exception simulation",
        vec![
            a.part(),
            (u64::from(WORDS), words),
            (0x0DF0, SFASR_5.to_vec()),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec![
        "basic-floating-point-extensions",
        "binary-floating-point",
        "ieee-exception-simulation",
    ];
    p
}

/// z/Architecture's floating-point extension, with the
/// floating-point-control register stored after each group, and
/// registers 0, 2, 4 and 6, which the oracle's state shows. The
/// register's wider form by LFPC and SFPC, and a mode that is none;
/// SRNMB with every mode and with an address that it refuses, and SRNM
/// after the mode 7; the mode 7 in an addition, an overflow and a
/// difference of zero; the modifier 3 of LOAD FP INTEGER, CONVERT TO
/// FIXED and DIVIDE TO INTEGER; CONVERT FROM FIXED and LOAD ROUNDED by
/// each modifier; the IEEE-inexact-exception control with the inexact
/// mask; CONVERT FROM LOGICAL in the three formats; CONVERT TO LOGICAL
/// by every row of its figure, with the masks, and with a register
/// that is no pair; the quantum flag ORed in by LFAS; by EXECUTE.
///
/// What the oracle does otherwise than the manual is not in it (LOAD
/// ROUNDED with a modifier that is none, H87; the simulated quantum
/// exception, H88), nor the decimal rounding mode's bits (N18).
fn floating_point_extension() -> Program {
    const WORDS: u32 = 0xC00;
    const NUMBERS: u32 = 0xD00;
    const OUT: u32 = 0x900;
    const PSWS: u32 = 0xE00;
    const ONE: u64 = 0x3FF0_0000_0000_0000;
    const TWO: u64 = 0x4000_0000_0000_0000;
    const TWO_AND_A_HALF: u64 = 0x4004_0000_0000_0000;
    let at = |op: [u8; 2], address: u32| [op[0], op[1], (address >> 8) as u8, address as u8];
    let mut words: Vec<u32> = Vec::new();
    let mut word = |value: u32| {
        let k = words.iter().position(|&w| w == value).unwrap_or_else(|| {
            words.push(value);
            words.len() - 1
        });
        WORDS + 4 * k as u32
    };
    let mut numbers: Vec<u64> = Vec::new();
    let mut number = |value: u64| {
        let k = numbers.iter().position(|&n| n == value).unwrap_or_else(|| {
            numbers.push(value);
            numbers.len() - 1
        });
        NUMBERS + 8 * k as u32
    };
    let lctl = |address: u32| at([0xB7, 0x00], address);
    let lfpc = |address: u32| at([0xB2, 0x9D], address);
    let lfas = |address: u32| at([0xB2, 0xBD], address);
    let l = |r: u8, address: u32| at([0x58, r << 4], address);
    let ld = |r: u8, address: u32| at([0x68, r << 4], address);
    let le = |r: u8, address: u32| at([0x78, r << 4], address);
    let srnmb = |mode: u8| [0xB2, 0xB8, 0x00, mode];
    let rrf = |code: u8, high: u8, r1: u8, r2: u8| [0xB3, code, high, r1 << 4 | r2];
    const SFPC_5: [u8; 4] = [0xB3, 0x84, 0x00, 0x50];
    // CLFDBR 5,4,2, the target of EXECUTE.
    const TARGET: [u8; 4] = [0xB3, 0x9D, 0x40, 0x52];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut out = OUT;
    let mut stfpc = |a: &mut Code| {
        a.put(&[0xB2, 0x9C, (out >> 8) as u8, out as u8]);
        out += 4;
    };
    let mut fault = |a: &mut Code, insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0x08, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let (on, off) = (word(0x0004_00E0), word(0x0000_00E0));

    // Without the control bit SRNMB is the data exception with the code
    // 2, before its specification exception. The EC mode from here on.
    a.put(&lctl(off));
    fault(&mut a, &srnmb(4));
    a.put(&lctl(on));
    // The register's wider form, and what it refuses: a mode that is
    // none, a bit that is not assigned.
    a.put(&lfpc(word(0xFCFC_FF07)));
    stfpc(&mut a);
    a.put(&l(5, word(0x0404_0007)));
    a.put(&SFPC_5);
    stfpc(&mut a);
    fault(&mut a, &lfpc(word(0x0000_0005)));
    a.put(&l(5, word(0x0200_0000)));
    fault(&mut a, &SFPC_5);
    stfpc(&mut a);
    // SRNMB: every mode; the modes that are none; a one in bits 24-28
    // of the address. SRNM after the mode 7.
    a.put(&lfpc(word(0xFCFC_5500)));
    for mode in [1u8, 2, 3, 7, 0] {
        a.put(&srnmb(mode));
        stfpc(&mut a);
    }
    for mode in [4u8, 5, 6, 0x08, 0x87] {
        fault(&mut a, &srnmb(mode));
    }
    a.put(&srnmb(7));
    a.put(&[0xB2, 0x99, 0x00, 0x05]); //                   SRNM 5
    stfpc(&mut a);
    // The mode 7: 1 + 2^-53 has an odd last bit; the greatest number
    // times 2 stays the greatest; 1 - 1 is +0.
    a.put(&lfpc(word(7)));
    a.put(&ld(0, number(ONE)));
    a.put(&ld(2, number(0x3CA0_0000_0000_0000)));
    a.put(&rrf(0x1A, 0, 0, 2)); //                         ADBR 0,2
    a.put(&ld(4, number(0x7FEF_FFFF_FFFF_FFFF)));
    a.put(&ld(6, number(TWO)));
    a.put(&rrf(0x1C, 0, 4, 6)); //                         MDBR 4,6
    a.put(&rrf(0x1B, 0, 6, 6)); //                         SDBR 6,6
    stfpc(&mut a);
    // The modifier 3: 2.5 as an integer of its format and as a binary
    // integer; 5 divided by 2 to an integer.
    a.put(&lfpc(word(0)));
    a.put(&ld(2, number(TWO_AND_A_HALF)));
    a.put(&rrf(0x5F, 0x30, 0, 2)); //                      FIDBR 0,3,2
    a.put(&rrf(0x99, 0x30, 5, 2)); //                      CFDBR 5,3,2
    a.put(&ld(0, number(0x4014_0000_0000_0000)));
    a.put(&ld(4, number(TWO)));
    a.put(&rrf(0x5B, 0x63, 0, 4)); //                      DIDBR 0,6,4,3
    stfpc(&mut a);
    // CONVERT FROM FIXED of 2^24 + 1 and LOAD ROUNDED of 1 + 2^-24 by
    // each modifier.
    a.put(&l(5, word(0x0100_0001)));
    a.put(&ld(2, number(0x3FF0_0000_1000_0000)));
    for modifier in [0u8, 1, 3, 4, 5, 6, 7] {
        a.put(&lfpc(word(2)));
        a.put(&rrf(0x94, modifier << 4, 0, 5)); //         CEFBR 0,M3,5
        a.put(&rrf(0x44, modifier << 4, 4, 2)); //         LEDBR 4,M3,2
        stfpc(&mut a);
    }
    // The control: with the inexact mask no interruption, and one
    // without the control.
    a.put(&lfpc(word(0x0800_0000)));
    a.put(&rrf(0x99, 0x54, 5, 2)); //                      CFDBR 5,5,2,4
    a.put(&rrf(0x44, 0x5F, 4, 2)); //                      LEDBR 4,5,2,15
    a.put(&rrf(0x94, 0x54, 0, 5)); //                      CEFBR 0,5,5,4
    a.put(&ld(6, number(TWO_AND_A_HALF)));
    a.put(&rrf(0x5F, 0x54, 0, 6)); //                      FIDBR 0,5,6,4
    stfpc(&mut a);
    fault(&mut a, &rrf(0x99, 0x5B, 5, 6)); //              CFDBR 5,5,6,11
    stfpc(&mut a);
    // CONVERT FROM LOGICAL of X'FFFFFFFF': inexact in the short format
    // alone; by a modifier; with the control; and what it refuses.
    a.put(&lfpc(word(0)));
    a.put(&l(5, word(0xFFFF_FFFF)));
    a.put(&rrf(0x90, 0x00, 0, 5)); //                      CELFBR 0,0,5
    a.put(&rrf(0x91, 0x00, 2, 5)); //                      CDLFBR 2,0,5
    a.put(&rrf(0x92, 0x00, 4, 5)); //                      CXLFBR 4,0,5
    stfpc(&mut a);
    a.put(&lfpc(word(0)));
    a.put(&rrf(0x90, 0x30, 0, 5)); //                      CELFBR 0,3,5
    a.put(&rrf(0x90, 0x64, 2, 5)); //                      CELFBR 2,6,5,4
    stfpc(&mut a);
    fault(&mut a, &rrf(0x90, 0x20, 0, 5)); //              CELFBR 0,2,5
    fault(&mut a, &rrf(0x92, 0x00, 2, 5)); //              CXLFBR 2,0,5
    // CONVERT TO LOGICAL by its figure.
    for (value, modifier) in [
        (0u64, 5u8),
        (TWO_AND_A_HALF, 4),
        (TWO_AND_A_HALF, 6),
        (TWO_AND_A_HALF, 3),
        (0xBFD0_0000_0000_0000, 5),
        (0xBFD0_0000_0000_0000, 7),
        (0xBFF8_0000_0000_0000, 5),
        (0x41EF_FFFF_FFF0_0000, 5),
        (0x41EF_FFFF_FFF0_0000, 6),
        (0x41F0_0000_0000_0000, 5),
        (0x7FF0_0000_0000_0000, 5),
        (0xFFF0_0000_0000_0000, 5),
        (0x7FF8_0000_0000_0000, 5),
    ] {
        a.put(&lfpc(word(0)));
        a.put(&ld(2, number(value)));
        a.put(&rrf(0x9D, modifier << 4, 5, 2)); //         CLFDBR 5,M3,2
        stfpc(&mut a);
    }
    a.put(&lfpc(word(0)));
    a.put(&le(2, word(0x4060_0000)));
    a.put(&rrf(0x9C, 0x10, 5, 2)); //                      CLFEBR 5,1,2
    a.put(&ld(4, number(0x4000_8000_0000_0000)));
    a.put(&ld(6, number(0)));
    a.put(&rrf(0x9E, 0x50, 7, 4)); //                      CLFXBR 7,5,4
    stfpc(&mut a);
    // With the masks: an invalid operation; an inexact result, with
    // the code 0C and with 08; the control.
    a.put(&lfpc(word(0x8000_0000)));
    a.put(&ld(2, number(0xBFF8_0000_0000_0000)));
    fault(&mut a, &rrf(0x9D, 0x50, 5, 2)); //              CLFDBR 5,5,2
    stfpc(&mut a);
    a.put(&lfpc(word(0x0800_0000)));
    a.put(&ld(2, number(TWO_AND_A_HALF)));
    fault(&mut a, &rrf(0x9D, 0x60, 5, 2)); //              CLFDBR 5,6,2
    stfpc(&mut a);
    fault(&mut a, &rrf(0x9D, 0x40, 5, 2)); //              CLFDBR 5,4,2
    stfpc(&mut a);
    a.put(&rrf(0x9D, 0x44, 5, 2)); //                      CLFDBR 5,4,2,4
    a.put(&ld(2, number(0xBFF8_0000_0000_0000)));
    a.put(&rrf(0x9D, 0x54, 5, 2)); //                      CLFDBR 5,5,2,4
    stfpc(&mut a);
    // A modifier that is none, and a second operand that is no pair.
    fault(&mut a, &rrf(0x9D, 0x80, 5, 2)); //              CLFDBR 5,8,2
    fault(&mut a, &rrf(0x9E, 0x50, 5, 2)); //              CLFXBR 5,5,2
    // The quantum flag of before is ORed into LFAS's source; a mode
    // that is none.
    a.put(&lfpc(word(0x0004_0000)));
    a.put(&lfas(word(0x0000_5503)));
    stfpc(&mut a);
    fault(&mut a, &lfas(word(0x0000_0006)));
    stfpc(&mut a);
    // By EXECUTE.
    a.put(&lfpc(word(0)));
    a.put(&ld(2, number(TWO_AND_A_HALF)));
    a.put(&[0x44, 0x00, 0x0D, 0xF0]); //                   EX 0,X'DF0'
    stfpc(&mut a);
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                   LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(out <= 0xA00, "{out:X}");
    assert!(psws.len() <= 0x100);
    assert!(words.len() <= 0x40);
    assert!(numbers.len() <= 0x1E);
    let words: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let numbers: Vec<u8> = numbers.iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut p = Program::new(
        "floating point extension",
        vec![
            a.part(),
            (u64::from(WORDS), words),
            (u64::from(NUMBERS), numbers),
            (0x0DF0, TARGET.to_vec()),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec![
        "basic-floating-point-extensions",
        "binary-floating-point",
        "ieee-exception-simulation",
        "floating-point-extension",
    ];
    p
}

/// The message-security assist's base and its DEA facility: KM, KMC and KMAC
/// with DEA, TDEA-128 and TDEA-192, enciphering and deciphering; KIMD and
/// KLMD with SHA-1, KLMD's padding of 3, 56, 63 and 119 bytes, the two whose
/// padding takes two blocks from the condition codes 2 and 1, the last also
/// from condition code 3, which makes the padding an execution of its own; R1
/// that KMAC and KIMD ignore; a length of zero. The special conditions, each
/// a specification exception: R2 odd or zero, R1 odd, the modifier bit of
/// KIMD, codes that no model has, a length that is no multiple of the block.
/// Condition code 3 after 16K bytes, and the next execution. An exception
/// that terminates in the middle of an execution: KM's first operand
/// protected from its third block of 2K on, with the PSW key 8; KMAC's second
/// operand at the end of storage; and KMAC's chaining value store-protected,
/// before any progress.
///
/// What the oracle has beyond that assist is left out: the queries,
/// whose status words show its extensions, and the extensions' codes.
/// So is what it does otherwise than the manual: a KLMD that ends with
/// whole blocks (H93), ones in bits 0-7 of an address register (H94),
/// PER (H95).
fn message_security_assist() -> Program {
    const PARAMETERS: u32 = 0x800;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const KEYS: [u64; 3] = [
        0x0123_4567_89AB_CDEF,
        0x2345_6789_ABCD_EF01,
        0x4567_89AB_CDEF_0123,
    ];
    const IV: u64 = 0x1234_5678_90AB_CDEF;
    const SHA1_IV: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    const CONSTANTS: [u32; 17] = [
        0x0000_1000, //  0 the base of the branches
        0x0000_3000, //  1 the results
        0x0001_0000, //  2 the long second operand
        0x0002_0000, //  3 the long first operand
        0x0000_4010, //  4 KM's and KMC's long length
        0x0000_8000, //  5 KIMD's long length
        0x0003_0000, //  6 the first operand, protected from X'31000'
        0x0000_2000, //  7 its length
        0x000F_FF00, //  8 256 bytes before the end of storage
        0x0000_0200, //  9 KMAC's length there
        0x0000_3100, // 10 results
        0x0000_3200, // 11
        0x0000_3300, // 12
        0x0000_3400, // 13
        0x3000_0000, // 14 condition code 3, for SPM
        0x1000_0000, // 15 condition code 1
        0x2000_0000, // 16 condition code 2
    ];
    let rre = |op: u8, r1: u8, r2: u8| [0xB9, op, 0x00, r1 << 4 | r2];
    let (kmac, km, kmc, kimd, klmd) = (0x1Eu8, 0x2Eu8, 0x2Fu8, 0x3Eu8, 0x3Fu8);
    let la = |a: &mut Code, r: u8, v: u32| a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
    let l = |a: &mut Code, r: u8, k: u8| a.put(&[0x58, r << 4, (WORDS >> 8) as u8, 4 * k]);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    // An instruction that ends with a program interruption, after
    // `before` (the program new PSW is stored first, with the PSW key 0).
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    // The parameter blocks: KM's keys, KMC's and KMAC's chaining values
    // and keys, SHA-1's chaining values and message bit lengths.
    let key_bytes =
        |n: usize| -> Vec<u8> { KEYS[..n].iter().flat_map(|k| k.to_be_bytes()).collect() };
    let mut parameters: Vec<u8> = Vec::new();
    let place = |p: &mut Vec<u8>, at: u32, bytes: &[u8]| {
        let at = (at - PARAMETERS) as usize;
        if p.len() < at + bytes.len() {
            p.resize(at + bytes.len(), 0);
        }
        p[at..at + bytes.len()].copy_from_slice(bytes);
    };
    let sha = |mbl: Option<u64>| -> Vec<u8> {
        let mut v: Vec<u8> = SHA1_IV.iter().flat_map(|w| w.to_be_bytes()).collect();
        if let Some(bits) = mbl {
            v.extend(bits.to_be_bytes());
        }
        v
    };
    let with = |first: u64, n: usize| -> Vec<u8> {
        let mut v = first.to_be_bytes().to_vec();
        v.extend(key_bytes(n));
        v
    };
    place(&mut parameters, 0x800, &key_bytes(1));
    place(&mut parameters, 0x808, &key_bytes(2));
    place(&mut parameters, 0x818, &key_bytes(3));
    place(&mut parameters, 0x830, &with(IV, 1));
    place(&mut parameters, 0x840, &with(IV, 2));
    place(&mut parameters, 0x858, &with(IV, 3));
    place(&mut parameters, 0x878, &with(0, 1));
    place(&mut parameters, 0x888, &with(0, 2));
    place(&mut parameters, 0x8A0, &with(0, 3));
    place(&mut parameters, 0x8C0, &sha(None));
    place(&mut parameters, 0x8E0, &sha(Some(24)));
    place(&mut parameters, 0x900, &sha(Some(119 * 8)));
    place(&mut parameters, 0x920, &sha(Some(56 * 8)));
    place(&mut parameters, 0x940, &sha(Some(63 * 8)));
    place(&mut parameters, 0x960, &with(0, 1));
    place(&mut parameters, 0x970, &sha(None));
    place(&mut parameters, 0x990, &with(IV, 1));

    l(&mut a, 15, 0);
    // KM: DEA enciphering "Now is the time for all " and deciphering it
    // back; TDEA-128; TDEA-192 there and back.
    for (code, p, first, second, from) in [
        (1u32, 0x800u32, 1u8, None, DATA),
        (0x81, 0x800, 10, Some(1u8), 0),
        (2, 0x808, 11, None, DATA),
        (3, 0x818, 12, None, DATA + 0x18),
        (0x83, 0x818, 13, Some(12), 0),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, first);
        match second {
            Some(k) => l(&mut a, 4, k),
            None => la(&mut a, 4, from),
        }
        la(&mut a, 5, 24);
        a.put(&rre(km, 2, 4));
    }
    // KMC: the same, the chaining value stored; KMAC with R1 = 1, which
    // it ignores.
    for (op, code, p, first, from) in [
        (kmc, 1u32, 0x830u32, 1u8, DATA),
        (kmc, 2, 0x840, 11, DATA),
        (kmc, 3, 0x858, 12, DATA + 0x18),
        (kmac, 1, 0x878, 1, DATA),
        (kmac, 2, 0x888, 1, DATA),
        (kmac, 3, 0x8A0, 1, DATA + 0x18),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, first);
        la(&mut a, 4, from);
        la(&mut a, 5, 24);
        a.put(&rre(op, if op == kmac { 1 } else { 2 }, 4));
    }
    // KMC deciphering what it enciphered, from the same chaining value.
    la(&mut a, 0, 0x81);
    la(&mut a, 1, 0x990);
    l(&mut a, 2, 13);
    l(&mut a, 4, 1);
    la(&mut a, 5, 24);
    a.put(&rre(kmc, 2, 4));
    // KIMD of 128 bytes with R1 = 0; KLMD of "abc", of 56 and 63 bytes,
    // and of 119: a whole block, condition code 3, then the padding.
    la(&mut a, 0, 1);
    la(&mut a, 1, 0x8C0);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 128);
    a.put(&rre(kimd, 0, 4));
    // The two of 56 and 63 bytes, whose padding takes two blocks, from
    // the condition codes 2 and 1 that another instruction left.
    for (p, from, length, cc) in [
        (0x8E0u32, DATA + 0x30, 3u32, None),
        (0x920, 0xB00, 56, Some(16u8)),
        (0x940, 0xB00, 63, Some(15)),
    ] {
        la(&mut a, 1, p);
        la(&mut a, 4, from);
        la(&mut a, 5, length);
        if let Some(k) = cc {
            l(&mut a, 9, k);
            a.put(&[0x04, 0x90]); //                             SPM 9
        }
        a.put(&rre(klmd, 2, 4));
    }
    la(&mut a, 1, 0x900);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 119);
    a.until_done(rre(klmd, 2, 4));
    // The same from condition code 3: the padding in an execution of
    // its own (as on the oracle).
    place(&mut parameters, 0x9A0, &sha(Some(119 * 8)));
    la(&mut a, 1, 0x9A0);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 119);
    l(&mut a, 9, 14);
    a.put(&[0x04, 0x90]); //                                 SPM 9
    a.until_done(rre(klmd, 2, 4));
    // A length of zero: condition code 0, nothing accessed.
    la(&mut a, 5, 0);
    l(&mut a, 1, 8);
    a.put(&rre(km, 2, 4));
    // The special conditions, from condition code 0.
    la(&mut a, 1, 0x800);
    la(&mut a, 5, 64);
    fault(&mut a, &[], &rre(km, 2, 5));
    fault(&mut a, &[], &rre(km, 3, 4));
    fault(&mut a, &[], &rre(kmc, 0, 4));
    fault(&mut a, &[], &rre(kimd, 2, 0));
    la(&mut a, 0, 0x81);
    fault(&mut a, &[], &rre(kimd, 2, 4));
    fault(&mut a, &[], &rre(kmac, 2, 4));
    for code in [4u32, 5, 127] {
        la(&mut a, 0, code);
        fault(&mut a, &[], &rre(km, 2, 4));
        fault(&mut a, &[], &rre(klmd, 2, 4));
    }
    la(&mut a, 0, 1);
    la(&mut a, 5, 7);
    fault(&mut a, &[], &rre(km, 2, 4));
    la(&mut a, 5, 63);
    fault(&mut a, &[], &rre(kimd, 2, 4));
    // 16K bytes an execution: KM, KMC and KIMD.
    for (op, p, length) in [(km, 0x800u32, 4u8), (kmc, 0x960, 4), (kimd, 0x970, 5)] {
        la(&mut a, 1, p);
        l(&mut a, 2, 3);
        l(&mut a, 4, 2);
        l(&mut a, 5, length);
        a.until_done(rre(op, 2, 4));
    }
    // The PSW key 8: KM's first operand protected from X'31000' on,
    // after two blocks of 2K; KMAC's chaining value store-protected.
    let spka = [0xB2, 0x0A, 0x00, 0x80]; //                   SPKA X'80'
    la(&mut a, 1, 0x800);
    l(&mut a, 2, 6);
    l(&mut a, 4, 2);
    l(&mut a, 5, 7);
    fault(&mut a, &spka, &rre(km, 2, 4));
    la(&mut a, 1, 0x878);
    fault(&mut a, &spka, &rre(kmac, 2, 4));
    // KMAC's second operand to the end of storage and beyond.
    la(&mut a, 1, 0x878);
    l(&mut a, 4, 8);
    l(&mut a, 5, 9);
    fault(&mut a, &[], &rre(kmac, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(parameters.len() <= 0x200);
    assert!(psws.len() <= 0x100);
    let mut data = b"Now is the time for all The qufck brown fox jumpabc".to_vec();
    data.resize(0x100, 0);
    data.extend((0..128u8).map(|b| b.wrapping_mul(7)));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "message security assist",
        vec![
            a.part(),
            (u64::from(PARAMETERS), parameters),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.keys = vec![
        (0x30000, 0x80),
        (0x30800, 0x80),
        (0x31000, 0x90),
        (0x31800, 0x90),
    ];
    p.facilities = vec!["message-security-assist", "msa-dea"];
    p
}

/// The message-security assist's extension 1: AES-128 of KM and KMC
/// enciphering and deciphering (SP 800-38A's vectors); KMC's
/// pseudo-random-number generator, with the modifier and in place;
/// SHA-256 of KIMD and KLMD, the padding of 3, 56 and 63 bytes from the
/// condition codes 0, 2 and 1, of 119 from condition code 3, and SHA-224
/// by its initial value. The special conditions of the lengths. Condition
/// code 3 after 16K bytes. KM-AES-128's first operand protected from its
/// third block of 2K on, a block of 16 bytes across it.
///
/// The queries are not in it, as in the base's program: the oracle's
/// show its other extensions (N21).
fn msa_extension_1() -> Program {
    const PARAMETERS: u32 = 0x800;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 12] = [
        0x0000_1000, //  0 the base of the branches
        0x0000_3000, //  1 results
        0x0000_3100, //  2
        0x0000_3200, //  3
        0x0001_0000, //  4 the long second operand
        0x0002_0000, //  5 the long first operand
        0x0000_4010, //  6 KM-AES-128's long length
        0x0000_4008, //  7 the generator's
        0x0000_8000, //  8 KIMD's
        0x0003_0008, //  9 the first operand, protected from X'31000'
        0x0000_2000, // 10 its length
        0x3000_0000, // 11 condition code 3, for SPM
    ];
    let hex = |s: &str| -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    };
    let rre = |op: u8, r1: u8, r2: u8| [0xB9, op, 0x00, r1 << 4 | r2];
    let (km, kmc, kimd, klmd) = (0x2Eu8, 0x2Fu8, 0x3Eu8, 0x3Fu8);
    let la = |a: &mut Code, r: u8, v: u32| a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
    let l = |a: &mut Code, r: u8, k: u8| a.put(&[0x58, r << 4, (WORDS >> 8) as u8, 4 * k]);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let key = hex("2B7E151628AED2A6ABF7158809CF4F3C");
    let iv = hex("000102030405060708090A0B0C0D0E0F");
    let sha256 = hex("6A09E667BB67AE853C6EF372A54FF53A510E527F9B05688C1F83D9AB5BE0CD19");
    let sha224 = hex("C1059ED8367CD5073070DD17F70E5939FFC00B316858151164F98FA7BEFA4FA4");
    let mut parameters: Vec<u8> = Vec::new();
    let place = |p: &mut Vec<u8>, at: u32, bytes: &[u8]| {
        let at = (at - PARAMETERS) as usize;
        if p.len() < at + bytes.len() {
            p.resize(at + bytes.len(), 0);
        }
        p[at..at + bytes.len()].copy_from_slice(bytes);
    };
    let join = |a: &[u8], b: &[u8]| [a, b].concat();
    let prng = hex("1122334455667788 0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
    place(&mut parameters, 0x800, &key);
    place(&mut parameters, 0x810, &join(&iv, &key));
    place(&mut parameters, 0x830, &join(&iv, &key));
    place(&mut parameters, 0x850, &prng);
    place(&mut parameters, 0x870, &prng);
    place(&mut parameters, 0x890, &prng);
    place(&mut parameters, 0x8B0, &sha256);
    for (at, n, iv) in [
        (0x8D0u32, 3u64, &sha256),
        (0x8F8, 56, &sha256),
        (0x920, 63, &sha256),
        (0x948, 119, &sha256),
        (0x970, 3, &sha224),
    ] {
        place(&mut parameters, at, &join(iv, &(n * 8).to_be_bytes()));
    }
    place(&mut parameters, 0x998, &join(&iv, &key));
    place(&mut parameters, 0x9B8, &prng);
    place(&mut parameters, 0x9D8, &sha256);

    l(&mut a, 15, 0);
    // KM-AES-128 there and back; KMC-AES-128 there and back.
    for (op, code, p, first, second) in [
        (km, 18u32, 0x800u32, 1u8, None),
        (km, 0x80 | 18, 0x800, 2, Some(1u8)),
        (kmc, 18, 0x810, 1, None),
        (kmc, 0x80 | 18, 0x830, 3, Some(1)),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, first);
        match second {
            Some(k) => l(&mut a, 4, k),
            None => la(&mut a, 4, DATA),
        }
        la(&mut a, 5, 64);
        a.put(&rre(op, 2, 4));
    }
    // The generator: with the modifier, and in place with R1 = R2.
    for (code, p, r1) in [
        (67u32, 0x850u32, 2u8),
        (0x80 | 67, 0x870, 2),
        (67, 0x890, 4),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, 2);
        la(&mut a, 4, DATA + 0x40);
        la(&mut a, 5, 24);
        a.put(&rre(kmc, r1, 4));
    }
    // KIMD-SHA-256 of 128 bytes; KLMD-SHA-256 of 3, 56, 63 and 119
    // bytes, the 56 and 63 from the condition codes 2 and 1, the 119 from
    // 3, and SHA-224 by its initial value.
    la(&mut a, 0, 2);
    la(&mut a, 1, 0x8B0);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 128);
    a.put(&rre(kimd, 0, 4));
    for (p, from, length, cc) in [
        (0x8D0u32, DATA + 0x60, 3u32, None),
        (0x8F8, 0xB00, 56, Some(0x2000_0000u32)),
        (0x920, 0xB00, 63, Some(0x1000_0000)),
        (0x970, DATA + 0x60, 3, None),
    ] {
        la(&mut a, 1, p);
        la(&mut a, 4, from);
        la(&mut a, 5, length);
        if let Some(c) = cc {
            // The condition code before: LA 9, SLL 9,28 and SPM 9.
            a.put(&[0x41, 0x90, 0x00, (c >> 28) as u8]); //       LA 9,cc
            a.put(&[0x89, 0x90, 0x00, 28]); //                    SLL 9,28
            a.put(&[0x04, 0x90]); //                              SPM 9
        }
        a.put(&rre(klmd, 2, 4));
    }
    la(&mut a, 1, 0x948);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 119);
    l(&mut a, 9, 11);
    a.put(&[0x04, 0x90]); //                                 SPM 9
    a.until_done(rre(klmd, 2, 4));
    // The special conditions of the lengths.
    la(&mut a, 1, 0x800);
    for (op, code, length) in [
        (km, 18u32, 8u32),
        (kmc, 18, 24),
        (kmc, 67, 7),
        (kimd, 2, 32),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 5, length);
        fault(&mut a, &[], &rre(op, 2, 4));
    }
    // 16K bytes an execution: KM-AES-128, the generator, KIMD-SHA-256.
    for (op, code, p, length) in [
        (km, 18u32, 0x800u32, 6u8),
        (kmc, 67, 0x9B8, 7),
        (kimd, 2, 0x9D8, 8),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, 5);
        l(&mut a, 4, 4);
        l(&mut a, 5, length);
        a.until_done(rre(op, 2, 4));
    }
    // The PSW key 8: KM-AES-128's first operand protected from X'31000'.
    let spka = [0xB2, 0x0A, 0x00, 0x80]; //                   SPKA X'80'
    la(&mut a, 0, 18);
    la(&mut a, 1, 0x800);
    l(&mut a, 2, 9);
    l(&mut a, 4, 4);
    l(&mut a, 5, 10);
    fault(&mut a, &spka, &rre(km, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(parameters.len() <= 0x200);
    assert!(psws.len() <= 0x100);
    let mut data = hex(
        "6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51
         30C81C46A35CE411E5FBC1191A0A52EF F69F2445DF4F9B17AD2B417BE66C3710",
    );
    data.extend(b"Now is the time for all ");
    data.resize(0x60, 0);
    data.extend(b"abc");
    data.resize(0x100, 0);
    data.extend((0..128u8).map(|b| b.wrapping_mul(7)));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "msa extension 1",
        vec![
            a.part(),
            (u64::from(PARAMETERS), parameters),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.keys = vec![
        (0x30000, 0x80),
        (0x30800, 0x80),
        (0x31000, 0x90),
        (0x31800, 0x90),
    ];
    p.facilities = vec!["message-security-assist", "msa-dea", "msa-extension-1"];
    p
}

/// The message-security assist's extension 2: AES-192 and AES-256 of KM
/// and KMC enciphering and deciphering (FIPS 197's and SP 800-38A's
/// vectors); SHA-512 of KIMD and KLMD, the padding of 3, 111, 112 and 127
/// bytes from the condition codes 0, 1 and 2, of 239 from condition code
/// 3, a message bit length with ones in its high half, and SHA-384 by its
/// initial value. The special conditions of the lengths. Condition code 3
/// after 16K bytes, and KLMD's padding of 64 bytes after 16K with them.
/// Under the PSW key 8, KIMD-SHA-512 with its parameter block in storage
/// of the key 0, and with it in storage of the key 8 and the second
/// operand fetch-protected from its third block of 2K on, a block of 128
/// bytes across it.
///
/// The queries are not in it, as in the base's program (N21).
fn msa_extension_2() -> Program {
    const PARAMETERS: u32 = 0x400;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 11] = [
        0x0000_1000, //  0 the base of the branches
        0x0000_3000, //  1 results
        0x0000_3100, //  2
        0x0001_0000, //  3 the long second operand
        0x0002_0000, //  4 the long first operand
        0x0000_4010, //  5 KM-AES-256's long length
        0x0000_8000, //  6 KIMD's
        0x0000_4040, //  7 KLMD's
        0x3000_0000, //  8 condition code 3, for SPM
        0x0003_0040, //  9 the second operand, fetch-protected from X'31000'
        0x0003_0000, // 10 the parameter block in storage of the key 8
    ];
    let hex = |s: &str| -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    };
    let rre = |op: u8, r1: u8, r2: u8| [0xB9, op, 0x00, r1 << 4 | r2];
    let (km, kmc, kimd, klmd) = (0x2Eu8, 0x2Fu8, 0x3Eu8, 0x3Fu8);
    let la = |a: &mut Code, r: u8, v: u32| a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
    let l = |a: &mut Code, r: u8, k: u8| a.put(&[0x58, r << 4, (WORDS >> 8) as u8, 4 * k]);
    let spm = |a: &mut Code, cc: u8| {
        a.put(&[0x41, 0x90, 0x00, cc]); //                       LA 9,cc
        a.put(&[0x89, 0x90, 0x00, 28]); //                       SLL 9,28
        a.put(&[0x04, 0x90]); //                                 SPM 9
    };
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let k192 = hex("000102030405060708090A0B0C0D0E0F1011121314151617");
    let k256 = hex("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F");
    let s192 = hex("8E73B0F7DA0E6452C810F32B809079E562F8EAD2522C6B7B");
    let s256 = hex("603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4");
    let iv = hex("000102030405060708090A0B0C0D0E0F");
    let sha512 = hex(
        "6A09E667F3BCC908BB67AE8584CAA73B3C6EF372FE94F82BA54FF53A5F1D36F1
         510E527FADE682D19B05688C2B3E6C1F1F83D9ABFB41BD6B5BE0CD19137E2179",
    );
    let sha384 = hex(
        "CBBB9D5DC1059ED8629A292A367CD5079159015A3070DD17152FECD8F70E5939
         67332667FFC00B318EB44A8768581511DB0C2E0D64F98FA747B5481DBEFA4FA4",
    );
    let mut parameters: Vec<u8> = Vec::new();
    let place = |p: &mut Vec<u8>, at: u32, bytes: &[u8]| {
        let at = (at - PARAMETERS) as usize;
        if p.len() < at + bytes.len() {
            p.resize(at + bytes.len(), 0);
        }
        p[at..at + bytes.len()].copy_from_slice(bytes);
    };
    let join = |a: &[u8], b: &[u8]| [a, b].concat();
    let mbl = |high: u64, bytes: u64| join(&high.to_be_bytes(), &(bytes * 8).to_be_bytes());
    place(&mut parameters, 0x400, &k192);
    place(&mut parameters, 0x418, &k256);
    place(&mut parameters, 0x438, &join(&iv, &s192));
    place(&mut parameters, 0x460, &join(&iv, &s256));
    place(&mut parameters, 0x490, &join(&iv, &s256));
    for (at, high, n, iv) in [
        (0x4C0u32, 0u64, 3u64, &sha512),
        (0x510, 0, 111, &sha512),
        (0x560, 0, 112, &sha512),
        (0x5B0, 0, 127, &sha512),
        (0x600, 0, 239, &sha512),
        (0x650, 1, 3, &sha512),
        (0x6A0, 0, 3, &sha384),
        (0x6F0, 0, 0x4040, &sha512),
    ] {
        place(&mut parameters, at, &join(iv, &mbl(high, n)));
    }
    place(&mut parameters, 0x740, &sha512);
    place(&mut parameters, 0x780, &sha512);

    l(&mut a, 15, 0);
    // KM-AES-192 and KM-AES-256 there and back.
    for (code, p, first, second) in [
        (19u32, 0x400u32, 1u8, None),
        (0x80 | 19, 0x400, 2, Some(1u8)),
        (20, 0x418, 1, None),
        (0x80 | 20, 0x418, 2, Some(1)),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, first);
        match second {
            Some(k) => l(&mut a, 4, k),
            None => la(&mut a, 4, DATA),
        }
        la(&mut a, 5, 16);
        a.put(&rre(km, 2, 4));
    }
    // KMC-AES-192 and KMC-AES-256 of SP 800-38A's text; KMC-AES-256
    // deciphering it back.
    for (code, p, first, second) in [
        (19u32, 0x438u32, 1u8, None),
        (20, 0x460, 1, None),
        (0x80 | 20, 0x490, 2, Some(1u8)),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, first);
        match second {
            Some(k) => l(&mut a, 4, k),
            None => la(&mut a, 4, DATA + 0x10),
        }
        la(&mut a, 5, 64);
        a.put(&rre(kmc, 2, 4));
    }
    // KIMD-SHA-512 of 256 bytes; KLMD-SHA-512 of 3, 111, 112 and 127
    // bytes, from the condition codes 0, 1 and 2; of "abc" with ones in
    // the length's high half; SHA-384; and of 239 from condition code 3.
    la(&mut a, 0, 3);
    la(&mut a, 1, 0x740);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 256);
    a.put(&rre(kimd, 0, 4));
    for (p, from, length, cc) in [
        (0x4C0u32, DATA + 0x60, 3u32, None),
        (0x510, 0xB00, 111, Some(1u8)),
        (0x560, 0xB00, 112, Some(2)),
        (0x5B0, 0xB00, 127, Some(1)),
        (0x650, DATA + 0x60, 3, None),
        (0x6A0, DATA + 0x60, 3, None),
    ] {
        la(&mut a, 1, p);
        la(&mut a, 4, from);
        la(&mut a, 5, length);
        if let Some(cc) = cc {
            spm(&mut a, cc);
        }
        a.put(&rre(klmd, 2, 4));
    }
    la(&mut a, 1, 0x600);
    la(&mut a, 4, 0xB00);
    la(&mut a, 5, 239);
    l(&mut a, 9, 8);
    a.put(&[0x04, 0x90]); //                                 SPM 9
    a.until_done(rre(klmd, 2, 4));
    // The special conditions of the lengths.
    la(&mut a, 1, 0x400);
    for (op, code, length) in [
        (kimd, 3u32, 64u32),
        (kimd, 3, 192),
        (km, 19, 8),
        (kmc, 20, 24),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 5, length);
        fault(&mut a, &[], &rre(op, 2, 4));
    }
    // 16K bytes an execution: KM-AES-256 and KIMD-SHA-512; KLMD-SHA-512
    // of X'4040' bytes from condition code 0, in one execution.
    for (op, code, p, length) in [(km, 20u32, 0x418u32, 5u8), (kimd, 3, 0x780, 6)] {
        la(&mut a, 0, code);
        la(&mut a, 1, p);
        l(&mut a, 2, 4);
        l(&mut a, 4, 3);
        l(&mut a, 5, length);
        a.until_done(rre(op, 2, 4));
    }
    la(&mut a, 0, 3);
    la(&mut a, 1, 0x6F0);
    l(&mut a, 4, 3);
    l(&mut a, 5, 7);
    spm(&mut a, 0);
    a.until_done(rre(klmd, 2, 4));
    // The PSW key 8: KIMD-SHA-512's parameter block in storage of the key
    // 0, and then in storage of the key 8 with the second operand
    // fetch-protected from X'31000' on.
    let spka = [0xB2, 0x0A, 0x00, 0x80]; //                   SPKA X'80'
    la(&mut a, 0, 3);
    la(&mut a, 1, 0x780);
    l(&mut a, 4, 9);
    l(&mut a, 5, 6);
    fault(&mut a, &spka, &rre(kimd, 2, 4));
    l(&mut a, 1, 10);
    fault(&mut a, &spka, &rre(kimd, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(parameters.len() <= 0x600);
    assert!(psws.len() <= 0x100);
    let mut data = hex("00112233445566778899AABBCCDDEEFF");
    data.extend(hex(
        "6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51
         30C81C46A35CE411E5FBC1191A0A52EF F69F2445DF4F9B17AD2B417BE66C3710",
    ));
    data.resize(0x60, 0);
    data.extend(b"abc");
    data.resize(0x100, 0);
    data.extend((0..=255u8).map(|b| b.wrapping_mul(7)));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "msa extension 2",
        vec![
            a.part(),
            (u64::from(PARAMETERS), parameters),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3_0000, sha512),
        ],
    );
    p.keys = vec![
        (0x30000, 0x80),
        (0x30800, 0x80),
        (0x31000, 0x98),
        (0x31800, 0x98),
    ];
    p.facilities = vec![
        "message-security-assist",
        "msa-dea",
        "msa-extension-1",
        "msa-extension-2",
    ];
    p
}

/// The message-security assist's extension 3: PCKMO's query and its six
/// functions, from the condition code 2, which they leave; each wrapped
/// block used by KM, KMC and KMAC with the encrypted key, which give the
/// clear keys' answers (FIPS 81, SP 800-67, FIPS 197, SP 800-38A); a
/// verification pattern with a byte changed: condition code 1, with a
/// zero length condition code 0, with the first operand store-protected
/// condition code 1 too, with KMC's chaining value store-protected the
/// exception; PCKMO's special conditions and its block across a 2K
/// boundary into protected storage, which stores nothing; condition code
/// 3 after 16K bytes with an encrypted AES key.
///
/// The wrapped keys and the patterns are each machine's own (N22): the
/// blocks are not compared, what is made with them is.
fn msa_extension_3() -> Program {
    const PARAMETERS: u32 = 0x400;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 9] = [
        0x0000_1000, //  0 the base of the branches
        0x0000_3000, //  1 results
        0x0000_3100, //  2
        0x0001_0000, //  3 the long second operand
        0x0002_0000, //  4 the long first operand
        0x0000_4010, //  5 KM-AES-256's long length
        0x0003_1000, //  6 the first operand, store-protected
        0x0003_07F8, //  7 PCKMO's block across X'30800'
        0x0000_3200, //  8 results
    ];
    let hex = |s: &str| -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    };
    let rre = |op: u8, r1: u8, r2: u8| [0xB9, op, 0x00, r1 << 4 | r2];
    let (km, kmc, kmac) = (0x2Eu8, 0x2Fu8, 0x1Eu8);
    let pckmo = [0xB9, 0x28, 0x00, 0x00];
    let la = |a: &mut Code, r: u8, v: u32| a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
    let l = |a: &mut Code, r: u8, k: u8| a.put(&[0x58, r << 4, (WORDS >> 8) as u8, 4 * k]);
    let spm = |a: &mut Code, cc: u8| {
        a.put(&[0x41, 0x90, 0x00, cc]); //                       LA 9,cc
        a.put(&[0x89, 0x90, 0x00, 28]); //                       SLL 9,28
        a.put(&[0x04, 0x90]); //                                 SPM 9
    };
    let spka = |a: &mut Code, key: u8| a.put(&[0xB2, 0x0A, 0x00, key << 4]);
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let k1 = hex("0123456789ABCDEF");
    let t128 = hex("0123456789ABCDEF 23456789ABCDEF01");
    let t192 = hex("0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
    let a128 = hex("000102030405060708090A0B0C0D0E0F");
    let a192 = hex("000102030405060708090A0B0C0D0E0F1011121314151617");
    let a256 = hex("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F");
    let s256 = hex("603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4");
    let iv8 = hex("1234567890ABCDEF");
    let iv16 = hex("000102030405060708090A0B0C0D0E0F");
    // The blocks: (function code, address, clear key).
    let blocks: [(u32, u32, &[u8]); 9] = [
        (1, 0x400, &k1),
        (2, 0x420, &t128),
        (3, 0x448, &t192),
        (18, 0x478, &a128),
        (19, 0x4A8, &a192),
        (20, 0x4E0, &a256),
        (1, 0x528, &k1),
        (20, 0x558, &s256),
        (2, 0x5A0, &t128),
    ];
    let mut parameters: Vec<u8> = Vec::new();
    let place = |p: &mut Vec<u8>, at: u32, bytes: &[u8]| {
        let at = (at - PARAMETERS) as usize;
        if p.len() < at + bytes.len() {
            p.resize(at + bytes.len(), 0);
        }
        p[at..at + bytes.len()].copy_from_slice(bytes);
    };
    for (_, at, key) in blocks {
        place(&mut parameters, at, key);
    }
    place(&mut parameters, 0x520, &iv8);
    place(&mut parameters, 0x548, &iv16);
    place(&mut parameters, 0x598, &iv8);
    place(&mut parameters, 0x5C8, &k1);
    place(&mut parameters, 0x600, &[0xEE; 16]);

    l(&mut a, 15, 0);
    // PCKMO's query, then each block from condition code 2.
    la(&mut a, 0, 0);
    la(&mut a, 1, 0x600);
    a.put(&pckmo);
    spm(&mut a, 2);
    for (code, at, _) in blocks {
        la(&mut a, 0, code);
        la(&mut a, 1, at);
        a.put(&pckmo);
    }
    // KM with each encrypted key: DEA, TDEA, AES enciphering, and AES-128
    // deciphering FIPS 197's ciphertext.
    for (code, at, data, length, out) in [
        (9u32, 0x400u32, DATA, 8u32, 1u8),
        (10, 0x420, DATA, 8, 1),
        (11, 0x448, DATA, 8, 1),
        (26, 0x478, DATA + 0x20, 16, 1),
        (27, 0x4A8, DATA + 0x20, 16, 1),
        (28, 0x4E0, DATA + 0x20, 16, 1),
        (0x80 | 26, 0x478, DATA + 0x30, 16, 2),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, at);
        l(&mut a, 2, out);
        la(&mut a, 4, data);
        la(&mut a, 5, length);
        a.put(&rre(km, 2, 4));
    }
    // KMC-Encrypted-DEA of FIPS 81's 24 bytes; KMC-Encrypted-AES-256 of
    // SP 800-38A's first block; KMAC-Encrypted-TDEA-128 of 24 bytes.
    for (op, code, at, data, length) in [
        (kmc, 9u32, 0x520u32, DATA, 24u32),
        (kmc, 28, 0x548, DATA + 0x40, 16),
        (kmac, 10, 0x598, DATA, 24),
    ] {
        la(&mut a, 0, code);
        la(&mut a, 1, at);
        l(&mut a, 2, 8);
        la(&mut a, 4, data);
        la(&mut a, 5, length);
        a.put(&rre(op, 2, 4));
    }
    // A pattern with a byte changed: cc 1; with a zero length cc 0; with
    // the first operand store-protected cc 1 still.
    la(&mut a, 0, 1);
    la(&mut a, 1, 0x5C8);
    a.put(&pckmo);
    a.put(&[0x97, 0x01, 0x05, 0xD0]); //                     XI X'5D0',1
    la(&mut a, 0, 9);
    l(&mut a, 2, 1);
    la(&mut a, 4, DATA);
    la(&mut a, 5, 8);
    a.put(&rre(km, 2, 4));
    la(&mut a, 5, 0);
    a.put(&rre(km, 2, 4));
    la(&mut a, 5, 8);
    l(&mut a, 2, 6);
    spka(&mut a, 8);
    a.put(&rre(km, 2, 4));
    spka(&mut a, 0);
    // KMC with the chaining value at X'5C0' store-protected: protection
    // before the compare.
    la(&mut a, 1, 0x5C0);
    fault(&mut a, &[0xB2, 0x0A, 0x00, 0x80], &rre(kmc, 2, 4));
    // PCKMO's special conditions; its block across X'30800' into storage
    // it may not store: protection, nothing stored.
    for code in [0x80u32, 4, 21] {
        la(&mut a, 0, code);
        fault(&mut a, &[], &pckmo);
    }
    la(&mut a, 0, 1);
    l(&mut a, 1, 7);
    fault(&mut a, &[0xB2, 0x0A, 0x00, 0x80], &pckmo);
    // 16K bytes an execution with the encrypted AES-256 key.
    la(&mut a, 0, 28);
    la(&mut a, 1, 0x4E0);
    l(&mut a, 2, 4);
    l(&mut a, 4, 3);
    l(&mut a, 5, 5);
    a.until_done(rre(km, 2, 4));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(parameters.len() <= 0x600);
    assert!(psws.len() <= 0x100);
    let mut data = b"Now is the time for all ".to_vec();
    data.resize(0x20, 0);
    data.extend(hex(
        "00112233445566778899AABBCCDDEEFF 69C4E0D86A7B0430D8CDB78070B4C55A",
    ));
    data.extend(hex("6BC1BEE22E409F96E93D7E117393172A"));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "msa extension 3",
        vec![
            a.part(),
            (u64::from(PARAMETERS), parameters),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
            (0x3_07F8, k1.clone()),
        ],
    );
    p.keys = vec![(0x30000, 0x80), (0x30800, 0x90), (0x31000, 0x90)];
    p.facilities = vec![
        "message-security-assist",
        "msa-dea",
        "msa-extension-1",
        "msa-extension-2",
        "msa-extension-3",
    ];
    // Each machine's wrapped keys and patterns (N22).
    p.unpredictable = vec![
        (0x400, 0x120),
        (0x528, 32),
        (0x558, 64),
        (0x5A0, 40),
        (0x5C8, 32),
    ];
    p
}

/// The assist's extension 4: the nine queries; KMF with AES-128 for s = 16
/// and 1 (SP 800-38A's F.3.13 and F.3.7), DEA for 8 (FIPS 81), TDEA-192
/// deciphering for 3; KMO with AES-128 (F.4.1) and DEA deciphering; KMCTR
/// with AES-128 (F.5.1) and TDEA-128; KM-XTS-AES-128 of IEEE 1619's vector
/// 1 both ways and XTS-AES-256; KIMD-GHASH of GCM's test case 2; KMAC with
/// AES-128 (FIPS 197) and AES-256; PCC's CMAC of SP 800-38B's examples 1
/// and 2, of DEA, and condition code 2 for ML 129, its XTS parameter for j
/// = 0, 2, condition code 2 for t 128, AES-256 from t = 0 and t = 100;
/// each special condition the oracle shares (KMF's s, KMCTR's R3, the
/// lengths, PCC's code 129), never KMF-AES with s = 0, which ends the
/// oracle, nor PCC's query with bit 24 one (H96). Then PCKMO's six blocks
/// and the functions with an encrypted key, a pattern with a byte changed
/// for KMCTR, KM-XTS and PCC (condition code 1); PCC's block
/// store-protected, the query's too; KMF with s = 5 over X'5000' bytes
/// (X'4001' an execution) and KMCTR over X'4010', again while condition
/// code 3.
///
/// The wrapped keys and the patterns are each machine's own (N22).
fn msa_extension_4() -> Program {
    const PARAMETERS: u32 = 0x400;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 17] = [
        0x0000_1000, //  0 the base of the branches
        0x0000_3000, //  1 results, in general register 8
        0x3700_0000, //  2 KMF's query with s = 55
        0x1000_0012, //  3 KMF-AES-128, s = 16
        0x0100_0012, //  4 KMF-AES-128, s = 1
        0x0800_0001, //  5 KMF-DEA, s = 8
        0x0300_0083, //  6 KMF-TDEA-192 deciphering, s = 3
        0x0900_0001, //  7 KMF-DEA, s = 9
        0x1100_0012, //  8 KMF-AES-128, s = 17
        0x0800_000A, //  9 KMF-Encrypted-TDEA-128, s = 8
        0x0500_0001, // 10 KMF-DEA, s = 5
        0x0001_0000, // 11 the long second operand
        0x0002_0000, // 12 the long first operand
        0x0000_5000, // 13 KMF's long length
        0x0000_4010, // 14 KMCTR's long length
        0x0002_8000, // 15 KMCTR's long third operand
        0x0003_1000, // 16 a block store-protected
    ];
    /// LA r,v below 4K, LA r,v-X'3000'(8) for results, L r from its word
    /// otherwise.
    fn set(a: &mut Code, r: u8, v: u32) {
        match v {
            0..0x1000 => a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]),
            0x3000..0x4000 => {
                let d = v - 0x3000;
                a.put(&[0x41, r << 4, 0x80 | (d >> 8) as u8, d as u8]);
            }
            _ => {
                let k = CONSTANTS.iter().position(|&w| w == v).unwrap() as u32;
                let d = WORDS + 4 * k;
                a.put(&[0x58, r << 4, (d >> 8) as u8, d as u8]);
            }
        }
    }
    /// The registers, then the instruction.
    fn run(a: &mut Code, insn: &[u8], regs: &[(u8, u32)]) {
        for &(r, v) in regs {
            set(a, r, v);
        }
        a.put(insn);
    }
    let hex = |s: &str| -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    };
    let rre = |op: u8, r1: u8, r2: u8| [0xB9, op, 0x00, r1 << 4 | r2];
    let kmctr = |r3: u8| [0xB9, 0x2D, r3 << 4, 0x24];
    let (kmac, kmf, kmo, pcc, km, kmc, kimd, klmd) = (
        0x1Eu8, 0x2Au8, 0x2Bu8, 0x2Cu8, 0x2Eu8, 0x2Fu8, 0x3Eu8, 0x3Fu8,
    );
    let pckmo = [0xB9, 0x28, 0x00, 0x00];
    let spka8 = [0xB2, 0x0A, 0x00, 0x80];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let k1 = hex("0123456789ABCDEF");
    let t128 = hex("0123456789ABCDEF 23456789ABCDEF01");
    let t192 = hex("0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
    let a128 = hex("000102030405060708090A0B0C0D0E0F");
    let a256 = hex("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F");
    let s256 = hex("603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4");
    let key = hex("2B7E151628AED2A6ABF7158809CF4F3C");
    let iv8 = hex("1234567890ABCDEF");
    let iv16 = hex("000102030405060708090A0B0C0D0E0F");
    let zero = hex("66E94BD4EF8A2C3B884CFA59CA342B2E");
    let p1 = hex("6BC1BEE22E409F96E93D7E117393172A");
    let mut parameters: Vec<u8> = Vec::new();
    let mut place = |at: u32, bytes: &[u8]| {
        let at = (at - PARAMETERS) as usize;
        if parameters.len() < at + bytes.len() {
            parameters.resize(at + bytes.len(), 0);
        }
        parameters[at..at + bytes.len()].copy_from_slice(bytes);
    };
    let word = |v: u128| v.to_be_bytes();
    // KMF, KMO: the chaining value, the key; KMCTR the key.
    for at in [0x400, 0x420, 0x470] {
        place(at, &iv16);
        place(at + 16, &key);
    }
    place(0x440, &iv8);
    place(0x448, &k1);
    place(0x450, &iv8);
    place(0x458, &t192);
    place(0x490, &iv8);
    place(0x498, &k1);
    place(0x4A0, &key);
    place(0x4B0, &t128);
    // KM-XTS: the key, the XTS parameter.
    place(0x4D0, &zero);
    place(0x4F0, &zero);
    place(0x500, &a256);
    place(0x520, &hex("33333333330000000000000000000000"));
    // KIMD-GHASH: the ICV, H; KMAC: the ICV, the key.
    place(0x540, &zero);
    place(0x560, &a128);
    place(0x580, &s256);
    // PCC's CMAC: ML, the message, the ICV, the key.
    place(0x5A0, &[0]);
    place(0x5A8, &p1);
    place(0x5C8, &key);
    place(0x5D8, &[128]);
    place(0x5E0, &p1);
    place(0x600, &key);
    place(0x610, &[64]);
    place(0x618, b"Now is t");
    place(0x628, &k1);
    place(0x630, &[129]);
    place(0x638, &p1);
    place(0x648, &[0x77; 16]);
    place(0x658, &key);
    // PCC's XTS parameter: the key, i, j, t, the XTS parameter.
    place(0x6D8, &word(2));
    place(0x728, &word(1));
    place(0x738, &word(128));
    place(0x748, &[0x55; 16]);
    for at in [0x758, 0x7B8] {
        place(at, &s256);
        place(at + 32, &hex("33333333330000000000000000000000"));
        place(at + 48, &word(0x1234_5678));
    }
    place(0x7F8, &word(100));
    place(0x808, &hex("0123456789ABCDEF FEDCBA9876543210"));
    // The clear keys for PCKMO, and the fields beside them.
    place(0x818, &iv16);
    place(0x828, &key);
    place(0x880, &key);
    place(0x8E0, &zero);
    place(0x8F0, &a256);
    place(0x930, &hex("33333333330000000000000000000000"));
    place(0x940, &word(3));
    place(0x970, &k1);
    place(0x990, &iv8);
    place(0x998, &t128);

    set(&mut a, 15, 0x1000);
    a.put(&[0x58, 0x80, (WORDS >> 8) as u8, 4]); //               L 8,results
    // The queries, KMF's with s = 55 too.
    for (i, insn) in [
        rre(kmac, 2, 4),
        rre(km, 2, 4),
        rre(kmc, 2, 4),
        rre(kimd, 2, 4),
        rre(klmd, 2, 4),
        rre(kmf, 2, 4),
        rre(kmo, 2, 4),
        kmctr(6),
        rre(pcc, 0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        run(&mut a, &insn, &[(0, 0), (1, 0x3000 + 16 * i as u32)]);
    }
    run(&mut a, &rre(kmf, 2, 4), &[(0, 0x3700_0000), (1, 0x3090)]);
    // KMF, KMO and KM-XTS: (instruction, GR0, block, out, in, length).
    let ciphers: [([u8; 4], u32, u32, u32, u32, u32); 9] = [
        (rre(kmf, 2, 4), 0x1000_0012, 0x400, 0x30A0, DATA + 0x20, 32),
        (rre(kmf, 2, 4), 0x0100_0012, 0x420, 0x30C0, DATA + 0x20, 18),
        (rre(kmf, 2, 4), 0x0800_0001, 0x440, 0x30E0, DATA, 24),
        (rre(kmf, 2, 4), 0x0300_0083, 0x450, 0x3100, DATA, 24),
        (rre(kmo, 2, 4), 18, 0x470, 0x3120, DATA + 0x20, 32),
        (rre(kmo, 2, 4), 0x81, 0x490, 0x3140, DATA, 24),
        (rre(km, 2, 4), 50, 0x4C0, 0x31A0, DATA + 0x40, 32),
        (rre(km, 2, 4), 0x80 | 50, 0x4E0, 0x31C0, DATA + 0x60, 32),
        (rre(km, 2, 4), 52, 0x500, 0x31E0, DATA + 0xF0, 64),
    ];
    for (insn, gr0, block, out, data, length) in ciphers {
        run(
            &mut a,
            &insn,
            &[(0, gr0), (1, block), (2, out), (4, data), (5, length)],
        );
    }
    // KMCTR with the counters at R3.
    for (gr0, block, out, data, length, counters) in [
        (18, 0x4A0, 0x3160, DATA + 0x20, 32, DATA + 0xB0),
        (0x82, 0x4B0, 0x3180, DATA, 24, DATA + 0xD0),
    ] {
        run(
            &mut a,
            &kmctr(6),
            &[
                (0, gr0),
                (1, block),
                (2, out),
                (4, data),
                (5, length),
                (6, counters),
            ],
        );
    }
    // KIMD-GHASH; KMAC with AES-128 and AES-256.
    run(
        &mut a,
        &rre(kimd, 2, 4),
        &[(0, 65), (1, 0x530), (4, DATA + 0x80), (5, 32)],
    );
    run(
        &mut a,
        &rre(kmac, 2, 4),
        &[(0, 18), (1, 0x550), (4, DATA + 0xA0), (5, 16)],
    );
    run(
        &mut a,
        &rre(kmac, 2, 4),
        &[(0, 20), (1, 0x570), (4, DATA + 0x20), (5, 32)],
    );
    // PCC's functions.
    for (code, block) in [
        (18, 0x5A0),
        (18, 0x5D8),
        (1, 0x610),
        (18, 0x630),
        (50, 0x668),
        (50, 0x6B8),
        (50, 0x708),
        (52, 0x758),
        (52, 0x7B8),
    ] {
        run(&mut a, &rre(pcc, 0, 0), &[(0, code), (1, block)]);
    }
    // The special conditions.
    for (gr0, length) in [(1, 8), (0x0900_0001, 9), (0x1100_0012, 0)] {
        for (r, v) in [(0, gr0), (1, 0x400), (2, 0x3300), (4, DATA), (5, length)] {
            set(&mut a, r, v);
        }
        fault(&mut a, &[], &rre(kmf, 2, 4));
    }
    set(&mut a, 0, 0);
    fault(&mut a, &[], &kmctr(7));
    fault(&mut a, &[], &kmctr(0));
    for (r, v) in [(0, 50), (1, 0x4C0), (5, 8)] {
        set(&mut a, r, v);
    }
    fault(&mut a, &[], &rre(km, 2, 4));
    set(&mut a, 0, 65);
    fault(&mut a, &[], &rre(kimd, 2, 4));
    set(&mut a, 0, 0x81);
    fault(&mut a, &[], &rre(pcc, 0, 0));
    // PCKMO's blocks, and the functions with an encrypted key.
    for (code, at) in [
        (18, 0x828),
        (18, 0x880),
        (18, 0x8B0),
        (20, 0x8F0),
        (1, 0x970),
        (2, 0x998),
    ] {
        run(&mut a, &pckmo, &[(0, code), (1, at)]);
    }
    let kmctr_e = [
        (0, 9),
        (1, 0x970),
        (2, 0x3260),
        (4, DATA),
        (5, 8),
        (6, DATA + 0xD0),
    ];
    let km_e = [(0, 58), (1, 0x8B0), (2, 0x3240), (4, DATA + 0x40), (5, 32)];
    let pcc_e = [(0, 26), (1, 0x858)];
    run(
        &mut a,
        &rre(kmo, 2, 4),
        &[(0, 26), (1, 0x818), (2, 0x3220), (4, DATA + 0x20), (5, 32)],
    );
    run(&mut a, &rre(pcc, 0, 0), &pcc_e);
    run(&mut a, &rre(km, 2, 4), &km_e);
    run(&mut a, &rre(pcc, 0, 0), &[(0, 60), (1, 0x8F0)]);
    run(&mut a, &kmctr(6), &kmctr_e);
    run(
        &mut a,
        &rre(kmf, 2, 4),
        &[
            (0, 0x0800_000A),
            (1, 0x990),
            (2, 0x3270),
            (4, DATA),
            (5, 24),
        ],
    );
    // A pattern with a byte changed: condition code 1.
    a.put(&[0x97, 0x01, 0x09, 0x80]); //                         XI X'980',1
    run(&mut a, &kmctr(6), &kmctr_e);
    a.put(&[0x97, 0x01, 0x08, 0xC0]); //                         XI X'8C0',1
    run(&mut a, &rre(km, 2, 4), &km_e);
    a.put(&[0x97, 0x01, 0x08, 0xA0]); //                         XI X'8A0',1
    run(&mut a, &rre(pcc, 0, 0), &pcc_e);
    // PCC's block store-protected: protection, the query's too.
    for code in [0, 18] {
        set(&mut a, 0, code);
        set(&mut a, 1, 0x3_1000);
        fault(&mut a, &spka8, &rre(pcc, 0, 0));
    }
    // KMF with s = 5 and KMCTR over the long operands.
    for (r, v) in [
        (0, 0x0500_0001),
        (1, 0x440),
        (2, 0x2_0000),
        (4, 0x1_0000),
        (5, 0x5000),
    ] {
        set(&mut a, r, v);
    }
    a.until_done(rre(kmf, 2, 4));
    for (r, v) in [
        (0, 18),
        (1, 0x4A0),
        (2, 0x2_0000),
        (4, 0x1_0000),
        (5, 0x4010),
        (6, 0x2_8000),
    ] {
        set(&mut a, r, v);
    }
    a.until_done(kmctr(6));
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x2000, "{:X}", a.here());
    assert!(parameters.len() <= 0x600);
    assert!(psws.len() <= 0x100);
    let mut data = b"Now is the time for all ".to_vec();
    data.resize(0x20, 0);
    data.extend(&p1);
    data.extend(hex("AE2D8A571E03AC9C9EB76FAC45AF8E51"));
    data.extend([0; 32]);
    data.extend(hex(
        "917CF69EBD68B2EC9B9FE9A3EADDA692 CD43D2F59598ED858C02C2652FBF922E",
    ));
    data.extend(hex(
        "0388DACE60B6A392F328C2B971B2FE78 00000000000000000000000000000080",
    ));
    data.extend(hex("00112233445566778899AABBCCDDEEFF"));
    data.extend(hex(
        "F0F1F2F3F4F5F6F7F8F9FAFBFCFDFEFF F0F1F2F3F4F5F6F7F8F9FAFBFCFDFF00",
    ));
    data.extend(hex("0001020304050607 0001020304050608 0001020304050609"));
    data.resize(0xF0, 0);
    data.extend((0..64u8).map(|i| i.wrapping_mul(7)));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "msa extension 4",
        vec![
            a.part(),
            (u64::from(PARAMETERS), parameters),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.keys = vec![(0x31000, 0x90)];
    p.facilities = vec![
        "message-security-assist",
        "msa-dea",
        "msa-extension-1",
        "msa-extension-2",
        "msa-extension-3",
        "msa-extension-4",
    ];
    // Each machine's wrapped keys and patterns (N22).
    p.unpredictable = vec![
        (0x828, 48),
        (0x880, 48),
        (0x8B0, 48),
        (0x8F0, 64),
        (0x970, 32),
        (0x998, 40),
    ];
    p
}

/// The assist's extensions 5 and 7: PRNO's query and its TRNG ratio;
/// SHA-512-DRNG's seed (instantiate from a zero block with 48 bytes,
/// reseed with 32) and its generate of 100, 64, 0 and 200 bytes, and of
/// 32K bytes in one execution; TRNG of 300 and 50 bytes, of the raw
/// entropy alone, of none, of 32K bytes; the special conditions the
/// oracle shares (the codes 1 and 113; 112 and 114 with bit 24 and a
/// second-operand length of 600, no specification); the query's
/// parameter block store-protected. What the oracle's DRNG makes is not
/// deterministic (H100), and TRNG's bytes are each machine's own: V, C
/// and the generated bytes are not compared; the registers, the
/// condition codes, the reseed counter and the stream bytes are.
fn msa_extensions_5_and_7() -> Program {
    const PARAMETERS: u32 = 0x400;
    const DATA: u32 = 0xA00;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 8] = [
        0x0000_1000, // 0 the base of the branches
        0x0000_3000, // 1 the first operand
        0x0000_8000, // 2 the long length
        0x0002_0000, // 3 the long first operand
        0x0003_0000, // 4 the long second operand
        0x0003_1000, // 5 a block store-protected
        0x0000_3400, // 6 TRNG's first operand
        0x0000_3800, // 7 TRNG's second operand
    ];
    fn set(a: &mut Code, r: u8, v: u32) {
        if v < 0x1000 {
            a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
        } else {
            let k = CONSTANTS.iter().position(|&w| w == v).unwrap() as u32;
            let d = WORDS + 4 * k;
            a.put(&[0x58, r << 4, (d >> 8) as u8, d as u8]);
        }
    }
    fn run(a: &mut Code, regs: &[(u8, u32)]) {
        for &(r, v) in regs {
            set(a, r, v);
        }
        a.put(&[0xB9, 0x3C, 0x00, 0x24]); // PRNO 2,4
    }
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, before: &[u8], insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(before);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    let prno = [0xB9, 0x3C, 0x00, 0x24];
    set(&mut a, 15, 0x1000);
    // The query and the ratio, at X'800' and X'810'.
    run(&mut a, &[(0, 0), (1, 0x800)]);
    run(&mut a, &[(0, 112), (1, 0x810)]);
    // Instantiate the zero block at X'400' from 48 bytes, generate 100,
    // 64 and 0 bytes, reseed with 32 bytes, generate 200.
    run(&mut a, &[(0, 0x83), (1, PARAMETERS), (4, DATA), (5, 48)]);
    for len in [100u32, 64, 0] {
        run(&mut a, &[(0, 3), (2, 0x3000), (3, len)]);
    }
    run(&mut a, &[(0, 0x83), (4, DATA + 0x40), (5, 32)]);
    run(&mut a, &[(0, 3), (2, 0x3000), (3, 200)]);
    // 32K bytes in one execution.
    run(&mut a, &[(0, 3), (2, 0x2_0000), (3, 0x8000)]);
    // TRNG: 300 raw and 50 conditioned; the raw alone; none; 32K each.
    run(
        &mut a,
        &[(0, 114), (2, 0x3400), (3, 300), (4, 0x3800), (5, 50)],
    );
    run(&mut a, &[(0, 114), (2, 0x3400), (3, 64), (5, 0)]);
    run(&mut a, &[(0, 114), (3, 0), (5, 0)]);
    run(
        &mut a,
        &[
            (0, 114),
            (2, 0x2_0000),
            (3, 0x8000),
            (4, 0x3_0000),
            (5, 0x8000),
        ],
    );
    // 112 and 114 with bit 24 and R2 + 1 600: no specification.
    run(&mut a, &[(0, 0x80 | 112), (1, 0x810), (5, 600)]);
    run(&mut a, &[(0, 0x80 | 114), (3, 0), (4, 0x3800), (5, 600)]);
    // The codes 1 and 113; the query's block store-protected.
    for code in [1u32, 113] {
        set(&mut a, 0, code);
        fault(&mut a, &[], &prno);
    }
    set(&mut a, 0, 0);
    set(&mut a, 1, 0x3_1000);
    fault(&mut a, &[0xB2, 0x0A, 0x00, 0x80], &prno);
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(psws.len() <= 0x100);
    let mut data: Vec<u8> = (0..48u8).collect();
    data.resize(0x40, 0);
    data.extend((0..32u8).map(|i| 0xA0 ^ i));
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "msa extensions 5 and 7",
        vec![
            a.part(),
            (u64::from(PARAMETERS), vec![0; 240]),
            (u64::from(DATA), data),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.keys = vec![(0x31000, 0x90)];
    p.facilities = vec![
        "message-security-assist",
        "msa-dea",
        "msa-extension-1",
        "msa-extension-2",
        "msa-extension-3",
        "msa-extension-4",
        "msa-extension-5",
        "msa-extension-7",
    ];
    // V and C of the block, the generated bytes, TRNG's (H100).
    p.unpredictable = vec![
        (u64::from(PARAMETERS) + 17, 111),
        (u64::from(PARAMETERS) + 129, 111),
        (0x3000, 0x400),
        (0x3400, 0x400),
        (0x3800, 0x400),
        (0x2_0000, 0x8000),
        (0x3_0000, 0x8000),
    ];
    p
}

/// COMPRESSION CALL's expansion (D113): symbols below 256 from the CBN 0,
/// the dictionary's unpreceded and preceded entries and a chain from the
/// CBN 3, programming note 5's example (the CDSS 2, the CBN 7), the first
/// operand too short for a symbol (condition code 1) and of length zero,
/// the second's end within a symbol, 32K bytes in one execution, R1 zero
/// and R2 zero (general register 0 the operand's address, 1 its length;
/// N27), general register 0's reserved bits and the instruction's bits
/// 16-23 (ignored); the special conditions (the CDSS 0, an odd R1) and a
/// data exception after two symbols.
fn compression_call_expansion() -> Program {
    const DICT: u32 = 0x8000;
    const DICT2: u32 = 0xA000;
    const DATA: u32 = 0x3000;
    const WORDS: u32 = 0xD00;
    const PSWS: u32 = 0xE00;
    const CONSTANTS: [u32; 21] = [
        0x0000_1000, // 0 the base
        0x0000_1100, // 1 E, the CDSS 1
        0x0000_2100, // 2 E, the CDSS 2
        0x0000_8000, // 3 the dictionary
        0x0000_8003, // 4 the dictionary, the CBN 3
        0x0000_A007, // 5 the second dictionary, the CBN 7
        0x0000_4000, // 6 the first operand
        0x0000_3000, // 7 the streams
        0x0000_3010, // 8
        0x0000_3020, // 9
        0x0000_3030, // 10
        0x0000_3040, // 11
        0x0002_0000, // 12 the long second operand
        0x0003_0000, // 13 the long first operand
        0x0005_1100, // 14 general register 0 as an address (ST, OP ignored)
        0xFF0E_1100, // 15 general register 0 with reserved bits
        0x0000_4100, // 16 more first operands
        0x0000_4200, // 17
        0x0000_4300, // 18
        0x0006_1100, // 19 general register 0 as an address (OP, ZP ignored)
        0x0000_4400, // 20 the first operand of R2 zero
    ];
    fn set(a: &mut Code, r: u8, v: u32) {
        if v < 0x1000 {
            a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
        } else {
            let k = CONSTANTS.iter().position(|&w| w == v).unwrap() as u32;
            let d = WORDS + 4 * k;
            a.put(&[0x58, r << 4, (d >> 8) as u8, d as u8]);
        }
    }
    fn run(a: &mut Code, regs: &[(u8, u32)], insn: [u8; 4]) {
        for &(r, v) in regs {
            set(a, r, v);
        }
        a.put(&insn);
    }
    fn pack(symbols: &[u32], width: u32, cbn: u32) -> Vec<u8> {
        let bits = cbn + width * symbols.len() as u32;
        let mut out = vec![0u8; bits.div_ceil(8) as usize];
        let mut at = cbn;
        for &s in symbols {
            for i in 0..width {
                if s >> (width - 1 - i) & 1 != 0 {
                    out[(at / 8) as usize] |= 0x80 >> (at % 8);
                }
                at += 1;
            }
        }
        out
    }
    const CMPSC: [u8; 4] = [0xB2, 0x63, 0x00, 0x24];
    let mut a = Code::at(0x1000);
    let mut psws: Vec<u8> = Vec::new();
    let mut fault = |a: &mut Code, insn: &[u8]| {
        a.program_new_psw(PSWS + psws.len() as u32);
        a.put(insn);
        let at = a.here().to_be_bytes();
        psws.extend_from_slice(&[0, 0, 0, 0, 0, at[1], at[2], at[3]]);
    };
    set(&mut a, 15, 0x1000);
    // HELLO from the CBN 0; the entries and the chain from the CBN 3.
    let op1 = [(2, 0x4000), (3, 0x40)];
    run(
        &mut a,
        &[(0, 0x1100), (1, DICT), op1[0], op1[1], (4, 0x3000), (5, 6)],
        CMPSC,
    );
    run(&mut a, &[(1, 0x8003), (4, 0x3010), (5, 5)], CMPSC);
    // Programming note 5: the CDSS 2, the CBN 7, five bytes.
    run(
        &mut a,
        &[(0, 0x2100), (1, 0xA007), (4, 0x3020), (5, 5)],
        CMPSC,
    );
    // Five characters into four bytes; the first operand's length zero;
    // the second's end within a symbol (two bytes from the CBN 0).
    run(
        &mut a,
        &[(0, 0x1100), (1, DICT), (3, 4), (4, 0x3030), (5, 3)],
        CMPSC,
    );
    run(&mut a, &[(3, 0), (4, 0x3030), (5, 3)], CMPSC);
    run(&mut a, &[(3, 0x40), (4, 0x3000), (5, 1)], CMPSC);
    // 32K bytes of the 7-character symbol 259 in one execution.
    run(
        &mut a,
        &[(2, 0x3_0000), (3, 0x8000), (4, 0x2_0000), (5, 0xA00)],
        CMPSC,
    );
    // R1 zero: general register 0 (X'051100', its ST and OP ignored) the
    // first operand's address, general register 1 its length; R2 zero
    // (X'061100', zeros there: 64 characters of zero).
    run(
        &mut a,
        &[(0, 0x5_1100), (1, DICT), (4, 0x3000), (5, 6)],
        [0xB2, 0x63, 0x00, 0x04],
    );
    run(
        &mut a,
        &[(0, 0x6_1100), (1, DICT), (2, 0x4400), (3, 0x40)],
        [0xB2, 0x63, 0x00, 0x20],
    );
    // The reserved bits of general register 0; the instruction's 16-23.
    run(
        &mut a,
        &[
            (0, 0xFF0E_1100),
            (1, DICT),
            (2, 0x4100),
            (3, 0x40),
            (4, 0x3000),
            (5, 6),
        ],
        CMPSC,
    );
    run(
        &mut a,
        &[(0, 0x1100), (1, DICT), (2, 0x4200), (4, 0x3000), (5, 6)],
        [0xB2, 0x63, 0xFF, 0x24],
    );
    // The CDSS 0, an odd R1; a data exception after two symbols.
    set(&mut a, 0, 0x100);
    fault(&mut a, &CMPSC);
    set(&mut a, 0, 0x1100);
    fault(&mut a, &[0xB2, 0x63, 0x00, 0x34]);
    run(
        &mut a,
        &[(1, DICT), (2, 0x4300), (3, 0x40), (4, 0x3040), (5, 4)],
        [0x07, 0x00, 0x07, 0x00],
    );
    fault(&mut a, &CMPSC);
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    assert!(psws.len() <= 0x100);
    // The dictionaries: 256 "AB", 257 "CDE" at 2 after 256, 258 "Z" at 5
    // after 257, 259 "1234567", 300 a PSL of 7; the second one's X'103',
    // X'3FC' and X'3FF'.
    let mut dict = vec![0u8; 0x1000];
    let entry = |d: &mut Vec<u8>, i: usize, e: [u8; 8]| d[8 * i..8 * i + 8].copy_from_slice(&e);
    entry(&mut dict, 256, [2, b'A', b'B', 0, 0, 0, 0, 0]);
    entry(&mut dict, 257, [3 << 5 | 1, 0, b'C', b'D', b'E', 0, 0, 2]);
    entry(&mut dict, 258, [1 << 5 | 1, 1, b'Z', 0, 0, 0, 0, 5]);
    entry(
        &mut dict,
        259,
        [7, b'1', b'2', b'3', b'4', b'5', b'6', b'7'],
    );
    entry(&mut dict, 300, [0xE0, 0, 0, 0, 0, 0, 0, 0]);
    let mut dict2 = vec![0u8; 0x2000];
    entry(&mut dict2, 0x103, [5, b'A', b'B', b'C', b'D', b'E', 0, 0]);
    entry(&mut dict2, 0x3FC, [4, b'F', b'G', b'H', b'I', 0, 0, 0]);
    entry(&mut dict2, 0x3FF, [5, b'J', b'K', b'L', b'M', b'N', 0, 0]);
    let mut data = vec![0u8; 0x50];
    let streams: [(usize, Vec<u8>); 4] = [
        (0x00, pack(&[0x48, 0x45, 0x4C, 0x4C, 0x4F], 9, 0)),
        (0x10, pack(&[256, 257, 258, 0x41], 9, 3)),
        (0x30, pack(&[257, 257], 9, 0)),
        (0x40, pack(&[0x41, 256, 300], 9, 0)),
    ];
    for (at, s) in streams {
        data[at..at + s.len()].copy_from_slice(&s);
    }
    data[0x20..0x25].copy_from_slice(&[0x00, 0x81, 0xFF, 0x9F, 0xF8]);
    let long = pack(&vec![259; 0x8000 / 7 + 1], 9, 0);
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "compression call expansion",
        vec![
            a.part(),
            (u64::from(DICT), dict),
            (u64::from(DICT2), dict2),
            (u64::from(DATA), data),
            (0x2_0000, long),
            (u64::from(WORDS), words),
            (u64::from(PSWS), psws),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["compression"];
    p
}

/// COMPRESSION CALL's compression with sibling descriptors of format 0
/// (D113): child characters with and without extension characters, a
/// sibling descriptor, identical leading child characters, an ACT of 5,
/// an examine-child bit of zero (the preferred path), the first operand
/// too short (condition code 1), 16K characters in one execution, R1 zero
/// (general register 0 the address, 1 the length; N27), general register
/// 0's reserved bits ignored. Each from the CBN 0: from another CBN the
/// oracle sets no change bit for what it stores (H111), which the
/// Ferrite-only tests cover.
fn compression_call_compression() -> Program {
    const DICT: u32 = 0x8000;
    const DATA: u32 = 0x3000;
    const WORDS: u32 = 0xD00;
    const CONSTANTS: [u32; 21] = [
        0x0000_1000, // 0 the base
        0x0000_8000, // 1 the dictionary
        0x0000_4000, // 2 the first operand
        0x0000_3000, // 3 the texts
        0x0000_3040, // 4
        0x0000_3080, // 5
        0x0000_4100, // 6 another first operand
        0x0000_4200, // 7
        0x0002_0000, // 8 the long second operand
        0x0003_0000, // 9 the long first operand
        0x0006_1000, // 10 general register 0 as an address (OP, ZP ignored)
        0xFF0E_1000, // 11 general register 0 with reserved bits
        0x0000_4040, // 12 more first operands
        0x0000_4080, // 13
        0x0001_1000, // 14 general register 0 with ST
        0x0000_8100, // 15 the dictionary and the table's offset, 4K
        0x0000_4300, // 16 the first operand of ST
        0x0000_1200, // 17 general register 0 with F1
        0x0000_A000, // 18 the dictionary with format-1 descriptors
        0x0000_30C0, // 19 its text
        0x0000_4340, // 20 its first operand
    ];
    fn set(a: &mut Code, r: u8, v: u32) {
        if v < 0x1000 {
            a.put(&[0x41, r << 4, (v >> 8) as u8, v as u8]);
        } else {
            let k = CONSTANTS.iter().position(|&w| w == v).unwrap() as u32;
            let d = WORDS + 4 * k;
            a.put(&[0x58, r << 4, (d >> 8) as u8, d as u8]);
        }
    }
    fn run(a: &mut Code, regs: &[(u8, u32)], insn: [u8; 4]) {
        for &(r, v) in regs {
            set(a, r, v);
        }
        a.put(&insn);
    }
    const CMPSC: [u8; 4] = [0xB2, 0x63, 0x00, 0x24];
    let texts: [&[u8]; 3] = [
        b"ABCDEABCXTHTOTXQRSUQRSQRX",
        b"XaXbXeXfXgXhKLMNKLXJklmnopJklmX",
        b"VwxVwABZ",
    ];
    let mut a = Code::at(0x1000);
    set(&mut a, 15, 0x1000);
    // The three texts, each from the CBN 0.
    run(
        &mut a,
        &[
            (0, 0x1000),
            (1, DICT),
            (2, 0x4000),
            (3, 0x80),
            (4, 0x3000),
            (5, texts[0].len() as u32),
        ],
        CMPSC,
    );
    for (k, op1) in [(1, 0x4040), (2, 0x4080)] {
        let len = texts[k].len() as u32;
        run(
            &mut a,
            &[
                (1, DICT),
                (2, op1),
                (3, 0x40),
                (4, 0x3000 + 0x40 * k as u32),
                (5, len),
            ],
            CMPSC,
        );
    }
    // The first operand too short: room for one symbol, then for none.
    run(
        &mut a,
        &[(1, DICT), (2, 0x4100), (3, 2), (4, 0x3000), (5, 6)],
        CMPSC,
    );
    run(&mut a, &[(1, DICT), (3, 1)], CMPSC);
    // 16K characters (Z) in one execution.
    run(
        &mut a,
        &[
            (1, DICT),
            (2, 0x3_0000),
            (3, 0x8000),
            (4, 0x2_0000),
            (5, 0x4000),
        ],
        CMPSC,
    );
    // R1 zero: general register 0 the first operand's address
    // (X'061000'), general register 1 its length; reserved bits.
    run(
        &mut a,
        &[(0, 0x6_1000), (1, DICT), (4, 0x3000), (5, 9)],
        [0xB2, 0x63, 0x00, 0x04],
    );
    run(
        &mut a,
        &[
            (0, 0xFF0E_1000),
            (1, DICT),
            (2, 0x4200),
            (3, 0x40),
            (4, 0x3000),
            (5, 9),
        ],
        CMPSC,
    );
    // Symbol translation: the first text again, the table after the
    // dictionary (4K), each entry 511 less its index.
    run(
        &mut a,
        &[
            (0, 0x1_1000),
            (1, 0x8100),
            (2, 0x4300),
            (3, 0x40),
            (4, 0x3000),
            (5, texts[0].len() as u32),
        ],
        CMPSC,
    );
    // Format-1 sibling descriptors (the probe's parts f and r): K's
    // children a-e (270-274); a descriptor at 275 with the fourteen
    // siblings f-s and another after them (SCT 15), its Y bits for f and
    // q, the parent's YY for r; f, q, r and s with ZZ; a second at 290
    // with t and u.
    let f1_text = b"KfZZKgKlKqZZKrZZKsZZKtKuKaKh";
    run(
        &mut a,
        &[
            (0, 0x1200),
            (1, 0xA000),
            (2, 0x4340),
            (3, 0x40),
            (4, 0x30C0),
            (5, f1_text.len() as u32),
        ],
        CMPSC,
    );
    a.put(&[0x82, 0x00, 0x0F, 0x00]); //                     LPSW X'F00'
    assert!(a.here() <= 0x1800, "{:X}", a.here());
    let stt: Vec<u8> = (0..512u16).flat_map(|i| (511 - i).to_be_bytes()).collect();
    let mut f1 = vec![0u8; 0x2000];
    let scs: Vec<u8> = (b'f'..=b's').collect();
    let mut put = |i: usize, e: &[u8]| f1[8 * i..8 * i + e.len()].copy_from_slice(e);
    put(0x4B, &[0xC0, 0x81, 0x0E, b'a', b'b', b'c', b'd', b'e']);
    put(275, &[[0xF8, 0x01].as_slice(), &scs[..6]].concat());
    put(512 + 275, &scs[6..]);
    put(290, &[0x20, 0x00, b't', b'u']);
    for i in [276, 287, 288, 289] {
        put(i, &[0x00, 0x40, 0x00, b'Z', b'Z']);
    }
    let mut dict = vec![0u8; 0x1000];
    let entries: [(usize, [u8; 8]); 14] = [
        (0x41, [0x30, 0x01, 0x00, b'B', 0, 0, 0, 0]),
        (256, [0x30, 0x01, 0x01, b'C', 0, 0, 0, 0]),
        (257, [0x00, 0x40, 0x00, b'D', b'E', 0, 0, 0]),
        (0x54, [0x40, 0x01, 0x02, b'H', b'O', 0, 0, 0]),
        (0x58, [0xC0, 0x01, 0x04, b'a', b'b', b'c', b'd', b'e']),
        (265, [0x40, b'f', b'g', 0, 0, 0, 0, 0]),
        (0x51, [0x30, 0x01, 0x0C, b'R', 0, 0, 0, 0]),
        (268, [0x30, 0x21, 0x0D, b'S', b'U', 0, 0, 0]),
        (0x4B, [0x58, 0x01, 0x0E, b'L', b'L', 0, 0, 0]),
        (270, [0x00, 0x40, 0x00, b'M', b'N', 0, 0, 0]),
        (0x4A, [0x30, 0x01, 0x10, b'k', 0, 0, 0, 0]),
        (272, [0x00, 0xA0, 0x00, b'l', b'm', b'n', b'o', b'p']),
        (0x56, [0x20, 0x01, 0x11, b'w', 0, 0, 0, 0]),
        (273, [0x00, 0x20, 0x00, b'x', 0, 0, 0, 0]),
    ];
    for (i, e) in entries {
        dict[8 * i..8 * i + 8].copy_from_slice(&e);
    }
    let mut data = vec![0u8; 0x100];
    for (k, text) in texts.iter().enumerate() {
        data[0x40 * k..0x40 * k + text.len()].copy_from_slice(text);
    }
    data[0xC0..0xC0 + f1_text.len()].copy_from_slice(f1_text);
    let words: Vec<u8> = CONSTANTS.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut p = Program::new(
        "compression call compression",
        vec![
            a.part(),
            (u64::from(DICT), dict),
            (u64::from(DICT) + 0x1000, stt),
            (0xA000, f1),
            (u64::from(DATA), data),
            (0x2_0000, vec![b'Z'; 0x4000]),
            (u64::from(WORDS), words),
            (0x0F00, WAIT_PASSED.to_vec()),
        ],
    );
    p.facilities = vec!["compression"];
    p
}

/// Instructions of the facilities beyond S/370 on an S/370 without
/// them, as the oracle of the other programs is without Hercules'
/// option: AHI, BRXH (X'84', the direct control's WRITE DIRECT
/// otherwise), MS, MSR, TAM, BSM and BASSM, four of N3, four of
/// extended-translation facility 2, UPT, CFC and CUSE, IILH, LY and LB,
/// AFI, LBR and LT, CRJ, LRL, ASI and EXRL, ARK, AHIK and SLLK, LOCR,
/// LOC and STOC, LAA and LPD, CSST, CU14, SRSTU, TRTR and TRTE, SQDR
/// and SQER, LPDFR and CPSDR, MADR and MAD, MYR and MAY, LTXR, CFDR
/// and LXD, ADBR, CFDBR, MADBR, ADB and LFPC, LFAS and SFASR, SRNMB,
/// CELFBR and CLFDBR, each an operation exception. Each has its program
/// new PSW in a table at X'A00'.
fn beyond_s370_not_installed() -> Program {
    let mut parts = Vec::new();
    let texts: [&[u8]; 62] = [
        &[0xA7, 0x1A, 0x00, 0x01],             // AHI  1,1
        &[0x84, 0x12, 0x00, 0x08],             // BRXH 1,2,*+16
        &[0x71, 0x10, 0x0D, 0x00],             // MS   1,X'D00'
        &[0xB2, 0x52, 0x00, 0x12],             // MSR  1,2
        &[0x01, 0x0B],                         // TAM
        &[0x0B, 0x12],                         // BSM  1,2
        &[0x0C, 0x12],                         // BASSM 1,2
        &[0xB9, 0x1F, 0x00, 0x12],             // LRVR 1,2
        &[0xE3, 0x10, 0x0D, 0x00, 0x00, 0x98], // ALC  1,X'D00'
        &[0xEB, 0x12, 0x00, 0x04, 0x00, 0x1D], // RLL  1,2,4
        &[0xC0, 0x10, 0x00, 0x00, 0x00, 0x08], // LARL 1,*+16
        &[0xB9, 0x93, 0x00, 0x24],             // TROO 2,4
        &[0xE9, 0x03, 0x0D, 0x10, 0x0D, 0x00], // PKA  X'D10',X'D00'(4)
        &[0xEB, 0x30, 0x0D, 0x00, 0x00, 0xC0], // TP   X'D00'(4)
        &[0xEB, 0x24, 0x00, 0x41, 0x00, 0x8E], // MVCLU 2,4,X'41'
        &[0x01, 0x02],                         // UPT
        &[0xB2, 0x1A, 0x00, 0x06],             // CFC  6
        &[0xB2, 0x57, 0x00, 0x24],             // CUSE 2,4
        &[0xA5, 0x12, 0x00, 0x01],             // IILH 1,1
        &[0xE3, 0x10, 0x0D, 0x00, 0x00, 0x58], // LY   1,X'D00'
        &[0xE3, 0x10, 0x0D, 0x00, 0x00, 0x76], // LB   1,X'D00'
        &[0xC2, 0x19, 0x00, 0x00, 0x00, 0x01], // AFI  1,1
        &[0xB9, 0x26, 0x00, 0x12],             // LBR  1,2
        &[0xE3, 0x10, 0x0D, 0x00, 0x00, 0x12], // LT   1,X'D00'
        &[0xEC, 0x12, 0x00, 0x08, 0x80, 0x76], // CRJ  1,2,8,*+16
        &[0xC4, 0x1D, 0x00, 0x00, 0x00, 0x08], // LRL  1,*+16
        &[0xEB, 0x01, 0x0D, 0x00, 0x00, 0x6A], // ASI  X'D00',1
        &[0xC6, 0x00, 0x00, 0x00, 0x00, 0x08], // EXRL 0,*+16
        &[0xB9, 0xF8, 0x30, 0x12],             // ARK  1,2,3
        &[0xEC, 0x12, 0x00, 0x01, 0x00, 0xD8], // AHIK 1,2,1
        &[0xEB, 0x12, 0x00, 0x04, 0x00, 0xDF], // SLLK 1,2,4
        &[0xB9, 0xF2, 0xF0, 0x12],             // LOCR 1,2,15
        &[0xEB, 0x1F, 0x0D, 0x00, 0x00, 0xF2], // LOC  1,X'D00',15
        &[0xEB, 0x1F, 0x0D, 0x00, 0x00, 0xF3], // STOC 1,X'D00',15
        &[0xEB, 0x13, 0x0D, 0x00, 0x00, 0xF8], // LAA  1,3,X'D00'
        &[0xC8, 0x24, 0x0D, 0x00, 0x0D, 0x04], // LPD  2,X'D00',X'D04'
        &[0xC8, 0x22, 0x0D, 0x00, 0x0D, 0x04], // CSST X'D00',X'D04',2
        &[0xB9, 0xB0, 0x00, 0x24],             // CU14 2,4
        &[0xB9, 0xBE, 0x00, 0x67],             // SRSTU 6,7
        &[0xD0, 0x03, 0x0D, 0x00, 0x0D, 0x04], // TRTR X'D00'(4),X'D04'
        &[0xB9, 0xBF, 0x00, 0x24],             // TRTE 2,4
        &[0xB2, 0x44, 0x00, 0x42],             // SQDR 4,2
        &[0xB2, 0x45, 0x00, 0x42],             // SQER 4,2
        &[0xB3, 0x70, 0x00, 0x42],             // LPDFR 4,2
        &[0xB3, 0x72, 0x60, 0x42],             // CPSDR 4,6,2
        &[0xB3, 0x3E, 0x40, 0x62],             // MADR 4,6,2
        &[0xED, 0x60, 0x0D, 0x00, 0x40, 0x3E], // MAD  4,6,X'D00'
        &[0xB3, 0x3B, 0x40, 0x62],             // MYR  4,6,2
        &[0xED, 0x60, 0x0D, 0x00, 0x40, 0x3A], // MAY  4,6,X'D00'
        &[0xB3, 0x62, 0x00, 0x04],             // LTXR 0,4
        &[0xB3, 0xB9, 0x00, 0x14],             // CFDR 1,0,4
        &[0xED, 0x40, 0x0D, 0x00, 0x00, 0x25], // LXD  4,X'D00'
        &[0xB3, 0x1A, 0x00, 0x42],             // ADBR 4,2
        &[0xB3, 0x99, 0x00, 0x14],             // CFDBR 1,0,4
        &[0xB3, 0x1E, 0x40, 0x62],             // MADBR 4,6,2
        &[0xED, 0x40, 0x0D, 0x00, 0x00, 0x1A], // ADB  4,X'D00'
        &[0xB2, 0x9D, 0x0D, 0x00],             // LFPC X'D00'
        &[0xB2, 0xBD, 0x0D, 0x00],             // LFAS X'D00'
        &[0xB3, 0x85, 0x00, 0x10],             // SFASR 1
        &[0xB2, 0xB8, 0x00, 0x07],             // SRNMB 7
        &[0xB3, 0x90, 0x00, 0x41],             // CELFBR 4,0,1
        &[0xB3, 0x9D, 0x50, 0x14],             // CLFDBR 1,5,4
    ];
    for (i, text) in texts.iter().enumerate() {
        let at = 0x1000 + 0x100 * i as u32;
        let mut c = Code::at(at);
        c.program_new_psw(0xA00 + 8 * i as u32);
        c.put(&[0x41, 0x10, 0x00, 0x05]); // LA 1,5
        c.put(text);
        parts.push(c.part());
        parts.push((0xA00 + 8 * i as u64, bc_psw(at + 0x100)));
    }
    let end = 0x1000 + 0x100 * texts.len() as u64;
    parts.push((end, vec![0x82, 0x00, 0x0F, 0x00])); // LPSW X'F00'
    parts.push((0x0D00, vec![0, 0, 0, 2]));
    parts.push((0x0F00, WAIT_PASSED.to_vec()));
    Program::new("beyond s370, not installed", parts)
}

/// Sets up storage and a CPU for `program`.
fn ferrite_setup(program: &Program) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(program.main_size);
    for (addr, bytes) in &program.parts {
        mem.write(*addr, bytes).unwrap();
    }
    for (addr, key) in &program.keys {
        mem.set_key(*addr, StorageKey::from_byte(*key)).unwrap();
    }
    let mut cpu = Cpu::new();
    for id in &program.facilities {
        let f = S370_FACILITIES.iter().find(|f| f.id == *id).unwrap();
        cpu.facilities.insert(f.index);
    }
    cpu.psw = Psw::from_bytes(program.start_psw);
    cpu.cr[0] = program.cr0;
    cpu.cpu_id = ORACLE_CPU_ID;
    // The oracle decrements the interval timer in real time (N2).
    cpu.interval_timer = false;
    // The printer of the oracle, which presents channel end and device
    // end together (H24).
    cpu.io.attach(
        PRINTER,
        ChannelType::BlockMultiplexer,
        Box::new(EndsTogether(Printer::default())),
    );
    (cpu, mem)
}

/// Whether the CPU is in a wait state enabled for I/O or external
/// interruptions.
fn enabled_wait(psw: &Psw) -> bool {
    psw.wait
        && if psw.ec {
            psw.system_mask & 0x03 != 0
        } else {
            psw.system_mask != 0
        }
}

/// Runs `program` on Ferrite alone until the CPU waits. A stopped CPU is
/// started again, as the oracle does on the next step.
fn ferrite_run(program: &Program) -> (Cpu, MainStorage, Vec<Step>) {
    let (mut cpu, mem) = ferrite_setup(program);
    let mut steps = Vec::new();
    for _ in 0..100_000 {
        match cpu.step(&mem) {
            Step::Wait => return (cpu, mem, steps),
            Step::Unimplemented(what) => panic!("{}: unimplemented: {what}", program.name),
            Step::Stopped => {
                steps.push(Step::Stopped);
                cpu.start();
            }
            s => steps.push(s),
        }
    }
    panic!("{}: did not reach a wait state", program.name);
}

// ---------------------------------------------------------------------
// Ferrite-only checks (always run)
// ---------------------------------------------------------------------

#[test]
fn arithmetic_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&arithmetic());
    assert_eq!(steps.len(), 5);
    assert_eq!(cpu.gpr[1], 12);
    assert_eq!(mem.read_u32(0x200).unwrap(), 12);
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
}

/// The assists for MVS end at the passed wait: ADD FRR, the lock
/// instructions, SVC ASSIST and FIX PAGE complete without a program
/// interruption. FIX PAGE's complete form gave up, as the oracle's
/// simplified path always does: GR14 the next instruction, GR15 the word
/// MPLPFAL.
#[test]
fn mvs_assists_on_ferrite() {
    for program in [add_frr(), locks(), simplified_paths()] {
        let (cpu, _, _) = ferrite_run(&program);
        assert_eq!(cpu.psw.address, 0xAA_AAAA, "{}", program.name);
        if program.name == "simplified paths" {
            assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x100C, 0x8000_1200));
        }
    }
}

/// The twelve with the virtual-machine extended-facility assist (D119):
/// FIX PAGE executed in the problem state and given up to MPLPFAL (GR14
/// and GR15 after it), 27 privileged-operation exceptions counted, the
/// passed wait.
#[test]
fn extended_facility_assist_on_ferrite() {
    let (cpu, _, _) = ferrite_run(&extended_facility_assist());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(cpu.gpr[9], 27);
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x147A, 0x8000_1240));
    assert_eq!(cpu.cr[6], 0);
}

#[test]
fn counting_loop_on_ferrite() {
    let (cpu, _, steps) = ferrite_run(&counting_loop());
    assert_eq!(steps.len(), 2 + 2 * 4095 + 1);
    assert_eq!(cpu.gpr[1], 0);
    assert_eq!(cpu.gpr[2], 4095);
}

#[test]
fn mixed_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&mixed());
    assert_eq!(
        steps.last(),
        Some(&Step::ProgramInterruption(ProgramException::Specification))
    );
    assert_eq!(cpu.gpr[1], 100);
    assert_eq!(cpu.gpr[2], 93);
    assert_eq!(cpu.gpr[3], 6);
    assert_eq!(cpu.gpr[4], 7);
    assert_eq!(cpu.gpr[5], 1);
    assert_eq!(cpu.gpr[15], 0xFFFF_FFFE);
    assert_eq!(mem.read_u32(0xF80).unwrap(), 93);
    // Program old PSW: code 6, ILC 2, CC 3, address after the LPSW.
    let old = Psw::from_bytes(mem.read_u64(0x28).unwrap().to_be_bytes());
    assert_eq!(old.interruption_code, 6);
    assert_eq!(old.ilc, 2);
    assert_eq!(old.cc, 3);
    assert_eq!(old.address, 0x1036);
    assert_eq!(cpu.psw.address, 0xEE_EEEE);
}

#[test]
fn decimal_and_long_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&decimal_and_long());
    assert_eq!(steps.len(), 28);
    assert!(steps.iter().all(|s| *s == Step::Executed));
    let bytes = |addr: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(addr, &mut b).unwrap();
        b
    };
    assert_eq!(bytes(0x8000, 4), [0x00, 0x12, 0x34, 0x5C]);
    // DP: quotient +12345, remainder with the dividend's sign.
    assert_eq!(bytes(0x8020, 6), [0x00, 0x12, 0x34, 0x5C, 0x00, 0x0D]);
    // "    123.45"
    let edited = [0x40, 0x40, 0x40, 0x40, 0xF1, 0xF2, 0xF3, 0x4B, 0xF4, 0xF5];
    assert_eq!(bytes(0x8040, 10), edited);
    assert_eq!(bytes(0x8050, 10), edited);
    // EDMK: the first significant digit.
    assert_eq!(cpu.gpr[1], 0x8054);
    // MVCL: five bytes moved, eleven bytes of padding.
    let mut moved = vec![0x12, 0x34, 0x5C, 0x00, 0x00];
    moved.resize(16, 0x5C);
    assert_eq!(bytes(0x8100, 16), moved);
    // CLCL: equal, both operands exhausted.
    assert_eq!((*cpu.gpr)[2..6], [0x8110, 0, 0x8015, 0x5C00_0000]);
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn floating_point_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&floating_point());
    assert_eq!(steps.len(), 17);
    assert!(steps.iter().all(|s| *s == Step::Executed));
    assert_eq!(
        cpu.fpr,
        [
            0x40FF_FFFF_FFFF_FFFF,
            0x4110_0000_0000_0000,
            0,
            0xC0FF_FFFF_FFFF_FFFF
        ]
    );
    // MXD: 300.0, low-order characteristic 14 smaller.
    assert_eq!(mem.read_u64(0x8020).unwrap(), 0x4312_C000_0000_0000);
    assert_eq!(mem.read_u64(0x8028).unwrap(), 0x3500_0000_0000_0000);
    assert_eq!(mem.read_u64(0x8030).unwrap(), 0x40FF_FFFF_FFFF_FFFF);
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn control_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&control());
    assert_eq!(steps.len(), 23);
    assert!(steps.iter().all(|s| *s == Step::Executed));
    assert_eq!(mem.read_u64(0x8000).unwrap(), ORACLE_CPU_ID);
    assert_eq!(mem.read_u16(0x8008).unwrap(), 0);
    assert_eq!(mem.read_u32(0x800C).unwrap(), 0);
    // ISK in BC mode: access-control and fetch-protection bits only.
    assert_eq!(cpu.gpr[3], 0xF0);
    assert_eq!(cpu.gpr[4], 0xF0);
    // RRB reset the reference bit; the change bit remains.
    assert_eq!(mem.key(0x8800).unwrap().to_byte(), 0xF2);
    // IPK: key 3 in GR2 bits 24-27.
    assert_eq!(cpu.gpr[2], 0x8830);
    assert_eq!(mem.read_u16(0x8050).unwrap(), 0x0040);
    assert_eq!(cpu.psw.system_mask, 0);
    assert_eq!(cpu.psw.key, 0);
    // MVCK copied the CPU identification.
    assert_eq!(mem.read_u64(0x8100).unwrap(), ORACLE_CPU_ID);
    assert_eq!(cpu.psw.cc, 0);
}

#[test]
fn translation_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&translation());
    assert_eq!(steps.len(), 16);
    assert_eq!(
        steps[14],
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
    assert_eq!(cpu.gpr[1], 0xCAFE_BABE);
    assert_eq!(mem.read_u32(0x30004).unwrap(), 0xCAFE_BABE);
    assert_eq!(cpu.gpr[2], 0x30010);
    assert_eq!(cpu.gpr[3], 0x11014);
    assert_eq!(mem.read_u16(0x11012).unwrap(), 0x0308);
    // Translation-exception address and the nullified L in the old PSW.
    assert_eq!(mem.read_u32(144).unwrap(), 0x9000);
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0011);
    let old = Psw::from_bytes(mem.read_u64(0x28).unwrap().to_be_bytes());
    assert_eq!((old.address, old.cc, old.dat()), (0x112C, 2, true));
}

#[test]
fn facilities_without_instructions_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&facilities_without_instructions());
    let count = |e: ProgramException| {
        steps
            .iter()
            .filter(|s| **s == Step::ProgramInterruption(e))
            .count()
    };
    assert_eq!(count(ProgramException::Operation), 3);
    assert_eq!(count(ProgramException::Protection), 1);
    assert_eq!(steps.len(), 32);
    // Keys of 2K blocks, CR0 bit 7 ignored.
    assert_eq!(cpu.gpr[3] & 0xFF, 0x16);
    assert_eq!(cpu.gpr[5] & 0xFF, 0x30);
    assert_eq!(cpu.gpr[8] & 0xFF, 0x12);
    // TPROT: cc 0 in the segment that is not protected, cc 1 in the other.
    assert_eq!(cpu.gpr[6] >> 28 & 3, 0);
    assert_eq!(cpu.gpr[7] >> 28 & 3, 1);
    assert_eq!(mem.read_u32(0x5000).unwrap(), 7);
    assert_eq!(cpu.gpr[2], 0xCAFE_BABE);
    assert_eq!(mem.read_u32(0x15000).unwrap(), 0xCAFE_BABE);
    assert_eq!(mem.read_u16(0x8E).unwrap(), 0x0004);
}

#[test]
fn external_on_ferrite() {
    for ec in [true, false] {
        let (cpu, mem, steps) = ferrite_run(&external(ec));
        let codes: Vec<u16> = steps
            .iter()
            .filter_map(|s| match s {
                Step::ExternalInterruption(code) => Some(*code),
                _ => None,
            })
            .collect();
        assert_eq!(codes, [0x1202, 0x1201, 0x1004, 0x1005]);
        assert_eq!(steps.len(), 55);
        assert_eq!(cpu.gpr[7], 8);
        let mut recorded = [0u8; 8];
        mem.read(0xE00, &mut recorded).unwrap();
        assert_eq!(recorded, [0x12, 0x02, 0x12, 0x01, 0x10, 0x04, 0x10, 0x05]);
        // The CPU address of this CPU for the signals; for the timers,
        // zeros in EC mode, unchanged in BC mode (p. 6-10; the program
        // fills them with zeros in BC mode).
        mem.read(0xE20, &mut recorded).unwrap();
        assert_eq!(recorded, [0; 8]);
        let fill = if ec { 0xFFFF } else { 0 };
        assert_eq!(mem.read_u16(0x84).unwrap(), fill);
    }
}

#[test]
fn cpu_states_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&cpu_states());
    let count = |which: &Step| steps.iter().filter(|s| *s == which).count();
    assert_eq!(count(&Step::Stopped), 4);
    assert_eq!(count(&Step::RestartInterruption), 1);
    // Restart old PSW: BC mode, ILC 2 of SIGP, after the SIGP.
    assert_eq!(
        mem.read_u64(8).unwrap(),
        0x0000_0000_8000_1020,
        "restart old PSW"
    );
    // Store status: clock comparator, the PSW after SIGP stop and store
    // status, prefix, FPR 2, GR3, CR2.
    assert_eq!(mem.read_u64(224).unwrap(), 0x0123_4567_89AB_CD00);
    assert_eq!(mem.read_u64(256).unwrap(), 0x0000_0000_8000_1104);
    assert_eq!(mem.read_u32(264).unwrap(), 0);
    assert_eq!(mem.read_u64(352 + 8).unwrap(), 0x4112_3456_789A_BCDE);
    assert_eq!(mem.read_u32(384 + 12).unwrap(), 0x333);
    assert_eq!(mem.read_u32(448 + 8).unwrap(), 0);
    // The initial CPU reset: zero PSW, prefix, timers; initial CRs.
    assert_eq!(cpu.prefix, 0);
    assert_eq!(cpu.clock_comparator, 0);
    assert_eq!(cpu.cr[0], 0xE0);
    assert_eq!(cpu.cr[1], 0);
    assert_eq!(cpu.cr[2], 0xFFFF_FFFF);
    assert_eq!(cpu.cr[14], 0xC200_0000);
    assert_eq!(cpu.cr[15], 0x200);
    assert_eq!(cpu.gpr[3], 0x333);
    // Operation exception at location 0 after the reset.
    assert_eq!(mem.read_u64(40).unwrap(), 0x0000_0001_4000_0002);
    // Sense before and after the CPU reset.
    assert_eq!(cpu.gpr[1], 0x80);
}

#[test]
fn asn_on_ferrite() {
    let (cpu, _, steps) = ferrite_run(&asn());
    let exceptions: Vec<ProgramException> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    use ProgramException as P;
    assert_eq!(
        exceptions,
        [
            P::SecondaryAuthority,
            P::AsxTranslation,
            P::AfxTranslation,
            P::AsnTranslationSpecification,
            P::Specification,
            P::AsnTranslationSpecification,
            P::PcTranslationSpecification,
            P::ExTranslation,
            P::LxTranslation,
            P::LxTranslation,
            P::AsxTranslation,
            P::PrivilegedOperation,
            P::PrivilegedOperation,
            P::Specification,
            P::SpecialOperation,
        ]
    );
    // Back in the primary space of ASN 1, with the PSW-key mask of the
    // last PROGRAM TRANSFER.
    assert_eq!(cpu.cr[1], 0x0001_0000);
    assert_eq!(cpu.cr[3], 0x8000_0001);
    assert_eq!(cpu.cr[4], 0x0001_0001);
    assert_eq!(cpu.cr[7], 0x0001_0000);
    assert_eq!(cpu.cr[14], 0);
}

#[test]
fn printer_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&printer());
    let interruptions: Vec<&Step> = steps
        .iter()
        .filter(|s| matches!(s, Step::IoInterruption(_)))
        .collect();
    assert_eq!(interruptions, [&Step::IoInterruption(PRINTER); 9]);
    assert_eq!(steps.len(), 9 * 8 + 6 + 1 + 2);
    // The last program, in EC mode: the I/O address at 186, the CSW of a
    // write without chaining.
    assert_eq!(mem.read_u16(186).unwrap(), PRINTER);
    assert_eq!(mem.read_u64(64).unwrap(), 0x0000_20A8_0C00_0000);
    // Sense byte 0 after the full line: no error.
    assert_eq!(mem.read_u8(0x3000).unwrap(), 0);
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
}

/// The program of extended real addressing on Ferrite alone: what the
/// lockstep compares step by step, at its end (D137).
#[test]
fn extended_real_addressing_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&extended_real_addressing());
    assert!(steps.contains(&Step::IoInterruption(PRINTER)), "{steps:?}");
    // LRA: the 26-bit addresses; the invalid page's entry, cc 2 then.
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5], cpu.gpr[6]),
        (0x0200_5000, 0x02FF_F000, 0x0300_5000, 0x0000_300E)
    );
    // ISKE: the key SSKE set; ISK: the key of X'5000', bits 8-20.
    assert_eq!((cpu.gpr[12] & 0xF8, cpu.gpr[13] & 0xF8), (0x50, 0x00));
    // The sense byte through the 31-bit IDAW, the stores through DAT,
    // the load back; then the addressing exception beyond 48 MiB.
    assert_eq!(mem.read_u8(0x0200_5800).unwrap(), 0);
    assert_eq!(mem.read_u32(0x0200_5000).unwrap(), 0xC1C2_C3C4);
    assert_eq!(mem.read_u32(0x02FF_FFFC).unwrap(), 0xC1C2_C3C4);
    assert_eq!(cpu.gpr[7], 0xC1C2_C3C4);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!(mem.read_u64(64).unwrap() & 0xFFFF_0000, 0x0C00_0000);
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
}

// ---------------------------------------------------------------------
// Lockstep against the oracle
// ---------------------------------------------------------------------

/// Compares the states after a step. A difference says why the oracle's
/// step ended (`ended`): a step through an enabled wait that comes back
/// with the CPU still waiting, for one, is the oracle's, and without
/// the reason a difference that does not come again cannot be put to
/// either side.
fn compare(program: &str, step: usize, ferrite: &CpuState, oracle: &CpuState, ended: StopReason) {
    // The CPU timer runs in real time on the oracle.
    let mut oracle = oracle.clone();
    let mut ferrite = ferrite.clone();
    oracle.cpu_timer = 0;
    ferrite.cpu_timer = 0;
    assert_eq!(
        ferrite.psw,
        oracle.psw,
        "{program}, step {step}: PSW differs (ferrite {:02X?}, oracle {:02X?}; \
         the oracle's step ended by {ended:?})",
        &ferrite.psw[..8],
        &oracle.psw[..8]
    );
    assert_eq!(
        ferrite, oracle,
        "{program}, step {step}: state differs (the oracle's step ended by {ended:?})"
    );
}

/// Compares the contents of a page of storage.
fn compare_page(oracle: &mut Client, mem: &MainStorage, program: &Program, step: usize, page: u64) {
    let program_name = program.name;
    let mut ours = vec![0u8; PAGE as usize];
    mem.read(page, &mut ours).unwrap();
    let mut theirs = oracle
        .read_storage(page, PAGE as u32)
        .expect("read storage");
    if page == 0 {
        // The interval timer at location 80, and the CPU timer stored by
        // store status at 216, run in real time on the oracle (N2).
        for range in [0x50..0x54, 216..224] {
            ours[range.clone()].fill(0);
            theirs[range].fill(0);
        }
    }
    for &(start, len) in &program.unpredictable {
        for abs in (start..start + len).filter(|a| (page..page + PAGE).contains(a)) {
            ours[(abs - page) as usize] = 0;
            theirs[(abs - page) as usize] = 0;
        }
    }
    if let Some(i) = (0..ours.len()).find(|&i| ours[i] != theirs[i]) {
        let end = (i + 8).min(ours.len());
        panic!(
            "{program_name}, step {step}: storage differs at {:#x}: ferrite {:02X?} oracle {:02X?}",
            page + i as u64,
            &ours[i..end],
            &theirs[i..end]
        );
    }
}

fn lockstep(oracle: &mut Client, program: &Program) -> usize {
    let timeout = Duration::from_secs(5);
    let (mut cpu, mem) = ferrite_setup(program);

    oracle.reset(Arch::S370, true).expect("reset");
    for (addr, bytes) in &program.parts {
        oracle.load(*addr, bytes).expect("load");
    }
    for (addr, key) in &program.keys {
        oracle.set_keys(*addr, &[*key]).expect("set keys");
    }
    oracle.set_state(&oracle_state(&cpu)).expect("set state");
    oracle.changed_pages(true).expect("reset change bits");
    mem.reset_change_bits();
    // The oracle takes instruction-fetch exceptions before counting a step.
    cpu.settle(&mem).expect("settle");

    for step in 1..=100_000 {
        match cpu.step(&mem) {
            Step::Unimplemented(what) => panic!("{}: unimplemented: {what}", program.name),
            Step::Wait => panic!("{}: Ferrite waits before the oracle", program.name),
            Step::Stopped => panic!("{}: Ferrite is stopped before the oracle", program.name),
            Step::FetchException(e) => {
                panic!("{}: fetch exception {e:?} after settle", program.name)
            }
            _ => {}
        }
        cpu.settle(&mem).expect("settle");
        // The oracle's step goes on through an enabled wait until an
        // interruption ends it.
        if enabled_wait(&cpu.psw) {
            match cpu.step(&mem) {
                Step::IoInterruption(_) | Step::ExternalInterruption(_) => {}
                s => panic!("{}, step {step}: {s:?} in an enabled wait", program.name),
            }
            cpu.settle(&mem).expect("settle");
        }
        // A fault of the oracle is printed as it names itself (ORACLE
        // FAULT), which tells it from a difference.
        let r = oracle
            .step_through_wait(1, timeout)
            .unwrap_or_else(|e| panic!("{}, step {step}: {e}", program.name));
        assert_eq!(
            r.executed, 1,
            "{}, step {step}: oracle did not execute (its step ended by {:?})",
            program.name, r.stop_reason
        );
        compare(
            program.name,
            step,
            &oracle_state(&cpu),
            &r.state,
            r.stop_reason,
        );

        let cpu_stored = |page: &u64| !program.io_pages.contains(page);
        let oracle_pages: Vec<u64> = (oracle.changed_pages(true).expect("changed pages"))
            .into_iter()
            .filter(cpu_stored)
            .collect();
        let ferrite_pages: Vec<u64> = mem.changed_pages().into_iter().filter(cpu_stored).collect();
        mem.reset_change_bits();
        // Hercules sets the change bit when it checks a store operand,
        // even if an exception then prevents the store (N1): extra
        // oracle pages are accepted if their contents agree.
        assert!(
            ferrite_pages.iter().all(|p| oracle_pages.contains(p)),
            "{}, step {step}: changed pages differ: ferrite {ferrite_pages:X?} oracle {oracle_pages:X?}",
            program.name
        );
        for page in oracle_pages {
            compare_page(oracle, &mem, program, step, page);
        }

        if cpu.state == RunState::Stopped {
            // The oracle starts the CPU again with the next step.
            assert_eq!(
                r.stop_reason,
                StopReason::Stopped,
                "{}, step {step}",
                program.name
            );
            cpu.start();
            cpu.settle(&mem).expect("settle");
            continue;
        }
        if cpu.psw.wait {
            assert_eq!(
                r.stop_reason,
                StopReason::WaitState,
                "{}, step {step}",
                program.name
            );
            for page in &program.io_pages {
                compare_page(oracle, &mem, program, step, *page);
            }
            return step;
        }
        assert_eq!(
            r.stop_reason,
            StopReason::CountReached,
            "{}, step {step}",
            program.name
        );
    }
    panic!("{}: did not reach a wait state", program.name);
}

/// A difference of the PSWs names why the oracle's step ended.
#[test]
#[should_panic(expected = "printer, step 44: PSW differs")]
fn a_psw_that_differs_is_reported() {
    let (ferrite, oracle) = two_states(|cpu| cpu.psw.address = 0x106C);
    compare("printer", 44, &ferrite, &oracle, StopReason::WaitState);
}

#[test]
#[should_panic(expected = "the oracle's step ended by WaitState)")]
fn a_psw_that_differs_says_why_the_oracles_step_ended() {
    let (ferrite, oracle) = two_states(|cpu| cpu.psw.address = 0x106C);
    compare("printer", 44, &ferrite, &oracle, StopReason::WaitState);
}

/// So does a difference of the rest of the state.
#[test]
#[should_panic(expected = "state differs (the oracle's step ended by Timeout)")]
fn a_state_that_differs_says_why_the_oracles_step_ended() {
    let (ferrite, oracle) = two_states(|cpu| cpu.gpr[5] = 1);
    compare("printer", 44, &ferrite, &oracle, StopReason::Timeout);
}

/// The state of a CPU, and of the same CPU after `change`.
fn two_states(change: impl FnOnce(&mut Cpu)) -> (CpuState, CpuState) {
    let mut cpu = Cpu::new();
    cpu.psw.address = 0x1300;
    let before = oracle_state(&cpu);
    change(&mut cpu);
    (before, oracle_state(&cpu))
}

/// The oracle at `addr` for the test `suite`: live, recorded or replayed
/// (D120; `ferrite_oracle::Client::open`).
fn open(addr: &str, suite: &str) -> (Client, ServerInfo) {
    Client::open(addr, &Recorded::new(suite, &[])).expect("connect to oracle")
}

/// Runs `run` on `oracle`. On replay, a difference `run` panics with
/// gets [`REPLAYED`] added, a misfit ([`MISFIT`]) not: until the
/// chain's next whole check, a recording that does not fit can look
/// like a difference of the emulator (D120, amendment B).
fn noting<T>(oracle: &mut Client, run: impl FnOnce(&mut Client) -> T) -> T {
    if !oracle.replaying() {
        return run(oracle);
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(oracle))) {
        Ok(v) => v,
        Err(e) => {
            let what = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            // A misfit is the recording's already.
            if what.contains(MISFIT) {
                std::panic::resume_unwind(e);
            }
            panic!("{what}\n{REPLAYED}");
        }
    }
}

#[test]
fn lockstep_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_ADDR") else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping lockstep test");
        return;
    };
    let (mut oracle, info) = open(&addr, "lockstep_against_hercules");
    assert_eq!(info.main_size, MAIN_SIZE, "oracle main storage size");
    for program in programs() {
        let steps = noting(&mut oracle, |oracle| lockstep(oracle, &program));
        eprintln!("{}: {steps} steps identical", program.name);
    }
    oracle.bye().expect("bye");
}

/// Extended real addressing against the oracle with 48 MiB, at
/// `FERRITE_ORACLE_ERA_ADDR` (`tools/oracle/oracle-era.cnf`, D137).
#[test]
fn extended_real_addressing_lockstep_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_ERA_ADDR") else {
        eprintln!("FERRITE_ORACLE_ERA_ADDR not set; skipping the lockstep test above 16 MiB");
        return;
    };
    let (mut oracle, info) = open(&addr, "extended_real_addressing_lockstep_against_hercules");
    assert_eq!(info.main_size, ERA_MAIN_SIZE, "oracle main storage size");
    let program = extended_real_addressing();
    let steps = noting(&mut oracle, |oracle| lockstep(oracle, &program));
    eprintln!("{}: {steps} steps identical", program.name);
    oracle.bye().expect("bye");
}

/// The VM assist's programs against the oracle with ECPS:VM on, at
/// `FERRITE_ORACLE_VMA_ADDR` (`tools/oracle/oracle-ecpsvm.cnf`).
#[test]
fn vm_assist_lockstep_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_VMA_ADDR") else {
        eprintln!("FERRITE_ORACLE_VMA_ADDR not set; skipping the VM assist's lockstep test");
        return;
    };
    let (mut oracle, info) = open(&addr, "vm_assist_lockstep_against_hercules");
    assert_eq!(info.main_size, MAIN_SIZE, "oracle main storage size");
    for program in [vm_assist(true), vm_assist(false)] {
        let steps = noting(&mut oracle, |oracle| lockstep(oracle, &program));
        eprintln!("{}: {steps} steps identical", program.name);
    }
    oracle.bye().expect("bye");
}

/// The instructions beyond S/370 against the oracle with Hercules' S/370
/// instruction extension on, at `FERRITE_ORACLE_X370_ADDR`
/// (`tools/oracle/oracle-x370.cnf`).
#[test]
fn beyond_s370_lockstep_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_X370_ADDR") else {
        eprintln!("FERRITE_ORACLE_X370_ADDR not set; skipping the lockstep test beyond S/370");
        return;
    };
    let (mut oracle, info) = open(&addr, "beyond_s370_lockstep_against_hercules");
    assert_eq!(info.main_size, MAIN_SIZE, "oracle main storage size");
    for program in [
        beyond_s370(),
        mode_instructions(),
        storage_instructions(),
        n3_instructions(),
        etf2_instructions(),
        interruptible_instructions(),
        z_instructions(),
        extended_immediate_instructions(),
        general_instructions_extension(),
        distinct_operands_instructions(),
        load_store_on_condition(),
        interlocked_access(),
        compare_and_swap_and_store(),
        extended_translation_3(),
        square_root(),
        additional_registers(),
        sign_handling(),
        multiply_add(),
        multiply_unnormalized(),
        hfp_extensions(),
        binary_floating_point(),
        ieee_exception_simulation(),
        floating_point_extension(),
        message_security_assist(),
        msa_extension_1(),
        msa_extension_2(),
        msa_extension_3(),
        msa_extension_4(),
        msa_extensions_5_and_7(),
        compression_call_expansion(),
        compression_call_compression(),
    ] {
        let steps = noting(&mut oracle, |oracle| lockstep(oracle, &program));
        eprintln!("{}: {steps} steps identical", program.name);
    }
    oracle.bye().expect("bye");
}

#[test]
fn beyond_s370_on_ferrite() {
    use ProgramException as P;
    let (cpu, _, steps) = ferrite_run(&beyond_s370());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<P> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    assert_eq!(
        exceptions,
        [
            P::FixedPointOverflow,
            P::FloatingPointDivide,
            P::Specification,
            P::ExponentOverflow,
            P::ExponentUnderflow,
            P::Operation
        ]
    );
    // The loops: BRCT three times, BRXLE six, BRXH three; BRXLE to itself
    // until the index is above the compare value.
    assert_eq!((cpu.gpr[4], cpu.gpr[8], cpu.gpr[9]), (15, 6, 3));
    // MS and MSR, then AHI by EXECUTE, then the AHI that overflowed.
    assert_eq!(cpu.gpr[2], 0xFFFF_FFFD);
    assert_eq!(cpu.gpr[1], 0x8000_0000);
    // IPM: condition code 2 and program mask 7 over the register's rest,
    // which the subroutine's IPM left from the instruction before it.
    assert_eq!(cpu.gpr[10] >> 24, 0x27);
    // BRAS by EXECUTE: the link is the address after EXECUTE, and the
    // subroutine came back there.
    assert_eq!(cpu.gpr[14] >> 24, 0);
    // DXR's last quotient, with the exponent-underflow mask: the
    // characteristic 128 more.
    assert_eq!(cpu.fpr[0], 0x4280_0000_0000_0000);
    assert_eq!(cpu.fpr[1], 0x3400_0000_0000_0000);
}

#[test]
fn mode_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&mode_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Operation),
            &Step::ProgramInterruption(P::Operation),
            &Step::FetchException(P::Specification)
        ]
    );
    // After SAM31 an address has 24 bits and BALR's link its S/370 form.
    assert_eq!(cpu.gpr[3], 0x4000_1010);
    // BSM 6,0 took bit 0; BASSM 10,0 stored its link without a branch.
    assert_eq!((cpu.gpr[6], cpu.gpr[10]), (0x7FFF_FFFF, 0x0000_1208));
    // The last operation exception was X'010E' at X'1606'.
    assert_eq!(cpu.gpr[1], 4);
    assert_eq!(cpu.gpr[14], 0x0000_1801);
    // The branch to X'1801': a specification exception there.
    assert_eq!(old_psw(&mem).interruption_code, 6);
}

#[test]
fn n3_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&n3_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::FixedPointDivide),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    assert_eq!(steps.len(), 48);
    // The reversed word and halfword, loaded and stored.
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x1122_3344, 0));
    assert_eq!(mem.read_u32(0x1820).unwrap(), 0x4433_2211);
    assert_eq!(mem.read_u32(0x1824).unwrap(), 0x5566_0000);
    // 1 FFFFFFFF + 0 1 = 2 0, then doubled; 1 0 - 0 1 = 0 FFFFFFFF, then
    // the low word minus itself.
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (4, 0x4433_2211));
    assert_eq!((cpu.gpr[6], cpu.gpr[7]), (0x4433_2211, 0));
    // The pair after the divide by zero: as SLR and LA left it.
    assert_eq!((cpu.gpr[8], cpu.gpr[9]), (0, 5));
    // EPSW's first word is the BC-mode PSW's; LARL by EXECUTE counted
    // from its own place; BRASL's link.
    assert_eq!(cpu.gpr[10], 0);
    assert_eq!((cpu.gpr[1], cpu.gpr[14]), (0x0000_1850, 0x0000_1082));
    assert_eq!((cpu.gpr[11], cpu.gpr[12]), (0x1900, 0x1800));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn etf2_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&etf2_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    assert_eq!(steps.len(), 123);
    let read = |at: u64, len: usize| {
        let mut b = vec![0u8; len];
        mem.read(at, &mut b).unwrap();
        b
    };
    let text = ETF2_TEXT.to_vec();
    let unicode: Vec<u8> = text.iter().flat_map(|&b| [0, b]).collect();
    // TROO's complement of the text, TROT's Unicode, TRTO's text again,
    // and TRTT's Unicode with its bytes exchanged.
    assert_eq!(
        read(0x5FEF, 66),
        [
            vec![0],
            text.iter().map(|b| !b).collect::<Vec<u8>>(),
            vec![0]
        ]
        .concat()
    );
    assert_eq!(read(0x7000, 129), [unicode.clone(), vec![0]].concat());
    assert_eq!(read(0x8000, 65), [text.clone(), vec![0]].concat());
    assert_eq!(
        read(0x8FF8, 129),
        [
            text.iter().flat_map(|&b| [b, 0]).collect::<Vec<u8>>(),
            vec![0]
        ]
        .concat()
    );
    // MVCLU: the Unicode text, then the padding character to the end.
    assert_eq!(read(0xA004, 128), unicode);
    assert_eq!(read(0xA084, 4), [0x20, 0x41, 0x20, 0x41]);
    assert_eq!(read(0xB234, 6), [0x20, 0x41, 0x20, 0x41, 0, 0]);
    // The number that PKA packed, as PKU packed it again, and its
    // digits by UNPKA and UNPKU; PKA by EXECUTE packed five digits.
    let mut packed = vec![0u8; 12];
    packed.extend([0x12, 0x34, 0x56, 0x7C]);
    assert_eq!(read(0xB8A0, 16), packed);
    assert_eq!(read(0xB820, 8), b"01234567");
    assert_eq!(read(0xB878, 8), [0, 0x34, 0, 0x35, 0, 0x36, 0, 0x37]);
    assert_eq!(read(0xB8CD, 3), [0x34, 0x56, 0x7C]);
    // The last TROO ended an execution where storage does, and the
    // next had the addressing exception at its first character.
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]),
        (0x0010_0000, 0x40, 0x3040)
    );
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn interruptible_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&interruptible_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    assert_eq!(steps.len(), 105);
    // The tree has the pair of 7 where 9 was.
    assert_eq!(mem.read_u32(0x3010).unwrap(), 7);
    assert_eq!(mem.read_u32(0x3014).unwrap(), 0x77);
    // CFC's units before storage ended, CUSE's operands as no byte
    // were compared, with zeros in bits 0-7 of the addresses, and the
    // index of UPT as it was.
    assert_eq!(cpu.gpr[2], 0x000F_FF00);
    assert_eq!((cpu.gpr[3], cpu.gpr[5]), (0x200, 0x40));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn z_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&z_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::FixedPointOverflow),
            &Step::ProgramInterruption(P::Data),
            &Step::ProgramInterruption(P::FixedPointDivide),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    assert_eq!(steps.len(), 48);
    // The halves: X'12345678' masked to X'00000078', then the two bits.
    assert_eq!((cpu.gpr[1], cpu.gpr[13]), (0x8000_8078, 0x4000));
    // 100 + 7 - X'80000001' overflows to X'8000006A'; with X'7FFFFFFF'
    // added and X'80000001' subtracted, both logically, X'80000068',
    // which CVDY stored as -2,147,483,544; MSY's 7 times X'10000' is
    // stored.
    assert_eq!(mem.read_u32(0x3EF4).unwrap(), 0x7483_544D);
    assert_eq!(mem.read_u32(0x3F00).unwrap(), 0x0007_0000);
    // LB's positive byte, LY by EXECUTE, IILL by EXECUTE in register 8.
    assert_eq!((cpu.gpr[7], cpu.gpr[8]), (0x64, 0x0000_ABCD));
    // The overflow left its sum; the divide left the rightmost 32 bits.
    assert_eq!((cpu.gpr[3], cpu.gpr[6]), (0x8000_0006, 21_474));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn extended_immediate_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&extended_immediate_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::FixedPointOverflow),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    assert_eq!(steps.len(), 46);
    // The last byte and halfword of X'FFFF80F1', with the sign and with
    // zeros.
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0xFFFF_FFF1, 0xFFFF_80F1, 0x0000_00F1, 0x0000_80F1)
    );
    // LT's last word, LLC's byte and LLH's halfword at an odd address.
    assert_eq!(
        (cpu.gpr[6], cpu.gpr[7], cpu.gpr[8]),
        (0x0001_0000, 0x0000_0080, 0x0000_A1B2)
    );
    // AFI by EXECUTE in register 10, LT by EXECUTE.
    assert_eq!((cpu.gpr[10], cpu.gpr[11]), (0x0000_0010, 0x80A1_B2C3));
    // The overflow left its sum.
    assert_eq!((cpu.gpr[1], cpu.gpr[13]), (0x8000_0000, 0x4000));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn distinct_operands_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&distinct_operands_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [&Step::ProgramInterruption(P::FixedPointOverflow); 4]
    );
    assert_eq!(steps.len(), 96);
    // The operands stayed: registers 1, 2, 3, 6 and 7.
    assert_eq!(
        (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], cpu.gpr[6], cpu.gpr[7]),
        (0x1234_5678, 0x8000_0008, 0x7FFF_FFFF, 0xFFFF_FFFF, 0)
    );
    // Register 4, shifted left and right in its own register.
    assert_eq!(cpu.gpr[4], 0x0000_0001);
    // Register 8: X'12345677' doubled, and X'7FFF' more.
    assert_eq!(cpu.gpr[8], 0x2468_ACEE + 0x7FFF);
    // By EXECUTE: AHIK 5,3,-2 and then SRLK 5,3,8 in register 5, which
    // the overflows changed after; ARK in register 11.
    assert_eq!((cpu.gpr[9], cpu.gpr[11]), (0x53, 0x9234_5680));
    // The last overflow left its result.
    assert_eq!(cpu.gpr[5], 0x2345_6780);
    assert_eq!(old_psw(&mem).interruption_code, 8);
}

#[test]
fn load_store_on_condition_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&load_store_on_condition());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(exceptions, [&Step::ProgramInterruption(P::Addressing); 2]);
    assert_eq!(steps.len(), 56);
    // Each of LOCR's four masks was met once.
    for r in 4..8 {
        assert_eq!(cpu.gpr[r], 0x2222_2222, "register {r}");
    }
    // LOC with a mask that was met; never with one that was not; with
    // the negative displacement.
    assert_eq!(
        (cpu.gpr[8], cpu.gpr[9], cpu.gpr[10]),
        (0xAABB_CCDD, 0, 0x0102_0304)
    );
    // STOC stored register 1 four times, register 2 never, and
    // register 10 below the base.
    for word in 0..4 {
        assert_eq!(mem.read_u32(0xD44 + 4 * word).unwrap(), 0x1111_1111);
    }
    assert_eq!(mem.read_u32(0x3FF8).unwrap(), 0x0102_0304);
    // By EXECUTE: LOC in register 14, LOCR in register 11.
    assert_eq!((cpu.gpr[14], cpu.gpr[11]), (0xAABB_CCDD, 0x2222_2222));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn interlocked_access_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&interlocked_access());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::FixedPointOverflow),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing),
        ]
    );
    assert_eq!(steps.len(), 39);
    let word = |at: u64| mem.read_u32(at).unwrap();
    // LAA four times and by EXECUTE (ASI and ALSI between them cancel
    // each other): X'10' + 5 + 5 + 5 + X'1A', and what each found.
    assert_eq!(word(0xD40), 0x39);
    assert_eq!((cpu.gpr[12], cpu.gpr[8]), (0x1F, 0x0102_0304));
    assert_eq!(word(0x3FFC), 0x0102_0309);
    // LAAL twice; LAN; LAX three times, to zero at last; LAO.
    assert_eq!((word(0xD50), cpu.gpr[2]), (9, 4));
    assert_eq!((word(0xD44), cpu.gpr[5]), (0x0000_0078, 0x1234_5678));
    assert_eq!((word(0xD48), cpu.gpr[6]), (0, 0x1234_5678));
    assert_eq!((word(0xD4C), cpu.gpr[7]), (0x9234_56FF, 0x1234_5678));
    // The pairs.
    assert_eq!((cpu.gpr[10], cpu.gpr[11]), (0xAAAA_AAAA, 0xC1C2_C3C4));
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0xBBBB_BBBB, 0xAAAA_AAAA));
    // The sums in storage, on a boundary and off it.
    assert_eq!(mem.read_u64(0xD60).unwrap(), 0x0000_0001_0000_0001);
    assert_eq!(mem.read_u64(0xD68).unwrap(), 0x0000_0100_0200_0000);
    // The overflow stored the sum and loaded what was there.
    assert_eq!((word(0xD54), cpu.gpr[1]), (0x8000_0000, 0x7FFF_FFFF));
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn compare_and_swap_and_store_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&compare_and_swap_and_store());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Addressing),
        ]
    );
    assert_eq!(steps.len(), 38);
    // The first operand has the replacement value; the store values of
    // 1, 2, 4 and 8 bytes, and the one by EXECUTE.
    assert_eq!(mem.read_u32(0xD40).unwrap(), 0xC1C2_C3C4);
    assert_eq!(mem.read_u64(0xD50).unwrap(), 0xD1F0_D1D2_D1D2_D3D4);
    assert_eq!(mem.read_u64(0xD58).unwrap(), 0xD1D2_D3D4_D5D6_D7D8);
    assert_eq!(mem.read_u32(0xD64).unwrap(), 0xD1D2_D3D4);
    // With the reserved bits: register 5 loaded, then the swap.
    assert_eq!(cpu.gpr[5], 0xA1A2_A3A4);
    assert_eq!(mem.read_u32(0xD44).unwrap(), 0xC1C2_C3C4);
    assert_eq!(mem.read_u32(0xD60).unwrap(), 0xD1D2_D3D4);
    // Register 0 as R3 was not equal: nothing swapped.
    assert_eq!(mem.read_u32(0xD48).unwrap(), 0xB1B2_B3B4);
    // The last one changed nothing: register 3 keeps what was loaded
    // for it.
    assert_eq!(cpu.gpr[3], 7);
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn extended_translation_3_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&extended_translation_3());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Addressing),
            &Step::ProgramInterruption(P::Addressing),
        ]
    );
    assert_eq!(steps.len(), 111);
    // What CU41 placed last: a character of each size but two bytes,
    // and a low surrogate.
    let mut placed = [0u8; 14];
    mem.read(0x3000, &mut placed).unwrap();
    assert_eq!(
        placed,
        [
            0x41, 0xE0, 0xA0, 0x80, 0xEF, 0xBF, 0xBF, 0xF0, 0x90, 0x91, 0x81, 0xED, 0xBF, 0xBF
        ]
    );
    // The conversion whose first operand is beyond the storage left
    // its registers.
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (0x00F0_0000, 0x2080, 4)
    );
    assert_eq!(old_psw(&mem).interruption_code, 5);
}

#[test]
fn square_root_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&square_root());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(exceptions, [&Step::ProgramInterruption(P::SquareRoot); 3]);
    assert_eq!(steps.len(), 64);
    // The operands less than zero left the registers 0 and 2. Register
    // 4 has the short root of register 2's left half, 2, and to its
    // right what the long root by EXECUTE had placed before. Register
    // 6 has the short root of 3 beside the right half of 3.
    assert_eq!(
        cpu.fpr,
        [
            0xC140_0000_0000_0000,
            0xC140_0000_0000_0000,
            0x4116_A09E_7D1F_DA11,
            0x411B_B67B_0000_0000,
        ]
    );
    assert_eq!(old_psw(&mem).interruption_code, 0x1D);
}

#[test]
fn additional_registers_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&additional_registers());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let (data, specification) = (
        &Step::ProgramInterruption(P::Data),
        &Step::ProgramInterruption(P::Specification),
    );
    assert_eq!(
        exceptions,
        [
            data,
            data,
            data,
            specification,
            specification,
            specification,
            specification,
            data,
            data,
            data,
            data,
            data,
        ]
    );
    assert_eq!(steps.len(), 133);
    // Store extended status at address: incorrect state for the CPU
    // itself (the cc 3 for the one that is not there is the oracle's
    // to compare).
    assert_eq!(cpu.gpr[4], 0x200);
    // The sixteen as they were loaded, by their stores.
    for r in 0..16u64 {
        let whole = if r < 15 {
            0x4100_0000_0000_0000 | (r + 1) << 52
        } else {
            0x4210_0000_0000_0000
        };
        assert_eq!(
            mem.read_u64(0x900 + 8 * r).unwrap(),
            whole | 0x0000_0123_4567_8900 | r,
            "{r}"
        );
    }
    // The stores without the bit did not happen; STE stored a left half.
    assert_eq!(mem.read_u64(0xAF8).unwrap(), 0);
    assert_eq!(mem.read_u64(0xAF0).unwrap(), 0x4140_0123_0000_0000);
    // The last data exception is the decimal one: the code zero.
    assert_eq!(mem.read_u32(144).unwrap(), 0);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0007);
}

#[test]
fn sign_handling_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&sign_handling());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(exceptions, [&Step::ProgramInterruption(P::Data); 8]);
    assert_eq!(steps.len(), 95);
    // Through the additional registers: the number with its sign
    // inverted, copied, set to one, set to zero.
    let stored: Vec<u64> = (0..10)
        .map(|i| mem.read_u64(0x900 + 8 * i).unwrap())
        .collect();
    assert_eq!(
        stored[..4],
        [
            0xC212_3456_789A_BCDE,
            0xC212_3456_789A_BCDE,
            0xC212_3456_789A_BCDE,
            0x4212_3456_789A_BCDE,
        ]
    );
    // The last data exception is by EXECUTE: the code 1.
    assert_eq!(mem.read_u32(144).unwrap(), 1);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0007);
}

#[test]
fn multiply_add_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&multiply_add());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(steps.len(), 142);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let (overflow, underflow, data) = (
        Step::ProgramInterruption(P::ExponentOverflow),
        Step::ProgramInterruption(P::ExponentUnderflow),
        Step::ProgramInterruption(P::Data),
    );
    assert_eq!(
        exceptions,
        [
            &overflow, &overflow, &overflow, &underflow, &underflow, &underflow, &data, &data,
            &data, &data, &data, &data, &data, &data, &overflow, &overflow
        ]
    );
    // Through the additional registers: 7, 8 and 15 long, 9 and 5
    // short, and a zero.
    let stored: Vec<u64> = (0..6)
        .map(|i| mem.read_u64(0x900 + 8 * i).unwrap())
        .collect();
    assert_eq!(
        stored,
        [
            0x4170_0000_0000_0000,
            0x4180_0000_0000_0000,
            0x41F0_0000_0000_0000,
            0x4190_0000_DEAD_BEEF,
            0x4150_0000_0000_0000,
            0,
        ]
    );
    // The last one: 3 * 2 - 1 in S/370's registers; before it an
    // exponent overflow of an instruction of six bytes.
    assert_eq!(cpu.fp_reg(0), 0x4150_0000_0000_0000);
    assert_eq!(mem.read_u32(140).unwrap(), 6 << 16 | 0x000C);
    // The data exceptions of the EC mode stored the code 1.
    assert_eq!(mem.read_u32(144).unwrap(), 1);
}

#[test]
fn multiply_unnormalized_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&multiply_unnormalized());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(steps.len(), 187);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let (specification, data) = (
        Step::ProgramInterruption(P::Specification),
        Step::ProgramInterruption(P::Data),
    );
    assert_eq!(
        exceptions,
        [
            &specification,
            &specification,
            &data,
            &data,
            &data,
            &data,
            &data,
            &data,
            &data,
            &data,
            &data,
            &specification,
            &specification,
            &specification,
        ]
    );
    // Through the additional registers: 6 in 9 and 11, 7 in 13 and 15
    // and in 1 and 3, the parts of 6 in 5 and 7, 6 in 12 and 14, the
    // high-order part of 7, the low-order part of 7, and 13 in 12 and
    // 14.
    let stored: Vec<u64> = (0..14)
        .map(|i| mem.read_u64(0x900 + 8 * i).unwrap())
        .collect();
    let (high, low) = (0x4200_0000_0000_0000u64, 0x3400_0000_0000_0000u64);
    assert_eq!(
        stored,
        [
            high | 6 << 48,
            low,
            high | 7 << 48,
            low,
            high | 7 << 48,
            low,
            high | 6 << 48,
            low,
            high | 6 << 48,
            low,
            high | 7 << 48,
            low,
            high | 13 << 48,
            low,
        ]
    );
    // The last one: 3 * 2 + 1 in S/370's registers, by the pair's
    // higher one; before it a specification exception of an
    // instruction of four bytes.
    assert_eq!((cpu.fp_reg(4), cpu.fp_reg(6)), (high | 7 << 48, low));
    assert_eq!(mem.read_u32(140).unwrap(), 4 << 16 | 0x0006);
    // The data exceptions of the EC mode stored the code 1.
    assert_eq!(mem.read_u32(144).unwrap(), 1);
}

#[test]
fn hfp_extensions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&hfp_extensions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(steps.len(), 186);
    let exceptions: Vec<P> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    assert_eq!(
        exceptions,
        [
            P::ExponentOverflow,
            P::SquareRoot,
            P::SquareRoot,
            P::SquareRoot,
            P::ExponentOverflow,
            P::ExponentUnderflow,
            P::Specification,
            P::Specification,
            P::Specification,
            P::Specification,
            P::Specification,
            P::Data,
            P::Data,
            P::Data,
            P::Data,
            P::Data,
            P::Data,
            P::Data,
            P::Data,
            P::Specification,
            P::Specification,
            P::SquareRoot,
            P::SquareRoot,
            P::ExponentOverflow,
        ]
    );
    // Through the additional registers: LTXR's pair, LXDR's, the root
    // of 4, X'12345678' as an extended number, that rounded to a
    // short one beside a right half, the integer of -1.123, a product
    // of zero, and LXE's pair.
    let stored: Vec<u64> = (0..13)
        .map(|i| mem.read_u64(0x900 + 8 * i).unwrap())
        .collect();
    assert_eq!(
        stored,
        [
            0xC112_3456_789A_BCDE,
            0xB3FE_DCBA_9876_5432,
            0xC112_3456_789A_BCDE,
            0xB300_0000_0000_0000,
            0x4120_0000_0000_0000,
            0x3300_0000_0000_0000,
            0x4812_3456_7800_0000,
            0x3A00_0000_0000_0000,
            0x4812_3456_9876_5432,
            0xC110_0000_0000_0000,
            0,
            0xC112_3456_0000_0000,
            0xB300_0000_0000_0000,
        ]
    );
    // CFXR of the extended X'12345678'.
    assert_eq!(cpu.gpr[6], 0x1234_5678);
    // The last one: LNXR in S/370's registers; before it an exponent
    // overflow of an instruction of four bytes.
    assert_eq!(
        (cpu.fp_reg(0), cpu.fp_reg(2)),
        (0xC112_3456_789A_BCDE, 0xB3FE_DCBA_9876_5432)
    );
    assert_eq!(mem.read_u32(140).unwrap(), 4 << 16 | 0x000C);
    // The data exceptions of the EC mode stored the code 1.
    assert_eq!(mem.read_u32(144).unwrap(), 1);
}

#[test]
fn general_instructions_extension_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&general_instructions_extension());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::FixedPointOverflow),
            &Step::ProgramInterruption(P::Data),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Execute),
            &Step::ProgramInterruption(P::Data),
        ]
    );
    assert_eq!(steps.len(), 87);
    // Five branches were not taken.
    assert_eq!(cpu.gpr[9], 5);
    // LHRL, MFY's product of 6, 100000, -2 and 3, and LRL by EXECUTE.
    assert_eq!(cpu.gpr[6], 0xFFFF_FFFF);
    assert_eq!(cpu.gpr[7], (-3_600_000i32) as u32);
    assert_eq!(cpu.gpr[8], 5);
    // EXECUTE RELATIVE LONG of LA, the second with a byte of R1.
    assert_eq!(
        (cpu.gpr[10], cpu.gpr[11], cpu.gpr[0] >> 24),
        (0x123, 0x321, 0x08)
    );
    // STRL and STHRL beside the instructions.
    assert_eq!(mem.read_u32(0x1C08).unwrap(), 0x8001_FFFE);
    assert_eq!(mem.read_u32(0x1C0C).unwrap(), 0xFFFE_0000);
    // What was moved, and the sums: the overflow left its sum.
    assert_eq!(mem.read_u32(0x4000).unwrap(), 0x1234_0000);
    assert_eq!(mem.read_u32(0x4004).unwrap(), 0xFFFF_FFFE);
    assert_eq!(mem.read_u64(0x4008).unwrap(), 0xFFFF_FFFF_FFFF_FFFD);
    assert_eq!(mem.read_u32(0x4010).unwrap(), 0x8000_0000);
    assert_eq!(mem.read_u32(0x4014).unwrap(), 0xFFFF_FFFF);
    assert_eq!(mem.read_u64(0x4018).unwrap(), 0x0000_0000_FFFF_FF80);
    assert_eq!(mem.read_u64(0x4020).unwrap(), 0xFFFF_FFFF_FFFF_FFFF);
    // The trap's data-exception code, and its interruption code.
    assert_eq!(mem.read_u32(144).unwrap(), 0x0000_00FF);
    assert_eq!(mem.read_u32(140).unwrap(), 4 << 16 | 7);
}

#[test]
fn storage_instructions_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&storage_instructions());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Addressing)
        ]
    );
    let read = |at: u64, len: usize| {
        let mut b = vec![0u8; len];
        mem.read(at, &mut b).unwrap();
        b
    };
    // The first area: padding, the zero that made it a string, and the
    // end of the fill.
    assert_eq!(read(0x400F, 2), [0x00, 0x5C]);
    assert_eq!(read(0x49FF, 3), [0x5C, 0x00, 0x5C]);
    assert_eq!(read(0x6354, 2), [0x5C, 0x00]);
    // The second: TRE made X'A3' of X'5C' up to the test byte X'40',
    // but not between the two operands of the two TREs.
    assert_eq!(read(0x8007, 2), [0x00, 0xA3]);
    assert_eq!(read(0x8907, 2), [0xA3, 0x5C]);
    assert_eq!(read(0x8EFF, 2), [0x5C, 0xA3]);
    assert_eq!(read(0x9007, 2), [0xA3, 0x40]);
    assert_eq!(read(0x9807, 2), [0x40, 0x00]);
    // The string's copy with its end, and the byte that made it low.
    assert_eq!(read(0xA0FF, 3), [0x5C, 0x5B, 0x5C]);
    assert_eq!(read(0xA2EF, 2), [0x5C, 0x00]);
    // Unicode of the text, with the surrogate pair last, and the text
    // again; the CUTFU that ended at an invalid byte has put its one
    // character over the first.
    assert_eq!(
        read(0xB000, 0x22),
        [
            0x00, 0x41, 0x00, 0x72, 0x00, 0xF6, 0x00, 0xDF, 0x00, 0x65, 0x00, 0x3A, 0x00, 0x20,
            0x00, 0x31, 0x00, 0x30, 0x00, 0x20, 0x20, 0xAC, 0x00, 0x20, 0xD8, 0x3D, 0xDE, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00
        ]
    );
    assert_eq!(read(0xB100, 0x15), [read(0x0E80, 0x14), vec![0]].concat());
    // The MVCLE by EXECUTE moved all its 4660 bytes.
    assert_eq!(read(0xD243, 2), [0x5C, 0x00]);
    // SRST's last execution but one ended where storage does.
    assert_eq!((cpu.gpr[1], cpu.gpr[2]), (0, 0x0010_0000));
    // Each instruction took the executions that its operands ask for:
    // the steps of the whole program.
    assert_eq!(steps.len(), 162);
}

#[test]
fn ipm_and_dxr_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&ipm_and_dxr());
    assert_eq!(
        steps.last(),
        Some(&Step::ProgramInterruption(ProgramException::Specification))
    );
    assert_eq!(cpu.gpr[10], 0x2BFF_FFFF);
    assert_eq!(cpu.fpr[..2], [0x4055_5555_5555_5555, 0x3255_5555_5555_5555]);
    assert_eq!(cpu.fpr[2..], [0x4190_0000_0000_0000, 0x3300_0000_0000_0000]);
    assert_eq!(old_psw(&mem).address, 0x102A);
}

#[test]
fn binary_floating_point_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&binary_floating_point());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<P> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    let mut expected = vec![P::Data; 8];
    expected.extend([P::Specification; 5]);
    expected.extend([P::Data, P::Data, P::Data]);
    assert_eq!(exceptions, expected);
    // The last data-exception code, and the register stored along the
    // way: the invalid-operation flag of LOAD AND TEST first.
    assert_eq!(mem.read_u32(144).unwrap(), 2);
    assert_eq!(mem.read_u32(0x900).unwrap(), 0x0080_0000);
    assert_eq!(steps.len(), 293);
}

#[test]
fn floating_point_extension_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&floating_point_extension());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<P> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    // SRNMB without the control bit; LFPC and SFPC of what the register
    // refuses, and five addresses that SRNMB refuses; CONVERT TO FIXED
    // with the inexact mask; CONVERT FROM LOGICAL with a modifier that
    // is none and with a register that is no pair; CONVERT TO LOGICAL's
    // invalid operation and its two inexact results, then its modifier
    // and its register; LFAS of a mode that is none.
    let mut expected = vec![P::Data];
    expected.extend([P::Specification; 7]);
    expected.push(P::Data);
    expected.extend([P::Specification; 2]);
    expected.extend([P::Data; 3]);
    expected.extend([P::Specification; 3]);
    assert_eq!(exceptions, expected);
    let stored: Vec<u32> = (0..44)
        .map(|k| mem.read_u32(0x900 + 4 * k).unwrap())
        .collect();
    assert_eq!(
        stored,
        [
            // The wider register by LFPC and by SFPC, and after what
            // it refused.
            0xFCFC_FF07,
            0x0404_0007,
            0x0404_0007,
            // SRNMB with the modes 1, 2, 3, 7 and 0; SRNM after the
            // mode 7.
            0xFCFC_5501,
            0xFCFC_5502,
            0xFCFC_5503,
            0xFCFC_5507,
            0xFCFC_5500,
            0xFCFC_5501,
            // The mode 7: an inexact sum and an overflow.
            0x0028_0007,
            // The modifier 3.
            0x0008_0000,
            // CONVERT FROM FIXED and LOAD ROUNDED by seven modifiers.
            0x0008_0002,
            0x0008_0002,
            0x0008_0002,
            0x0008_0002,
            0x0008_0002,
            0x0008_0002,
            0x0008_0002,
            // The control: no flag; without it the code 08.
            0x0800_0000,
            0x0800_0800,
            // CONVERT FROM LOGICAL.
            0x0008_0000,
            0x0008_0000,
            // CONVERT TO LOGICAL by its figure: a zero; 2.5 by three
            // modifiers; -0.25 toward zero and downwards; -1.5; about
            // the greatest integer; the infinities and a NaN.
            0x0000_0000,
            0x0008_0000,
            0x0008_0000,
            0x0008_0000,
            0x0008_0000,
            0x0088_0000,
            0x0088_0000,
            0x0008_0000,
            0x0088_0000,
            0x0088_0000,
            0x0088_0000,
            0x0088_0000,
            0x0088_0000,
            // CLFEBR and CLFXBR.
            0x0008_0000,
            // With the masks: the codes 80, 0C and 08; with the
            // control the invalid flag alone.
            0x8000_8000,
            0x0800_0C00,
            0x0800_0800,
            0x0880_0800,
            // The quantum flag ORed in, and after a mode that is none.
            0x0004_5503,
            0x0004_5503,
            // By EXECUTE.
            0x0008_0000,
            0,
        ]
    );
    // EXECUTE's CLFDBR 5,4,2 of 2.5, and CLFXBR 7,5,4 of 3.
    assert_eq!((cpu.gpr[5], cpu.gpr[7]), (2, 3));
    assert_eq!(steps.len(), 201);
}

#[test]
fn ieee_exception_simulation_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&ieee_exception_simulation());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<P> = steps
        .iter()
        .filter_map(|s| match s {
            Step::ProgramInterruption(e) => Some(*e),
            _ => None,
        })
        .collect();
    let mut expected = vec![P::Data; 17];
    expected.extend([P::Specification, P::Specification, P::Addressing, P::Data]);
    assert_eq!(exceptions, expected);
    // The register after each: in the BC mode the source's code; with
    // the control bit zero what it was; then the source, the flags
    // ORed in, and with a signal its code.
    let stored: Vec<u32> = (0..23)
        .map(|k| mem.read_u32(0x900 + 4 * k).unwrap())
        .collect();
    assert_eq!(
        stored,
        [
            0x8080_5501,
            0x8080_5501,
            0xF8F8_5503,
            0x00F8_AA01,
            0x00F8_0002,
            0x8080_0000,
            0x8080_8302,
            0x4040_4302,
            0x2020_2302,
            0x1010_1302,
            0x0808_0B02,
            0x8080_8300,
            0x4040_4300,
            0x2020_2300,
            0x1010_1300,
            0x0808_0B00,
            0x38F8_2B00,
            0x3030_2300,
            0x1818_1300,
            0x0080_0000,
            0x0080_0000,
            0x0080_0000,
            0x4040_4300,
        ]
    );
    // The last signal's code, and at 140-143 the length of EXECUTE and
    // the interruption's code.
    assert_eq!(mem.read_u32(144).unwrap(), 0x43);
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0007);
}

#[test]
fn message_security_assist_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&message_security_assist());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Specification); 14];
    expected.extend([
        &Step::ProgramInterruption(P::Protection),
        &Step::ProgramInterruption(P::Protection),
        &Step::ProgramInterruption(P::Addressing),
    ]);
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 189);
    // KMC deciphered what it enciphered; the chaining value of the
    // second KMC loop is its last block.
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    assert_eq!(text(0x3400, 24), b"Now is the time for all ");
    // KMC's TDEA-192 over KM's: the oracle's first block.
    assert_eq!(text(0x3300, 8), 0x3841_3D4B_A232_5CF1u64.to_be_bytes());
    assert_eq!(text(0x960, 8), text(0x2_4008, 8));
    // SHA-1 of "abc".
    assert_eq!(text(0x8E0, 4), [0xA9, 0x99, 0x3E, 0x36]);
    // KM stopped at the protected block after two of 2K; KMAC's second
    // operand ended after 256 bytes.
    assert_eq!(cpu.gpr[2], 0x3_1000);
    assert_ne!(text(0x3_0FF8, 8), [0; 8]);
    assert_eq!(text(0x3_1000, 8), [0; 8]);
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x10_0000, 0x100));
}

#[test]
fn msa_extension_1_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&msa_extension_1());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Specification); 4];
    expected.push(&Step::ProgramInterruption(P::Protection));
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 132);
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // KMC-AES-128 deciphered SP 800-38A's ciphertext; SHA-256 of "abc";
    // the generator's first block.
    assert_eq!(text(0x3200, 4), [0x6B, 0xC1, 0xBE, 0xE2]);
    assert_eq!(text(0x8D0, 4), [0xBA, 0x78, 0x16, 0xBF]);
    assert_eq!(text(0x3100, 4), [0xF0, 0xD7, 0xA9, 0x67]);
    // KM-AES-128 stopped at the protected block: 255 blocks of 16 bytes.
    assert_eq!(cpu.gpr[2], 0x3_0FF8);
    assert_eq!(text(0x3_0FF8, 8), [0; 8]);
}

#[test]
fn msa_extension_2_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&msa_extension_2());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Specification); 4];
    expected.extend([&Step::ProgramInterruption(P::Protection); 2]);
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 146);
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // SHA-512 of "abc"; KMC-AES-256 deciphered SP 800-38A's text.
    assert_eq!(text(0x4C0, 4), [0xDD, 0xAF, 0x35, 0xA1]);
    assert_eq!(text(0x3100, 4), [0x6B, 0xC1, 0xBE, 0xE2]);
    // KIMD-SHA-512 stopped at the protected block: 31 blocks of 128.
    assert_eq!(cpu.gpr[4], 0x3_0FC0);
}

#[test]
fn msa_extension_3_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&msa_extension_3());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Protection)];
    expected.extend([&Step::ProgramInterruption(P::Specification); 3]);
    expected.push(&Step::ProgramInterruption(P::Protection));
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 138);
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // KMC-Encrypted-AES-256's first block of SP 800-38A's F.2.5 over the
    // third of KMC-Encrypted-DEA's of FIPS 81; nothing stored by the
    // protected PCKMO.
    assert_eq!(text(0x3200, 4), [0xF5, 0x8C, 0x4C, 0x04]);
    assert_eq!(text(0x3210, 8), 0x6837_8849_9A7C_05F6u64.to_be_bytes());
    assert_eq!(text(0x3_07F8, 8), 0x0123_4567_89AB_CDEFu64.to_be_bytes());
}

#[test]
fn msa_extension_4_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&msa_extension_4());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Specification); 8];
    expected.extend([&Step::ProgramInterruption(P::Protection); 2]);
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 277);
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    let hex = |s: &str| -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    };
    // The queries of KM, KIMD and PCC.
    assert_eq!(text(0x3010, 8), hex("F0703838 00002828"));
    assert_eq!(text(0x3030, 12), hex("F0000000 00000000 40000000"));
    assert_eq!(text(0x3080, 8), hex("F0703838 00002828"));
    // The known answers: KMF CFB128 and CFB8, KMO, KMCTR, KM-XTS.
    let c1 = "3B3FD92EB72DAD20333449F8E83CFB4A";
    assert_eq!(
        text(0x30A0, 32),
        hex(&format!("{c1} C8A64537A0B3A93FCDE3CDAD9F1CE58B"))
    );
    assert_eq!(
        text(0x30C0, 18),
        hex("3B79424C9C0DD436BACE9E0ED4586A4F32B9")
    );
    assert_eq!(
        text(0x3120, 32),
        hex(&format!("{c1} 7789508D16918F03F53C52DAC54ED825"))
    );
    assert_eq!(
        text(0x3160, 32),
        hex("874D6191B620E3261BEF6864990DB6CE 9806F66B7970FDFF8617187BB9FFFDFF")
    );
    let v1 = "917CF69EBD68B2EC9B9FE9A3EADDA692 CD43D2F59598ED858C02C2652FBF922E";
    assert_eq!(text(0x31A0, 32), hex(v1));
    assert_eq!(text(0x31C0, 32), [0; 32]);
    // GHASH, KMAC-AES-128, PCC's CMAC and XTS parameter.
    assert_eq!(text(0x530, 16), hex("F38CBB1AD69223DCC3457AE5B6B0F885"));
    assert_eq!(text(0x550, 16), hex("69C4E0D86A7B0430D8CDB78070B4C55A"));
    assert_eq!(text(0x5B8, 16), hex("BB1D6929E95937287FA37D129B756746"));
    assert_eq!(text(0x5F0, 16), hex("070A16B46B4D4144F79BDD9DD04A287C"));
    assert_eq!(text(0x620, 8), hex("EB28D4AE112D5A24"));
    assert_eq!(text(0x648, 16), [0x77; 16]);
    assert_eq!(text(0x698, 16), 128u128.to_be_bytes());
    assert_eq!(text(0x6A8, 16), hex("66E94BD4EF8A2C3B884CFA59CA342B2E"));
    assert_eq!(text(0x6F8, 16), hex("98A52F51BF2BB2EC2032E96729D3ACB8"));
    assert_eq!(text(0x748, 16), [0x55; 16]);
    // With the encrypted keys: the clear keys' answers.
    assert_eq!(text(0x3220, 16), hex(c1));
    assert_eq!(text(0x870, 16), hex("BB1D6929E95937287FA37D129B756746"));
    assert_eq!(text(0x3240, 32), hex(v1));
    assert_eq!(text(0x3_1000, 16), [0; 16]);
}

#[test]
fn msa_extensions_5_and_7_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&msa_extensions_5_and_7());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    let mut expected = vec![&Step::ProgramInterruption(P::Specification); 2];
    expected.push(&Step::ProgramInterruption(P::Protection));
    assert_eq!(exceptions, expected);
    assert_eq!(steps.len(), 78);
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // The query, the ratio; the block's counter and stream bytes: seeded,
    // four generates (the counter 5 before the reseed's 1), the reseed,
    // two generates: the counter 3, the stream bytes 164 + 200 + 32K.
    assert_eq!(text(0x800, 16)[..4], [0x90, 0, 0, 0]);
    assert_eq!(text(0x810, 8), [0, 0, 0, 0xC0, 0, 0, 0, 0x20]);
    assert_eq!(text(0x404, 4), 3u32.to_be_bytes());
    assert_eq!(text(0x408, 8), (164u64 + 200 + 0x8000).to_be_bytes());
    assert_eq!((text(0x410, 1)[0], text(0x480, 1)[0]), (0, 0));
}

#[test]
fn compression_call_compression_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&compression_call_compression());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(steps.len(), 62);
    assert!(steps.iter().all(|s| *s == Step::Executed), "{steps:?}");
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // The probe's results: ABCDEABCX as 257, 256, C, X; one symbol (257)
    // in the two bytes; 16K symbols of Z.
    assert_eq!(text(0x4000, 4), [0x80, 0xC0, 0x08, 0x65]);
    assert_eq!(text(0x4100, 2), [0x80, 0x80]);
    assert_eq!(text(0x3_0000, 3), [0x2D, 0x16, 0x8B]);
    // With symbol translation ABCDE and ABC as 511 less 257 and 256; with
    // format-1 descriptors f, g, l, q, r and s (s not examined), the
    // second descriptor's t and u, a and h.
    assert_eq!(text(0x4300, 2), [0x7F, 0x3F]);
    assert_eq!(
        text(0x4340, 14),
        [
            0x8A, 0x45, 0x63, 0x51, 0xF9, 0x04, 0x84, 0xB4, 0x5A, 0x91, 0xC9, 0x21, 0xD1, 0x60
        ]
    );
    assert_eq!(cpu.gpr[3], 0x40 - 13);
}

#[test]
fn compression_call_expansion_on_ferrite() {
    use ProgramException as P;
    let (cpu, mem, steps) = ferrite_run(&compression_call_expansion());
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(steps.len(), 75);
    let exceptions: Vec<&Step> = steps
        .iter()
        .filter(|s| !matches!(s, Step::Executed))
        .collect();
    assert_eq!(
        exceptions,
        [
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Specification),
            &Step::ProgramInterruption(P::Data),
        ]
    );
    let text = |a: u64, n: usize| {
        let mut b = vec![0u8; n];
        mem.read(a, &mut b).unwrap();
        b
    };
    // HELLO, then AB, ABCDE, ABCDEZ and A; programming note 5's 14.
    assert_eq!(text(0x4000, 17), b"HELLOABABCDEABCDE");
    assert_eq!(text(0x4011, 15), b"ZAABCDEFGHIJKLM");
    assert_eq!(text(0x3_0000, 7), b"1234567");
    assert_eq!(text(0x5_1100, 5), b"HELLO");
    assert_eq!(text(0x4300, 3), b"AAB");
    assert_eq!(
        (text(0x4100, 5), text(0x4200, 5)),
        (b"HELLO".to_vec(), b"HELLO".to_vec())
    );
    assert_eq!(text(0x4400, 0x41), [&[0u8; 0x40][..], &[0]].concat());
}

#[test]
fn beyond_s370_not_installed_on_ferrite() {
    let (cpu, _, steps) = ferrite_run(&beyond_s370_not_installed());
    let operation = Step::ProgramInterruption(ProgramException::Operation);
    assert_eq!(steps.iter().filter(|s| **s == operation).count(), 62);
    assert_eq!(cpu.gpr[1], 5);
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
}

// ---------------------------------------------------------------------
// Ferrite-only checks of the exception programs
// ---------------------------------------------------------------------

fn old_psw(mem: &MainStorage) -> Psw {
    Psw::from_bytes(mem.read_u64(0x28).unwrap().to_be_bytes())
}

#[test]
fn fetch_exceptions_on_ferrite() {
    let (cpu, mem, steps) = ferrite_run(&fetch_exceptions());
    assert_eq!(
        steps[2],
        Step::FetchException(ProgramException::Specification)
    );
    assert_eq!(
        steps.last(),
        Some(&Step::FetchException(ProgramException::Addressing))
    );
    // First old PSW (saved by the handler): code 6, ILC 1, address + 2.
    let first = Psw::from_bytes(mem.read_u64(0xF80).unwrap().to_be_bytes());
    assert_eq!(first.interruption_code, 6);
    assert_eq!(first.ilc, 1);
    assert_eq!(first.address, 0x0003);
    // Second: code 5, ILC 1, address + 2.
    let second = old_psw(&mem);
    assert_eq!(second.interruption_code, 5);
    assert_eq!(second.ilc, 1);
    assert_eq!(second.address, 0x20_0002);
    assert!(cpu.psw.wait);
}

#[test]
fn ec_mode_on_ferrite() {
    let (_, mem, _) = ferrite_run(&ec_mode());
    let old = old_psw(&mem);
    assert!(old.ec);
    assert_eq!(old.cc, 1);
    assert_eq!(old.address, 0x2008);
    // Locations 140-143: zero, ILC 2 in bits 5-6, code 6.
    assert_eq!(mem.read_u32(140).unwrap(), 0x0004_0006);
}

#[test]
fn early_psw_exception_on_ferrite() {
    let (_, mem, _) = ferrite_run(&early_psw_exception());
    // The invalid PSW is stored unchanged, with ILC 0.
    assert_eq!(
        mem.read_u64(0x28).unwrap().to_be_bytes(),
        [0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0x20, 0x00]
    );
    assert_eq!(mem.read_u32(140).unwrap(), 0x0000_0006);
}

#[test]
fn protection_on_ferrite() {
    for program in [low_address_protection(), key_protection()] {
        let (_, mem, steps) = ferrite_run(&program);
        assert_eq!(
            steps.last(),
            Some(&Step::ProgramInterruption(ProgramException::Protection)),
            "{}",
            program.name
        );
        let old = old_psw(&mem);
        assert_eq!(old.interruption_code, 4, "{}", program.name);
        assert_eq!(old.ilc, 2, "{}", program.name);
        assert_eq!(old.address, 0x100C, "{}", program.name);
    }
    // The protected locations are unchanged.
    let (_, mem, _) = ferrite_run(&low_address_protection());
    assert_eq!(mem.read_u32(0x100).unwrap(), 0);
    assert_eq!(mem.read_u32(0x200).unwrap(), 0x123);
}

#[test]
fn operation_and_privileged_operation_on_ferrite() {
    for (program, code) in [(operation_exception(), 1), (privileged_operation(), 2)] {
        let (_, mem, _) = ferrite_run(&program);
        let old = old_psw(&mem);
        assert_eq!(old.interruption_code, code, "{}", program.name);
        assert_eq!(old.ilc, 1, "{}", program.name);
        assert_eq!(old.address, 0x1006, "{}", program.name);
    }
}
