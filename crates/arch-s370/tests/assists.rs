//! The assists for MVS.
//!
//! ADD FRR (GA22-7079-1, p. 9) on an FRR stack laid out as MVS/SP has it:
//! the header at the address in location X'380' with the empty mark at
//! +0, the last entry at +4, the entry length at +8 and the current entry
//! at +12; 16 entries of 32 bytes from +X'100'; the extensions of 8 bytes
//! from +X'80', whose offset less 8 is in location X'BA8'.
//!
//! The six TRACE instructions (pp. 5-7) on a trace table whose header is
//! at the address in location X'54', with MVS/SP's fields (PSATOLD at
//! X'21C', PSACSID at X'414', the SRB's SRBPASID and SRBPTCB at +X'0E' and
//! +X'10', the RB's RBINLNTH and RBINTCOD at -3 and -2).

use std::sync::Arc;
use std::thread;

use ferrite_arch_s370::{
    Configuration, Cpu, Psw, Reset, RunState, S370_FACILITIES, S370_STANDARD_FACILITIES, Step,
    TodState,
};
use ferrite_mem::{MainStorage, StorageKey};

/// The stack, as MVS/SP's normal stack at PSA X'C00'.
const STACK: u32 = 0xC00;
const EMPTY: u32 = STACK + 0xE0;
const LAST: u32 = STACK + 0x2E0;
const FRR: u32 = 0x0012_3456;
const CR3: u32 = 0x1234_0005;
const CR4: u32 = 0x5678_0006;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// ADD FRR 1,2 at X'1000' with the stack's current entry `current`; the
/// entries and extensions hold X'EE' before; the program new PSW is a
/// disabled wait at X'2000'. `setup` changes the CPU or storage first.
fn add_frr(current: u32, r1: u32, setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &[0xB2, 0x42, 0x00, 0x12]).unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x380, &STACK.to_be_bytes()).unwrap();
    mem.write(0xBA8, &0x78u32.to_be_bytes()).unwrap();
    mem.write(u64::from(STACK) + 0x80, &[0xEE; 0x280]).unwrap();
    let header: Vec<u8> = [EMPTY, LAST, 32, current]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    mem.write(u64::from(STACK), &header).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.facilities.insert(facility("mvs-assists-3033x"));
    cpu.state = RunState::Operating;
    // EC mode, supervisor state, key 0, DAT off, at X'1000'.
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.psw.cc = 2;
    cpu.gpr[1] = r1;
    cpu.gpr[2] = FRR;
    cpu.cr[3] = CR3;
    cpu.cr[4] = CR4;
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        _ => (cpu, mem),
    }
}

fn read(mem: &MainStorage, addr: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(addr), &mut b).unwrap();
    b
}

fn word(mem: &MainStorage, addr: u32) -> u32 {
    mem.read_u32(u64::from(addr)).unwrap()
}

#[test]
fn adds_an_entry_on_top_of_the_stack() {
    let (cpu, mem) = add_frr(EMPTY, 0x08, |_, _| {});
    let entry = EMPTY + 32;
    // The FRR address with FRRSXFLG; byte 4 (RTM's) as it was; R1 bits
    // 8-31 in bytes 5-7; the work area cleared.
    assert_eq!(
        read(&mem, entry, 32),
        [
            [0x00, 0x12, 0x34, 0x57, 0xEE, 0x00, 0x00, 0x08].as_slice(),
            &[0; 24]
        ]
        .concat()
    );
    // The next entry is not touched.
    assert_eq!(read(&mem, entry + 32, 32), [0xEE; 32]);
    // CR3 and CR4 in the first extension, at the stack + X'78' + 32/4.
    assert_eq!(word(&mem, STACK + 0x80), CR3);
    assert_eq!(word(&mem, STACK + 0x84), CR4);
    assert_eq!(read(&mem, STACK + 0x88, 8), [0xEE; 8]);
    // The header points to the new entry; R1 to its work area.
    assert_eq!(word(&mem, STACK + 12), entry);
    assert_eq!(
        [
            word(&mem, STACK),
            word(&mem, STACK + 4),
            word(&mem, STACK + 8)
        ],
        [EMPTY, LAST, 32]
    );
    assert_eq!(cpu.gpr[1], entry + 8);
    assert_eq!(cpu.gpr[2], FRR);
    // The condition code is unchanged; the next instruction follows.
    assert_eq!((cpu.psw.cc, cpu.psw.address), (2, 0x1004));
}

#[test]
fn a_second_entry_goes_above_the_first() {
    let (cpu, mem) = add_frr(EMPTY + 32, 0x0B, |_, _| {});
    let entry = EMPTY + 64;
    assert_eq!(word(&mem, entry), FRR | 1);
    assert_eq!(read(&mem, entry + 5, 3), [0x00, 0x00, 0x0B]);
    assert_eq!(word(&mem, STACK + 0x88), CR3);
    assert_eq!(word(&mem, STACK + 0x8C), CR4);
    assert_eq!(read(&mem, STACK + 0x80, 8), [0xEE; 8]);
    assert_eq!((word(&mem, STACK + 12), cpu.gpr[1]), (entry, entry + 8));
}

#[test]
fn the_s_bit_and_the_three_bytes_of_r1() {
    // PSW bit 16 one: X'40' in byte 7 with R1 bits 24-31.
    let (_, mem) = add_frr(EMPTY, 0xFFAB_CD08, |cpu, _| cpu.psw.space_control = true);
    assert_eq!(read(&mem, EMPTY + 32 + 4, 4), [0xEE, 0xAB, 0xCD, 0x48]);
    // R1 bits 24-31 zero: no extension, but FRRSXFLG all the same.
    let (cpu, mem) = add_frr(EMPTY, 0x0000_0100, |_, _| {});
    assert_eq!(
        read(&mem, EMPTY + 32, 8),
        [0x00, 0x12, 0x34, 0x57, 0xEE, 0x00, 0x01, 0x00]
    );
    assert_eq!(read(&mem, STACK + 0x80, 8), [0xEE; 8]);
    assert_eq!(cpu.gpr[1], EMPTY + 32 + 8);
}

#[test]
fn the_extension_is_found_by_location_x_ba8() {
    let (_, mem) = add_frr(EMPTY, 0x08, |_, mem| {
        mem.write(0xBA8, &0x80u32.to_be_bytes()).unwrap();
    });
    assert_eq!(read(&mem, STACK + 0x80, 8), [0xEE; 8]);
    assert_eq!(word(&mem, STACK + 0x88), CR3);
    assert_eq!(word(&mem, STACK + 0x8C), CR4);
}

#[test]
fn a_full_stack_goes_to_x_3f4_and_changes_nothing() {
    let (cpu, mem) = add_frr(LAST, 0x08, |_, _| {});
    assert_eq!(cpu.psw.address, 0x3F4);
    assert_eq!((cpu.gpr[1], cpu.psw.cc), (0x08, 2));
    assert_eq!(word(&mem, STACK + 12), LAST);
    assert_eq!(read(&mem, STACK + 0x80, 0x280), vec![0xEE; 0x280]);
    // No program interruption.
    assert_eq!(mem.read_u16(142).unwrap(), 0);
}

#[test]
fn an_access_exception_stores_nothing() {
    // The header outside storage.
    let (cpu, mem) = add_frr(EMPTY, 0x08, |_, mem| {
        mem.write(0x380, &0x0002_0000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!(cpu.gpr[1], 0x08);
    // The new entry outside storage: the header keeps its current entry.
    let (cpu, mem) = add_frr(0x0000_FFE0, 0x08, |_, mem| {
        mem.write(u64::from(STACK) + 4, &0x0002_0000u32.to_be_bytes())
            .unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!(word(&mem, STACK + 12), 0xFFE0);
    assert_eq!(read(&mem, STACK + 0x80, 8), [0xEE; 8]);
    assert_eq!(cpu.gpr[1], 0x08);
    // Old PSW: the instruction suppressed, the address of the next one.
    assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1004);
    // The entry in storage, its extension not: the entry is not stored
    // either, since every store is checked before the first.
    let (cpu, mem) = add_frr(EMPTY, 0x08, |_, mem| {
        mem.write(0xBA8, &0x0002_0000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!(read(&mem, EMPTY + 32, 32), [0xEE; 32]);
    assert_eq!(word(&mem, STACK + 12), EMPTY);
    assert_eq!(cpu.gpr[1], 0x08);
}

#[test]
fn add_frr_is_privileged_and_needs_its_facility() {
    let (_, mem) = add_frr(EMPTY, 0x08, |cpu, _| cpu.psw.problem = true);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0002);
    assert_eq!(word(&mem, STACK + 12), EMPTY);
    let (_, mem) = add_frr(EMPTY, 0x08, |cpu, _| {
        cpu.facilities.remove(facility("mvs-assists-3033x"));
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0001);
    assert_eq!(word(&mem, STACK + 12), EMPTY);
}

/// The trace table: the header at X'5000', its first entry X'5100', its
/// end X'5160'; the entries hold X'EE' before.
const HEADER: u32 = 0x5000;
const TABLE: u32 = 0x5100;
const TABLE_END: u32 = 0x5160;
/// The PSW traced: the S bit, cc 2 and program mask 6 in byte 2.
const TRACED: [u8; 8] = [0x07, 0x0D, 0xA6, 0x00, 0x00, 0x12, 0x34, 0x56];
/// Bytes 3-6 of the TOD clock, X'0011223344556677'.
const CLOCK: [u8; 4] = [0x33, 0x44, 0x55, 0x66];

/// TRACE `op` X'024'(7),`op2` at X'1000' on CPU 1 of two, with the
/// table's current entry `current`; the ASCB at X'3000' (ASCBASID X'0012'
/// at +X'24'), PSATOLD X'00777770', the PSW traced at the address `at` of
/// the second operand; GR0 X'6000', GR1 X'11111111', GR15 X'F15F15F1';
/// the program new PSW is a disabled wait at X'2000'. `setup` changes the
/// CPU or storage first.
fn trace(
    op: u8,
    op2: [u8; 2],
    at: u32,
    current: u32,
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &[0xE5, op, 0x70, 0x24, op2[0], op2[1]])
        .unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x54, &HEADER.to_be_bytes()).unwrap();
    let header: Vec<u8> = [current, TABLE, TABLE_END]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    mem.write(u64::from(HEADER), &header).unwrap();
    mem.write(u64::from(TABLE), &[0xEE; 0x80]).unwrap();
    mem.write(0x3024, &[0x00, 0x12]).unwrap();
    mem.write(0x21C, &0x0077_7770u32.to_be_bytes()).unwrap();
    mem.write(u64::from(at), &TRACED).unwrap();
    let mut facilities = S370_STANDARD_FACILITIES;
    facilities.insert(facility("mvs-assists"));
    let mut cpu = Configuration::with_facilities(2, facilities).cpu(1);
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    // EC mode, supervisor state, key 0, DAT off, at X'1000', cc 3.
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[0] = 0x0000_6000;
    cpu.gpr[1] = 0x1111_1111;
    cpu.gpr[7] = 0x3000;
    cpu.gpr[15] = 0xF15F_15F1;
    cpu.tod.value = 0x0011_2233_4455_6677;
    cpu.tod.state = TodState::Set;
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        _ => (cpu, mem),
    }
}

/// The entry made at `at`, the header's current entry, and that the
/// entries around it are untouched.
fn entry(mem: &MainStorage, at: u32) -> Vec<u8> {
    assert_eq!(word(mem, HEADER), at);
    for other in (TABLE..TABLE_END + 32).step_by(32).filter(|&a| a != at) {
        assert_eq!(read(mem, other, 32), [0xEE; 32], "entry at {other:X}");
    }
    read(mem, at, 32)
}

#[test]
fn trace_program_interruption() {
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |_, mem| {
        // ILC 3, code X'0011', the translation-exception address.
        mem.write(0x8C, &[0x00, 0x06, 0x00, 0x11]).unwrap();
        mem.write(0x90, &0x00AB_C000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x30, 0x11, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0xF1, 0x5F, 0x15, 0xF1, 0x00, 0xAB, 0xC0, 0x00],
            &[0x11, 0x11, 0x11, 0x11, 0xE6, 0x01, 0x00, 0x12],
            &[0x00, 0x77, 0x77, 0x70],
            &CLOCK,
        ]
        .concat()
    );
    assert_eq!((cpu.psw.cc, cpu.psw.address), (0, 0x1006));
}

#[test]
fn trace_svc_interruption() {
    let (_, mem) = trace(0x08, [0x00, 0x20], 0x20, TABLE, |_, mem| {
        // ILC 2, SVC 13.
        mem.write(0x88, &[0x00, 0x04, 0x00, 0x0D]).unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x20, 0x0D, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0xF1, 0x5F, 0x15, 0xF1, 0x00, 0x00, 0x60, 0x00],
            &[0x11, 0x11, 0x11, 0x11, 0xA6, 0x01, 0x00, 0x12],
            &[0x00, 0x77, 0x77, 0x70],
            &CLOCK,
        ]
        .concat()
    );
}

#[test]
fn trace_initial_srb_dispatch() {
    // The SRB at GR0 X'6000': SRBPASID X'0034', SRBPTCB X'00888880'.
    let (_, mem) = trace(0x0A, [0x04, 0x20], 0x420, TABLE, |_, mem| {
        mem.write(0x600E, &[0x00, 0x34, 0x00, 0x88, 0x88, 0x80])
            .unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x40, 0x00, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0x00, 0x00, 0x00, 0x34, 0x00, 0x00, 0x60, 0x00],
            &[0x11, 0x11, 0x11, 0x11, 0x00, 0x01, 0x00, 0x12],
            &[0x00, 0x88, 0x88, 0x80],
            &CLOCK,
        ]
        .concat()
    );
}

#[test]
fn trace_io_interruption() {
    // Device X'123'; a CSW; PSACSID X'0005': channel set 5 on CPU 1.
    let (_, mem) = trace(0x0B, [0x00, 0x38], 0x38, TABLE, |_, mem| {
        mem.write(0xBA, &[0x01, 0x23]).unwrap();
        mem.write(0x40, &[0x00, 0x00, 0x30, 0x08, 0x0C, 0x00, 0x00, 0x00])
            .unwrap();
        mem.write(0x414, &[0x00, 0x05]).unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x51, 0x23, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0x00, 0x00, 0x30, 0x08, 0x0C, 0x00, 0x00, 0x00],
            &[0x00, 0x00, 0x00, 0x00, 0xA6, 0x51, 0x00, 0x12],
            &[0x00, 0x77, 0x77, 0x70],
            &CLOCK,
        ]
        .concat()
    );
}

#[test]
fn trace_task_dispatch() {
    // The RB at GR3 X'6100': RBINLNTH ILC 2 at RB-3, SVC 13 at RB-1.
    let (_, mem) = trace(0x0C, [0x04, 0x68], 0x468, TABLE, |cpu, mem| {
        cpu.gpr[3] = 0x6100;
        mem.write(0x60FD, &[0x04, 0x00, 0x0D]).unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x70, 0x0D, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0xF1, 0x5F, 0x15, 0xF1, 0x00, 0x00, 0x60, 0x00],
            &[0x11, 0x11, 0x11, 0x11, 0xA6, 0x01, 0x00, 0x12],
            &[0x00, 0x77, 0x77, 0x70],
            &CLOCK,
        ]
        .concat()
    );
}

#[test]
fn trace_svc_return() {
    // The RB's old PSW X'010'(5) with GR5 X'6200'; ILC 1 at RB-3 (op2 - 19),
    // SVC 14 at RB-1 (op2 - 17).
    let (_, mem) = trace(0x0D, [0x50, 0x10], 0x6210, TABLE, |cpu, mem| {
        cpu.gpr[5] = 0x6200;
        mem.write(0x61FD, &[0x02, 0x00, 0x0E]).unwrap();
    });
    assert_eq!(
        entry(&mem, TABLE + 32),
        [
            [0x07, 0x0D, 0x80, 0x0E, 0x00, 0x12, 0x34, 0x56].as_slice(),
            &[0xF1, 0x5F, 0x15, 0xF1, 0x00, 0x00, 0x60, 0x00],
            &[0x11, 0x11, 0x11, 0x11, 0x66, 0x01, 0x00, 0x12],
            &[0x00, 0x77, 0x77, 0x70],
            &CLOCK,
        ]
        .concat()
    );
}

#[test]
fn the_table_wraps_with_cc_1() {
    // The next entry would be the end: the first entry, cc 1.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE + 0x40, |_, _| {});
    assert_eq!(entry(&mem, TABLE)[2], 0x30);
    assert_eq!(cpu.psw.cc, 1);
    // Below the end: the next entry, cc 0; bits 0-7 of location X'54' (bit
    // 0 is DAS tracing's switch) do not matter.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE + 0x20, |_, mem| {
        mem.write(0x54, &(0xFF00_0000 | HEADER).to_be_bytes())
            .unwrap();
    });
    assert_eq!(entry(&mem, TABLE + 0x40)[2], 0x30);
    assert_eq!(cpu.psw.cc, 0);
}

/// The program-interruption code, the instruction address of the program
/// old PSW, the cc and the header's current entry after a TRACE that ends
/// with an interruption; nothing is stored in the table.
fn interrupted(cpu: &Cpu, mem: &MainStorage) -> (u16, u32, u8, u32) {
    assert_eq!(cpu.psw.address, 0x2000, "the program new PSW");
    for at in (TABLE..TABLE_END + 32).step_by(32) {
        assert_eq!(read(mem, at, 32), [0xEE; 32], "entry at {at:X}");
    }
    (
        mem.read_u16(142).unwrap(),
        mem.read_u32(44).unwrap() & 0x00FF_FFFF,
        (mem.read_u8(42).unwrap() >> 4) & 3,
        word(mem, HEADER),
    )
}

#[test]
fn specification_exceptions() {
    // The header not on a doubleword boundary.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |_, mem| {
        mem.write(0x54, &(HEADER + 4).to_be_bytes()).unwrap();
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0006, 0x1006, 3, TABLE));
    // The new entry not on a 32-byte boundary.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE + 8, |_, _| {});
    assert_eq!(interrupted(&cpu, &mem), (0x0006, 0x1006, 3, TABLE + 8));
}

#[test]
fn an_access_exception_changes_nothing() {
    // The second operand outside storage.
    let (cpu, mem) = trace(0x09, [0x80, 0x28], 0x28, TABLE, |cpu, _| {
        cpu.gpr[8] = 0x0001_0000;
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0005, 0x1006, 3, TABLE));
    // The new entry outside storage: the header keeps its current entry.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, 0xFFE0, |_, mem| {
        mem.write(u64::from(HEADER) + 8, &0x0002_0000u32.to_be_bytes())
            .unwrap();
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0005, 0x1006, 3, 0xFFE0));
}

#[test]
fn trace_is_privileged_and_needs_its_facility() {
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |cpu, _| {
        cpu.psw.problem = true;
    });
    assert_eq!(interrupted(&cpu, &mem).0, 0x0002);
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |cpu, _| {
        cpu.facilities.remove(facility("mvs-assists"));
    });
    assert_eq!(interrupted(&cpu, &mem).0, 0x0001);
}

/// Runs a CPU of a two-CPU test until its disabled wait, failing after far
/// more instructions than its program takes, even while the other CPU
/// holds a lock it waits for.
fn run_to_wait(cpu: &mut Cpu, mem: &MainStorage, address: u16) {
    let mut executed = 0;
    loop {
        match cpu.run(mem, 100_000) {
            (n, Step::Executed) => executed += n,
            (_, Step::Wait) => break,
            (_, step) => panic!("CPU {address}: {step:?} at {:?}", cpu.psw),
        }
        assert!(executed < 200_000_000, "CPU {address} did not finish");
    }
}

/// The entries each of two CPUs makes, at once.
const TRACES: u32 = 100_000;

#[test]
fn two_cpus_trace_into_one_table_without_losing_an_entry() {
    // The table from X'100000', large enough for all entries: it does not
    // wrap. Each CPU traces with op1 in its own PSA (X'200': its number)
    // and its count in GR1.
    const TABLE: u32 = 0x10_0000;
    let mem = Arc::new(MainStorage::new(8 * 1024 * 1024));
    let program = [
        0x18, 0x13, //                    LR    1,3            the count
        0xE5, 0x09, 0x02, 0x00, 0x02, 0x08, // E509 X'200'(0),X'208'(0)
        0x46, 0x30, 0xB0, 0x00, //        BCT   3,0(,11)
        0x82, 0x00, 0xB0, 0x20, //        LPSW  X'20'(11)      wait
    ];
    mem.write(0x1000, &program).unwrap();
    mem.write(0x1020, &[0x00, 0x02, 0, 0, 0, 0, 0, 0]).unwrap();
    let end = TABLE + (2 * TRACES + 1) * 32;
    let header: Vec<u8> = [TABLE, TABLE, end]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    mem.write(0x3000, &header).unwrap();
    let mut facilities = S370_STANDARD_FACILITIES;
    facilities.insert(facility("mvs-assists"));
    let config = Configuration::with_facilities(2, facilities);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                cpu.prefix = 0x4000 * u32::from(address + 1);
                let psa = u64::from(cpu.prefix);
                mem.write(psa + 0x54, &0x3000u32.to_be_bytes()).unwrap();
                mem.write(psa + 0x200, &(address + 1).to_be_bytes())
                    .unwrap();
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                cpu.state = RunState::Operating;
                cpu.gpr[3] = TRACES;
                cpu.gpr[11] = 0x1000;
                run_to_wait(&mut cpu, &mem, address);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    // Every entry was made once: the current entry is the last, and each
    // CPU's counts are all there.
    assert_eq!(mem.read_u32(0x3000).unwrap(), TABLE + 2 * TRACES * 32);
    let mut seen = [
        vec![false; TRACES as usize + 1],
        vec![false; TRACES as usize + 1],
    ];
    for n in 1..=2 * TRACES {
        let at = u64::from(TABLE + 32 * n);
        let cpu = mem.read_u16(at + 22).unwrap();
        let count = mem.read_u32(at + 16).unwrap() as usize;
        assert!((1..=2).contains(&cpu) && (1..=TRACES as usize).contains(&count));
        assert!(!seen[usize::from(cpu - 1)][count], "entry {n} twice");
        seen[usize::from(cpu - 1)][count] = true;
    }
}

/// The lock instructions' storage: the ASCB at X'3000' (its local lock at
/// +X'80'), PSALCPUA X'40' at X'2F4', the CMS lock at GR11 X'5800', the
/// lock-interface table at X'6800' (its address at X'2FC'), whose routine
/// words are X'7200', X'7300', X'7400' and X'80007500'.
const ASCB: u32 = 0x3000;
const CMS: u32 = 0x5800;

/// E50`op` X'224'(0),X'2F8'(0) at X'1000' with `held` at X'2F8', the
/// local lock's doubleword `local` and the CMS lock's `cms`.
fn lock(
    op: u8,
    held: u32,
    local: [u32; 2],
    cms: [u32; 2],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &[0xE5, op, 0x02, 0x24, 0x02, 0xF8])
        .unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|x| x.to_be_bytes()).collect() };
    mem.write(0x224, &ASCB.to_be_bytes()).unwrap();
    mem.write(0x2F4, &words(&[0x40, held, 0x6800])).unwrap();
    mem.write(0x67F0, &words(&[0x7200, 0x7300, 0x7400, 0x8000_7500]))
        .unwrap();
    mem.write(u64::from(ASCB) + 0x80, &words(&local)).unwrap();
    mem.write(u64::from(CMS), &words(&cms)).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[11] = 0xFF00_0000 | CMS;
    cpu.gpr[12] = 0x1212_1212;
    cpu.gpr[13] = 0x1313_1313;
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        _ => (cpu, mem),
    }
}

/// The highest-lock-held word, the local lock's and the CMS lock's
/// doublewords.
fn locks(mem: &MainStorage) -> (u32, [u32; 2], [u32; 2]) {
    let dw = |a: u32| [word(mem, a), word(mem, a + 4)];
    (word(mem, 0x2F8), dw(ASCB + 0x80), dw(CMS))
}

/// Completed: GR13 zero, GR12 unchanged, the next instruction, cc 2.
fn completed(cpu: &Cpu) {
    assert_eq!((cpu.gpr[12], cpu.gpr[13]), (0x1212_1212, 0));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 2));
}

/// To MVS's routine: GR12 the next instruction, GR13 the routine's word,
/// the instruction address its bits 8-31, cc 2.
fn branched(cpu: &Cpu, routine: u32) {
    assert_eq!((cpu.gpr[12], cpu.gpr[13]), (0x1006, routine));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (routine & 0x00FF_FFFF, 2));
}

#[test]
fn obtain_local_lock() {
    // Free: PSALCPUA into the lock, the local bit on; other bits stay.
    let (cpu, mem) = lock(4, 0xFFFF_FF00, [0, 0], [0, 0], |_, _| {});
    completed(&cpu);
    assert_eq!(locks(&mem), (0xFFFF_FF01, [0x40, 0], [0, 0]));
    // Held, by this CPU or another: the routine, nothing changed; the lock
    // counts as stored into all the same, as on the oracle.
    for holder in [0x40, 0x41] {
        let (cpu, mem) = lock(4, 0, [holder, 0], [0, 0], |_, _| {});
        branched(&cpu, 0x7200);
        assert_eq!(locks(&mem), (0, [holder, 0], [0, 0]));
        assert!(changed(&mem, ASCB + 0x80));
        assert!(!changed(&mem, 0x2F8));
    }
    // PSALCPUA is the word at X'2F4' wherever the second operand is.
    let (cpu, mem) = lock(4, 0, [0, 0], [0, 0], |_, mem| {
        mem.write(0x1000, &[0xE5, 0x04, 0x02, 0x24, 0x03, 0x00])
            .unwrap();
        mem.write(0x2FC, &0x77u32.to_be_bytes()).unwrap();
    });
    completed(&cpu);
    assert_eq!((word(&mem, 0x300), word(&mem, ASCB + 0x80)), (1, 0x40));
}

/// Whether the change bit of the block of `addr` is on.
fn changed(mem: &MainStorage, addr: u32) -> bool {
    mem.key(u64::from(addr)).unwrap().changed()
}

#[test]
fn release_local_lock() {
    let (cpu, mem) = lock(5, 0x0000_0101, [0x40, 0], [0, 0], |_, _| {});
    completed(&cpu);
    assert_eq!(locks(&mem), (0x0000_0100, [0, 0], [0, 0]));
    // Not held, a CMS lock held too, the word after the lock not zero,
    // the lock another CPU's: the routine.
    for (held, local) in [
        (0, [0x40, 0]),
        (3, [0x40, 0]),
        (1, [0x40, 1]),
        (1, [0x41, 0]),
    ] {
        let (cpu, mem) = lock(5, held, local, [0, 0], |_, _| {});
        branched(&cpu, 0x7300);
        assert_eq!(locks(&mem), (held, local, [0, 0]));
    }
}

#[test]
fn obtain_cms_lock() {
    // The local lock held, no CMS lock: the ASCB's address into the CMS
    // lock at GR11 bits 8-31, the CMS bit on.
    let (cpu, mem) = lock(6, 1, [0x40, 0], [0, 0], |_, _| {});
    completed(&cpu);
    assert_eq!(locks(&mem), (3, [0x40, 0], [ASCB, 0]));
    // No local lock, a CMS lock held already, the CMS lock not free:
    // nothing is stored, as on the oracle.
    for (held, cms) in [(0, [0, 0]), (3, [0, 0]), (1, [0x4000, 0])] {
        let (cpu, mem) = lock(6, held, [0x40, 0], cms, |_, _| {});
        branched(&cpu, 0x7400);
        assert_eq!(locks(&mem), (held, [0x40, 0], cms));
        assert!(!changed(&mem, CMS) && !changed(&mem, 0x2F8));
    }
}

#[test]
fn release_cms_lock() {
    // A CMS lock held for this ASCB: released, also without the local bit.
    for (held, after) in [(3, 1), (2, 0)] {
        let (cpu, mem) = lock(7, held, [0x40, 0], [ASCB, 0], |_, _| {});
        completed(&cpu);
        assert_eq!(locks(&mem), (after, [0x40, 0], [0, 0]));
    }
    // No CMS lock held, the lock another ASCB's, the word after it not
    // zero: the routine, whose word has bit 0 on.
    for (held, cms) in [(1, [ASCB, 0]), (3, [ASCB + 8, 0]), (3, [ASCB, 1])] {
        let (cpu, mem) = lock(7, held, [0x40, 0], cms, |_, _| {});
        branched(&cpu, 0x8000_7500);
        assert_eq!(locks(&mem), (held, [0x40, 0], cms));
    }
}

#[test]
fn a_lock_off_its_boundary() {
    // The CMS lock at X'5802': updated all the same.
    let (cpu, mem) = lock(6, 1, [0x40, 0], [0, 0], |cpu, _| cpu.gpr[11] = CMS + 2);
    completed(&cpu);
    assert_eq!(read(&mem, CMS, 8), [0, 0, 0, 0, 0x30, 0, 0, 0]);
    let (cpu, mem) = lock(7, 3, [0x40, 0], [0, 0], |cpu, mem| {
        cpu.gpr[11] = CMS + 2;
        mem.write(u64::from(CMS) + 2, &ASCB.to_be_bytes()).unwrap();
    });
    completed(&cpu);
    assert_eq!((word(&mem, 0x2F8), read(&mem, CMS, 12)), (1, vec![0; 12]));
}

#[test]
fn a_lock_instruction_ends_suppressed() {
    let interrupted = |cpu: &Cpu, mem: &MainStorage| {
        assert_eq!(cpu.psw.address, 0x2000, "the program new PSW");
        assert_eq!((cpu.gpr[12], cpu.gpr[13]), (0x1212_1212, 0x1313_1313));
        (
            mem.read_u16(142).unwrap(),
            mem.read_u32(44).unwrap() & 0x00FF_FFFF,
        )
    };
    // The ASCB's address with a bit of 0-7 on: an addressing exception.
    let (cpu, mem) = lock(4, 0, [0, 0], [0, 0], |_, mem| {
        mem.write(0x224, &(0x0100_0000 | ASCB).to_be_bytes())
            .unwrap();
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0005, 0x1006));
    assert_eq!(locks(&mem), (0, [0, 0], [0, 0]));
    // The CMS lock outside storage: nothing changed.
    let (cpu, mem) = lock(6, 1, [0x40, 0], [0, 0], |cpu, _| cpu.gpr[11] = 0x0001_0000);
    assert_eq!(interrupted(&cpu, &mem), (0x0005, 0x1006));
    assert_eq!(word(&mem, 0x2F8), 1);
    // The second operand protected against the store: the lock is not
    // taken either.
    let (cpu, mem) = lock(4, 0, [0, 0], [0, 0], |cpu, mem| {
        cpu.psw.key = 2;
        mem.set_key(u64::from(ASCB), StorageKey::from_byte(0x20))
            .unwrap();
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0004, 0x1006));
    assert_eq!(locks(&mem), (0, [0, 0], [0, 0]));
    // The table outside storage when the routine is needed.
    let (cpu, mem) = lock(4, 0, [0x41, 0], [0, 0], |_, mem| {
        mem.write(0x2FC, &0x0001_0010u32.to_be_bytes()).unwrap();
    });
    assert_eq!(interrupted(&cpu, &mem), (0x0005, 0x1006));
    // Privileged, and only with the facility.
    let (_, mem) = lock(4, 0, [0, 0], [0, 0], |cpu, _| cpu.psw.problem = true);
    assert_eq!(mem.read_u16(142).unwrap(), 0x0002);
    assert_eq!(locks(&mem), (0, [0, 0], [0, 0]));
    let (_, mem) = lock(4, 0, [0, 0], [0, 0], |cpu, _| {
        cpu.facilities.remove(facility("mvs-assists"));
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0001);
}

/// The times each of two CPUs takes the CMS lock.
const TAKES: u32 = 100_000;

#[test]
fn the_cms_lock_keeps_two_cpus_apart() {
    // Each CPU, with the local lock held in its PSA: OBTAIN CMS LOCK, and
    // while another holds it, again (its routine is the instruction
    // itself); a count raised without interlock; RELEASE CMS LOCK.
    let mem = Arc::new(MainStorage::new(64 * 1024));
    let program = [
        0xE5, 0x06, 0x02, 0x24, 0x02, 0xF8, // OBTAIN CMS LOCK
        0x58, 0x10, 0xA0, 0x00, //             L     1,0(,10)   the count
        0x41, 0x11, 0x00, 0x01, //             LA    1,1(1)
        0x50, 0x10, 0xA0, 0x00, //             ST    1,0(,10)
        0xE5, 0x07, 0x02, 0x24, 0x02, 0xF8, // RELEASE CMS LOCK
        0x46, 0x30, 0x90, 0x00, //             BCT   3,0(,9)
        0x82, 0x00, 0x90, 0x30, //             LPSW  X'30'(9)    wait
    ];
    mem.write(0x1000, &program).unwrap();
    mem.write(0x1030, &[0x00, 0x02, 0, 0, 0, 0, 0, 0]).unwrap();
    // The table's routines: OBTAIN again; a failed release stops the CPU
    // at X'EEEE'.
    let routines: Vec<u8> = [0, 0, 0x1000u32, 0xEEEE]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    mem.write(0x27F0, &routines).unwrap();
    mem.write(0xEEEE, &[0x82, 0x00, 0x90, 0x30]).unwrap();
    let mut facilities = S370_STANDARD_FACILITIES;
    facilities.insert(facility("mvs-assists"));
    let config = Configuration::with_facilities(2, facilities);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                cpu.prefix = 0x4000 * u32::from(address + 1);
                let psa = u64::from(cpu.prefix);
                // Its own ASCB address; the local lock held; the table.
                mem.write(psa + 0x224, &(0x100 * u32::from(address + 1)).to_be_bytes())
                    .unwrap();
                mem.write(psa + 0x2F8, &[0, 0, 0, 1, 0, 0, 0x28, 0x00])
                    .unwrap();
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                cpu.state = RunState::Operating;
                cpu.gpr[3] = TAKES;
                cpu.gpr[9] = 0x1000;
                cpu.gpr[10] = 0x3000;
                cpu.gpr[11] = 0x3800;
                run_to_wait(&mut cpu, &mem, address);
                assert_eq!(cpu.gpr[3], 0, "CPU {address} stopped early");
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(mem.read_u32(0x3000).unwrap(), 2 * TAKES);
    assert_eq!(mem.read_u64(0x3800).unwrap(), 0);
}

/// E50`op` X'070'(6),X'0A4'(0) at X'1000' with the MAPL's address
/// X'FF006000' at X'A4' and MPLPFAL X'C1007000' at the MAPL + X'34'.
fn simplified(op: u8, setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &[0xE5, op, 0x60, 0x70, 0x00, 0xA4])
        .unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0xA4, &0xFF00_6000u32.to_be_bytes()).unwrap();
    mem.write(0x6034, &0xC100_7000u32.to_be_bytes()).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x10, 0, 0, 0, 0x10, 0x00]);
    for r in 0..16 {
        cpu.gpr[r] = 0x0101_0101 * r as u32;
    }
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        _ => (cpu, mem),
    }
}

#[test]
fn fix_page_gives_up_to_mplpfal() {
    // FIX PAGE in its complete form (GA22-7079-1, p. 6): with the MAPL's
    // other fields zero, the page at GR1 is a common one, and its PFTE,
    // the first 16 bytes of storage, has a fix count of zero and is not
    // preferred, so it branches to MVS's routine at MPLPFAL: GR14 the next
    // instruction, GR15 the routine's word; nothing else changes. The
    // cases in which it assists are tested in
    // `crates/arch-s370/src/assist_check.rs`.
    let (cpu, mem) = simplified(2, |_, _| {});
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x1006, 0xC100_7000));
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x7000, 1));
    for r in 0..14 {
        assert_eq!(cpu.gpr[r], 0x0101_0101 * r as u32, "GR{r}");
    }
    assert!(mem.changed_pages().is_empty());
    // The MAPL outside storage: an addressing exception, the instruction
    // suppressed, GR14 and GR15 unchanged.
    let (cpu, mem) = simplified(2, |_, mem| {
        mem.write(0xA4, &0x0001_0000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x0E0E_0E0E, 0x0F0F_0F0F));
    assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1006);
    // The page-frame table beyond storage (MPLPFTP at the MAPL + X'24'):
    // the PFTE is read as an operand, an addressing exception, nothing
    // changed.
    let (cpu, mem) = simplified(2, |_, mem| {
        mem.write(0x6024, &0x00FF_0000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x0E0E_0E0E, 0x0F0F_0F0F));
    assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1006);
}

#[test]
fn fix_page_assists() {
    // FIX PAGE in its complete form (GA22-7079-1, p. 6): a private page,
    // its frame already fixed once (the fix count at PFTE + 8 is 1), and
    // GR2 at the same page as GR1, the last of the group: the fix count
    // becomes 2, GR15 zero, and the CPU goes on at the next instruction,
    // with no other register and no count of fixed frames changed. The
    // MAPL at X'6000' has MPLLCSA X'8700' (+X'20'), MPLLPRIV X'1000'
    // (+X'22'), MPLPFTP X'8000' (+X'24'), MPLMAXFX X'0100' (+X'2A') and
    // MPLCNTRS X'9000' (+X'2C'); the PFTE of the frame at GR0 X'3000' is
    // at X'8030'.
    let (cpu, mem) = simplified(2, |cpu, mem| {
        mem.write(0x6020, &[0x87, 0x00, 0x10, 0x00]).unwrap();
        mem.write(0x6024, &0x8000u32.to_be_bytes()).unwrap();
        mem.write(0x602A, &[0x01, 0x00]).unwrap();
        mem.write(0x602C, &0x9000u32.to_be_bytes()).unwrap();
        mem.write(0x8038, &[0x00, 0x01]).unwrap();
        mem.write(0x9006, &[0x00, 0x10, 0, 0, 0x00, 0x05]).unwrap();
        cpu.gpr[0] = 0x3000;
        cpu.gpr[1] = 0x0012_3000;
        cpu.gpr[2] = 0x0012_3000;
    });
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 1));
    assert_eq!(cpu.gpr[15], 0);
    assert_eq!(
        (cpu.gpr[0], cpu.gpr[1], cpu.gpr[2]),
        (0x3000, 0x0012_3000, 0x0012_3000)
    );
    for r in 3..15 {
        assert_eq!(cpu.gpr[r], 0x0101_0101 * r as u32, "GR{r}");
    }
    assert_eq!(mem.read_u16(0x8038).unwrap(), 2);
    assert_eq!(mem.read_u16(0x9006).unwrap(), 0x10);
    assert_eq!(mem.read_u16(0x900A).unwrap(), 5);
}

#[test]
fn svc_assist_does_nothing_where_p8_is_not_met() {
    // SVC ASSIST in its complete form (GA22-7079-1, p. 8): the SVC old PSW
    // at X'20' is zero, the CPU was disabled before the SVC, so it
    // completes and does nothing else, whatever its first operand
    // designates (GR6 beyond storage). The other conditions and the
    // assist itself are tested in `crates/arch-s370/src/assist_check.rs`.
    let regs = |cpu: &Cpu| {
        for r in 0..16 {
            let expected = if r == 6 {
                0x00FF_0000
            } else {
                0x0101_0101 * r as u32
            };
            assert_eq!(cpu.gpr[r], expected, "GR{r}");
        }
    };
    let (cpu, mem) = simplified(3, |cpu, _| cpu.gpr[6] = 0x00FF_0000);
    assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1006, 1));
    regs(&cpu);
    assert_eq!(mem.read_u16(142).unwrap(), 0);
    assert!(mem.changed_pages().is_empty());
    // The MAPL outside storage: an addressing exception (p. 9 lists the
    // access exceptions), the instruction suppressed.
    let (cpu, mem) = simplified(3, |cpu, mem| {
        cpu.gpr[6] = 0x00FF_0000;
        mem.write(0xA4, &0x0001_0000u32.to_be_bytes()).unwrap();
    });
    assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1006);
    regs(&cpu);
}

#[test]
fn fix_page_and_svc_assist_are_privileged_and_need_their_facility() {
    for op in [2, 3] {
        let (_, mem) = simplified(op, |cpu, _| cpu.psw.problem = true);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0002);
        let (_, mem) = simplified(op, |cpu, _| {
            cpu.facilities.remove(facility("mvs-assists"));
        });
        assert_eq!(mem.read_u16(142).unwrap(), 0x0001);
    }
}

/// CR6 bit 1, the virtual machine's problem state, and bit 29, the
/// virtual-machine extended-facility assist (GA22-7072-0, p. 12; D119).
const CR6_VIRTUAL_PROBLEM: u32 = 0x4000_0000;
const CR6_EXTENDED_FACILITY_ASSIST: u32 = 0x0000_0004;
/// CR6 bit 0, the VM assist's (GA22-7074-0, p. 4).
const CR6_VM_ASSIST: u32 = 0x8000_0000;

/// In the problem state with the virtual-machine extended-facility assist
/// active (CR6 bit 1 zero, bit 29 one).
fn assisted(cpu: &mut Cpu) {
    cpu.psw.problem = true;
    cpu.cr[6] = CR6_EXTENDED_FACILITY_ASSIST;
}

/// Runs `case` in the supervisor state, in the supervisor state with CR6
/// bits 1 and 29 one, and with the assist ([`assisted`]), and finds the
/// same registers, PSW and storage but for the problem-state bit, which
/// the PSW keeps: in the supervisor state CR6 does not matter, and the
/// assist executes the instruction "exactly as if the PSW had contained
/// a zero in the problem state bit" (GA22-7072-0, p. 12). Each case
/// completes or branches, without an interruption.
fn as_in_the_supervisor_state(name: &str, case: impl Fn(&dyn Fn(&mut Cpu)) -> (Cpu, MainStorage)) {
    let (sup, sup_mem) = case(&|_| {});
    assert_ne!(sup.psw.address, 0x2000, "{name}: an interruption");
    let both = |cpu: &mut Cpu| cpu.cr[6] = CR6_VIRTUAL_PROBLEM | CR6_EXTENDED_FACILITY_ASSIST;
    for (how, run) in [("CR6", &both as &dyn Fn(&mut Cpu)), ("assisted", &assisted)] {
        let (cpu, mem) = case(run);
        assert_eq!(cpu.psw.problem, how == "assisted", "{name}, {how}");
        assert_eq!(cpu.gpr, sup.gpr, "{name}, {how}");
        assert_eq!(
            (cpu.psw.address, cpu.psw.cc, cpu.psw.key),
            (sup.psw.address, sup.psw.cc, sup.psw.key),
            "{name}, {how}"
        );
        assert!(
            read(&mem, 0, 0x10000) == read(&sup_mem, 0, 0x10000),
            "{name}, {how}: the storage differs"
        );
    }
}

#[test]
fn the_extended_facility_assist_executes_the_twelve_in_the_problem_state() {
    as_in_the_supervisor_state("FIX PAGE", |s| simplified(2, |cpu, _| s(cpu)));
    as_in_the_supervisor_state("SVC ASSIST", |s| simplified(3, |cpu, _| s(cpu)));
    as_in_the_supervisor_state("OBTAIN LOCAL LOCK", |s| {
        lock(4, 0xFFFF_FF00, [0, 0], [0, 0], |cpu, _| s(cpu))
    });
    as_in_the_supervisor_state("OBTAIN LOCAL LOCK, held", |s| {
        lock(4, 0, [0x41, 0], [0, 0], |cpu, _| s(cpu))
    });
    as_in_the_supervisor_state("RELEASE LOCAL LOCK", |s| {
        lock(5, 0x0000_0101, [0x40, 0], [0, 0], |cpu, _| s(cpu))
    });
    as_in_the_supervisor_state("OBTAIN CMS LOCK", |s| {
        lock(6, 1, [0x40, 0], [0, 0], |cpu, _| s(cpu))
    });
    as_in_the_supervisor_state("RELEASE CMS LOCK", |s| {
        lock(7, 3, [0x40, 0], [ASCB, 0], |cpu, _| s(cpu))
    });
    for (op, op2, at) in [
        (0x08, [0x00, 0x20], 0x20),
        (0x09, [0x00, 0x28], 0x28),
        (0x0A, [0x04, 0x20], 0x420),
        (0x0B, [0x00, 0x38], 0x38),
        (0x0C, [0x04, 0x68], 0x468),
        (0x0D, [0x50, 0x10], 0x6210),
    ] {
        as_in_the_supervisor_state(&format!("TRACE E5{op:02X}"), |s| {
            trace(op, op2, at, TABLE, |cpu, _| {
                cpu.gpr[3] = 0x6100;
                cpu.gpr[5] = 0x6200;
                s(cpu);
            })
        });
    }
}

#[test]
fn the_extended_facility_assist_follows_cr6_bits_1_and_29() {
    // TRACE PROGRAM INTERRUPTION: the instruction address and the
    // program-interruption code after it.
    let after = |problem: bool, cr6: u32| {
        let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |cpu, _| {
            cpu.psw.problem = problem;
            cpu.cr[6] = cr6;
        });
        (cpu.psw.address, mem.read_u16(142).unwrap())
    };
    let (both, assist) = (
        CR6_VIRTUAL_PROBLEM | CR6_EXTENDED_FACILITY_ASSIST,
        CR6_EXTENDED_FACILITY_ASSIST,
    );
    // The table of p. 12: in the supervisor state executed whatever CR6
    // holds; in the problem state a privileged-operation exception, but
    // with bit 1 zero and bit 29 one.
    for cr6 in [0, CR6_VIRTUAL_PROBLEM, both, assist] {
        assert_eq!(after(false, cr6), (0x1006, 0), "CR6 {cr6:08X}");
    }
    for cr6 in [0, CR6_VIRTUAL_PROBLEM, both] {
        assert_eq!(after(true, cr6), (0x2000, 2), "CR6 {cr6:08X}");
    }
    assert_eq!(after(true, assist), (0x1006, 0));
    // Separate from the VM assist: its bit 0 changes nothing, with the VM
    // assist installed or not (p. 12, note).
    assert_eq!(after(true, CR6_VM_ASSIST | assist), (0x1006, 0));
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |cpu, _| {
        cpu.facilities.insert(facility("vm-assist"));
        cpu.psw.problem = true;
        cpu.cr[6] = CR6_VM_ASSIST | assist;
    });
    assert_eq!((cpu.psw.address, mem.read_u16(142).unwrap()), (0x1006, 0));
    // Each of the twelve: in the problem state a privileged-operation
    // exception unless bit 1 is zero and bit 29 one (the other row is
    // `the_extended_facility_assist_executes_the_twelve_in_the_problem_state`).
    for op in 0x02..=0x0D {
        for cr6 in [0, CR6_VIRTUAL_PROBLEM, both] {
            let text = [0xE5, op, 0x02, 0x24, 0x02, 0xF8];
            assert_eq!(
                in_the_problem_state(text, cr6),
                0x0002,
                "E5{op:02X}, CR6 {cr6:08X}"
            );
        }
    }
}

/// `text` at X'1000' in the problem state with `cr6`, with the assists for
/// MVS and their 3033 extension; the program-interruption code after it.
fn in_the_problem_state(text: [u8; 6], cr6: u32) -> u16 {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &text).unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("mvs-assists"));
    cpu.facilities.insert(facility("mvs-assists-3033x"));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[6] = cr6;
    if let Step::Unimplemented(w) = cpu.step(&mem) {
        panic!("{w}");
    }
    assert_eq!(cpu.psw.address, 0x2000);
    mem.read_u16(142).unwrap()
}

/// `text` in the problem state with the assist active
/// ([`in_the_problem_state`]).
fn not_assisted(text: [u8; 6]) -> u16 {
    in_the_problem_state(text, CR6_EXTENDED_FACILITY_ASSIST)
}

#[test]
fn the_extended_facility_assist_leaves_the_other_instructions_privileged() {
    // TEST PROTECTION and INVALIDATE PAGE TABLE ENTRY (p. 12), LOAD
    // ADDRESS SPACE PARAMETERS and ADD FRR, which are not among the
    // twelve.
    for text in [
        [0xE5, 0x01, 0x04, 0x00, 0x05, 0x00],
        [0xB2, 0x21, 0x00, 0x12, 0x00, 0x00],
        [0xE5, 0x00, 0x04, 0x00, 0x05, 0x00],
        [0xB2, 0x42, 0x00, 0x12, 0x00, 0x00],
    ] {
        assert_eq!(not_assisted(text), 0x0002, "{text:02X?}");
    }
    // Without the assists for MVS the twelve are operation exceptions,
    // and CR6 bit 29 has no effect.
    let (cpu, mem) = trace(0x09, [0x00, 0x28], 0x28, TABLE, |cpu, _| {
        cpu.facilities.remove(facility("mvs-assists"));
        assisted(cpu);
    });
    assert_eq!(interrupted(&cpu, &mem).0, 0x0001);
}
