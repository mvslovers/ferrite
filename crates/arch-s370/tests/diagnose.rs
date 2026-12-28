//! DIAGNOSE (GA22-7000-10, p. 10-5) with Ferrite's one function, X'008'
//! with the facility `diag8` (D71): the operator's commands from the
//! program, by VM's register convention (SC19-6203-3, pp. 279-284). The
//! instruction asks the service element and waits for its answer
//! ([`Step::Service`], [`Cpu::answer`]).

use ferrite_arch_s370::{
    Answer, Configuration, Cpu, FacilitySet, Psw, RateControl, Reset, RunState, Step,
};
use ferrite_isa::{S370_FACILITIES, S370_STANDARD_FACILITIES};
use ferrite_mem::{MainStorage, StorageKey};

/// The facilities with `diag8`.
fn with_diag8() -> FacilitySet {
    let mut set = S370_STANDARD_FACILITIES;
    let diag8 = S370_FACILITIES.iter().find(|f| f.id == "diag8").unwrap();
    set.insert(diag8.index);
    set
}

/// A CPU in the supervisor state, EC mode, key 0, at X'1000', where
/// `insn` is, and storage of 64K with the program new PSW a disabled wait
/// at X'2000'.
fn machine(facilities: FacilitySet, insn: [u8; 4]) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, &insn).unwrap();
    mem.write(0x1004, &[0x82, 0x00, 0x30, 0x08]).unwrap(); // LPSW X'3008'
    mem.write(0x3008, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities = facilities;
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    (cpu, mem)
}

/// The program interruption code of the interruption the step took, 0
/// for none, and the instruction address of the program old PSW.
fn interruption(cpu: &mut Cpu, mem: &MainStorage) -> (u16, u32) {
    match cpu.step(mem) {
        Step::ProgramInterruption(_) => (
            mem.read_u16(142).unwrap(),
            mem.read_u32(44).unwrap() & 0x00FF_FFFF,
        ),
        Step::Executed => (0, 0),
        other => panic!("{other:?}"),
    }
}

/// `DIAG 2,4,8`: Rx = 2, Ry = 4.
const DIAG_2_4_8: [u8; 4] = [0x83, 0x24, 0x00, 0x08];

/// "HELP" in EBCDIC, at X'800'.
fn help(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x800, &[0xC8, 0xC5, 0xD3, 0xD7]).unwrap();
    cpu.gpr[2] = 0x800;
    cpu.gpr[4] = 4;
}

#[test]
fn without_the_facility_and_for_other_codes_a_specification_exception() {
    for (facilities, insn) in [
        (S370_STANDARD_FACILITIES, DIAG_2_4_8),
        (with_diag8(), [0x83, 0x24, 0x00, 0x00]),
        (with_diag8(), [0x83, 0x24, 0x00, 0x04]),
        // The code is the halfword: a B2 nibble makes another code.
        (with_diag8(), [0x83, 0x24, 0x10, 0x08]),
    ] {
        let (mut cpu, mem) = machine(facilities, insn);
        help(&mut cpu, &mem);
        assert_eq!(interruption(&mut cpu, &mem), (6, 0x1004), "{insn:02X?}");
    }
}

#[test]
fn diagnose_is_privileged() {
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.psw.problem = true;
    assert_eq!(interruption(&mut cpu, &mem).0, 2);
}

#[test]
fn a_command_waits_for_the_answer_and_completes_with_it() {
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.psw.cc = 2;
    let tod = cpu.tod.value;
    let Step::Service(request) = cpu.step(&mem) else {
        panic!("no request")
    };
    // Not executed: no time for it either.
    assert_eq!(cpu.tod.value, tod);
    assert_eq!(request.text, [0xC8, 0xC5, 0xD3, 0xD7]);
    assert_eq!(request.buffer, None);
    // Nothing changed: the PSW at the instruction, the registers as they
    // were; the CPU waits.
    assert_eq!(cpu.psw.address, 0x1000);
    assert_eq!((cpu.gpr[4], cpu.psw.cc), (4, 2));
    assert!(cpu.awaits_answer());
    // An answer to another request is dropped.
    cpu.answer(&mem, request.id + 1, &Answer::default());
    assert!(cpu.awaits_answer());
    assert_eq!(cpu.psw.address, 0x1000);
    // The answer completes it: Ry the return code; without a buffer the
    // condition code is unchanged and nothing is stored; the PSW after it,
    // with its ILC.
    cpu.psw.ilc = 3;
    cpu.answer(
        &mem,
        request.id,
        &Answer {
            code: 310,
            response: vec![0xC1, 0x15],
        },
    );
    assert!(!cpu.awaits_answer());
    assert_eq!((cpu.psw.address, cpu.gpr[4], cpu.psw.cc), (0x1004, 310, 2));
    assert_eq!(cpu.psw.ilc, 2);
    // The CPU goes on after it: the LPSW at X'1004'.
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_ne!(cpu.psw.address, 0x1004);
    // The text was referenced.
    assert!(mem.key(0x800).unwrap().referenced());
    // The next one asks again.
    cpu.psw.address = 0x1000;
    cpu.gpr[4] = 4;
    let Step::Service(again) = cpu.step(&mem) else {
        panic!("no request")
    };
    assert_ne!(again.id, request.id);
}

/// A run that comes to DIAGNOSE asks as a step does: with the time of the
/// instructions before it and none for itself, and nothing changed.
#[test]
fn a_run_asks_as_a_step_does() {
    let machines = || {
        let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
        mem.write(0x0FFC, &[0x41, 0x10, 0x00, 0x01]).unwrap(); // LA 1,1
        cpu.psw.address = 0x0FFC;
        help(&mut cpu, &mem);
        (cpu, mem)
    };
    let (mut one, mem_one) = machines();
    assert_eq!(one.step(&mem_one), Step::Executed);
    let Step::Service(by_step) = one.step(&mem_one) else {
        panic!("no request")
    };
    let (mut all, mem_all) = machines();
    let (n, Step::Service(by_run)) = all.run(&mem_all, 10) else {
        panic!("no request")
    };
    assert_eq!(n, 2);
    assert_eq!(by_run.text, by_step.text);
    assert_eq!(all.tod.value, one.tod.value);
    assert_eq!(all.psw, one.psw);
    assert_eq!((all.psw.address, all.gpr[1]), (0x1000, 1));
    assert!(all.awaits_answer());
}

/// An interruption that is pending while the CPU waits is taken after the
/// completion, its old PSW after DIAGNOSE: the program does not execute
/// it again, on this CPU or another (seen with MVP on MVS/CE).
#[test]
fn an_interruption_comes_after_the_completion() {
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    // Enabled for external interruptions; the external new PSW a wait.
    cpu.psw.system_mask = 0x01;
    mem.write(88, &[0x00, 0x0A, 0, 0, 0, 0, 0x30, 0x00])
        .unwrap();
    let Step::Service(request) = cpu.step(&mem) else {
        panic!("no request")
    };
    cpu.press_interrupt_key();
    cpu.answer(
        &mem,
        request.id,
        &Answer {
            code: 7,
            response: vec![],
        },
    );
    assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x0040));
    // The external old PSW (EC mode, at 24): the instruction after.
    assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1004);
    assert_eq!(cpu.gpr[4], 7);
}

/// A step whose instruction is DIAGNOSE ends with it (p. 12-4): the CPU
/// stops when it has the answer, before the instruction after, and its
/// record has the instruction and its registers.
#[test]
fn a_step_ends_with_the_answer() {
    let (made, mem) = machine(with_diag8(), DIAG_2_4_8);
    let config = Configuration::new(1);
    config
        .set_rate(Some(0), RateControl::InstructionStep)
        .unwrap();
    let mut cpu = config.cpu(0);
    cpu.reset(Reset::InitialCpu);
    cpu.facilities = with_diag8();
    cpu.psw = made.psw;
    cpu.state = RunState::Stopped;
    help(&mut cpu, &mem);
    cpu.start();
    let Step::Service(request) = cpu.step(&mem) else {
        panic!("no request")
    };
    assert!(cpu.stepped().is_none());
    let answer = Answer {
        code: 7,
        response: vec![],
    };
    cpu.answer(&mem, request.id, &answer);
    assert_eq!(cpu.step(&mem), Step::Stopped);
    assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1004));
    let s = cpu.stepped().unwrap();
    assert_eq!(s.executed[0].bytes, DIAG_2_4_8);
    let registers: Vec<_> = s.registers.iter().map(|r| (r.number, r.after)).collect();
    assert_eq!(registers, [(4, 7), (2, 0x800)]);
}

#[test]
fn ry_zero_and_a_zero_length_are_no_operation() {
    for ry in [0, 0x4000_0000] {
        let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
        help(&mut cpu, &mem);
        cpu.gpr[4] = ry;
        cpu.psw.cc = 3;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.psw.address, cpu.gpr[4], cpu.psw.cc), (0x1004, ry, 3));
        assert!(!cpu.awaits_answer());
    }
}

#[test]
fn invalid_registers_and_lengths_are_specification_exceptions() {
    let buffer = 0x4000_0000;
    // (instruction, Ry, Ry+1)
    for (insn, ry, size) in [
        // More than 240 bytes of text.
        (DIAG_2_4_8, 241, 0),
        // With a buffer: consecutive registers, the same one, R15.
        ([0x83, 0x23, 0x00, 0x08], buffer | 4, 16),
        ([0x83, 0x32, 0x00, 0x08], buffer | 4, 16),
        ([0x83, 0x22, 0x00, 0x08], buffer | 4, 16),
        ([0x83, 0xF4, 0x00, 0x08], buffer | 4, 16),
        ([0x83, 0x2F, 0x00, 0x08], buffer | 4, 16),
        // A buffer longer than 8192 bytes.
        (DIAG_2_4_8, buffer | 4, 8193),
    ] {
        let (mut cpu, mem) = machine(with_diag8(), insn);
        help(&mut cpu, &mem);
        let ry_field = usize::from(insn[1] & 0xF);
        let rx_field = usize::from(insn[1] >> 4);
        cpu.gpr[rx_field] = 0x800;
        cpu.gpr[ry_field] = ry;
        if ry_field < 15 {
            cpu.gpr[ry_field + 1] = size;
        }
        assert_eq!(interruption(&mut cpu, &mem).0, 6, "{insn:02X?} {ry:08X}");
    }
    // 240 bytes and 8192 bytes are taken.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    cpu.gpr[2] = 0x800;
    cpu.gpr[3] = 0x4000;
    cpu.gpr[4] = buffer | 240;
    cpu.gpr[5] = 8192;
    assert!(
        matches!(cpu.step(&mem), Step::Service(r) if r.text.len() == 240 && r.buffer == Some(8192))
    );
}

/// `DIAG 2,4,8` with a buffer of `size` bytes at X'4000' filled with
/// X'EE', answered with `response`: the condition code, Ry+1 and the
/// buffer's first 8 bytes.
fn with_buffer(size: u32, response: &[u8]) -> (u8, u32, Vec<u8>) {
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.gpr[3] = 0x4000;
    cpu.gpr[4] = 0x4000_0004;
    cpu.gpr[5] = size;
    mem.write(0x4000, &[0xEE; 16]).unwrap();
    let Step::Service(request) = cpu.step(&mem) else {
        panic!("no request")
    };
    assert_eq!(request.buffer, Some(size));
    cpu.answer(
        &mem,
        request.id,
        &Answer {
            code: 0,
            response: response.to_vec(),
        },
    );
    assert_eq!(cpu.gpr[4], 0);
    // A stored response changes its block.
    let fits = response
        .split_inclusive(|b| *b == 0x15)
        .next()
        .is_some_and(|l| l.len() <= size as usize);
    assert_eq!(mem.key(0x4000).unwrap().changed(), fits);
    let mut stored = vec![0; 8];
    mem.read(0x4000, &mut stored).unwrap();
    (cpu.psw.cc, cpu.gpr[5], stored)
}

#[test]
fn the_response_buffer_takes_whole_lines() {
    let response = [0xC1, 0xC2, 0x15, 0xC3, 0xC4, 0x15];
    // All of it: cc 0, Ry+1 its length, the rest of the buffer unchanged.
    assert_eq!(
        with_buffer(8, &response),
        (0, 6, vec![0xC1, 0xC2, 0x15, 0xC3, 0xC4, 0x15, 0xEE, 0xEE])
    );
    // Exactly.
    assert_eq!(with_buffer(6, &response).0, 0);
    // The first line only: cc 1, Ry+1 the bytes that did not fit.
    assert_eq!(
        with_buffer(5, &response),
        (1, 3, vec![0xC1, 0xC2, 0x15, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE])
    );
    // Not even the first line.
    assert_eq!(with_buffer(2, &response), (1, 6, vec![0xEE; 8]));
    // No response.
    assert_eq!(with_buffer(8, &[]), (0, 0, vec![0xEE; 8]));
}

#[test]
fn a_reset_forgets_the_request() {
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    let Step::Service(request) = cpu.step(&mem) else {
        panic!("no request")
    };
    cpu.reset(Reset::Cpu);
    assert!(!cpu.awaits_answer());
    cpu.answer(&mem, request.id, &Answer::default());
    assert_eq!(cpu.psw.address, 0x1000);
    cpu.state = RunState::Operating;
    // Executed again, it asks again.
    assert!(matches!(cpu.step(&mem), Step::Service(r) if r.id != request.id));
}

#[test]
fn the_operands_are_real_addresses_accessed_with_the_psw_key() {
    // Prefixing applies: real X'800' is absolute X'8800' with the prefix
    // X'8000'; the program new PSW is in the prefix area then.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    mem.write(0x8000 + 104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    cpu.prefix = 0x8000;
    help(&mut cpu, &mem);
    mem.write(0x8800, &[0xE2, 0xE3]).unwrap();
    // A buffer at real X'100': absolute X'8100'.
    cpu.gpr[3] = 0x100;
    cpu.gpr[4] = 0x4000_0002;
    cpu.gpr[5] = 16;
    let Step::Service(r) = cpu.step(&mem) else {
        panic!("no request")
    };
    assert_eq!(r.text, [0xE2, 0xE3]);
    cpu.answer(
        &mem,
        r.id,
        &Answer {
            code: 0,
            response: vec![0xC1, 0x15],
        },
    );
    assert_eq!(mem.read_u16(0x8100).unwrap(), 0xC115);
    assert_eq!(mem.read_u16(0x100).unwrap(), 0);

    // Beyond storage: addressing.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.gpr[2] = 0x01_0000;
    assert_eq!(interruption(&mut cpu, &mem).0, 5);
    // A buffer beyond storage: addressing, and no request.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.gpr[3] = 0xFFF8;
    cpu.gpr[4] = 0x4000_0004;
    cpu.gpr[5] = 16;
    assert_eq!(interruption(&mut cpu, &mem).0, 5);
    assert!(!cpu.awaits_answer());

    // The text fetch-protected under another key: protection.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.psw.key = 8;
    mem.set_key(0x800, StorageKey::from_byte(0x90 | StorageKey::FETCH))
        .unwrap();
    assert_eq!(interruption(&mut cpu, &mem).0, 4);
    // A buffer under another key: protection, and no request.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.psw.key = 8;
    mem.set_key(0x800, StorageKey::from_byte(0x80)).unwrap();
    mem.set_key(0x4000, StorageKey::from_byte(0x90)).unwrap();
    cpu.gpr[3] = 0x4000;
    cpu.gpr[4] = 0x4000_0004;
    cpu.gpr[5] = 16;
    assert_eq!(interruption(&mut cpu, &mem).0, 4);
    assert!(!cpu.awaits_answer());
    // A buffer at real 0-511 under low-address protection.
    let (mut cpu, mem) = machine(with_diag8(), DIAG_2_4_8);
    help(&mut cpu, &mem);
    cpu.cr[0] |= 0x1000_0000;
    cpu.gpr[3] = 0x100;
    cpu.gpr[4] = 0x4000_0004;
    cpu.gpr[5] = 16;
    assert_eq!(interruption(&mut cpu, &mem).0, 4);
}
