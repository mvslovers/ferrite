//! Integration test against a running Hercules oracle shim.
//!
//! Skipped unless `FERRITE_ORACLE_ADDR` is set, e.g.
//! `FERRITE_ORACLE_ADDR=127.0.0.1:15370 cargo test -p ferrite-oracle`.

use std::time::Duration;

use ferrite_oracle::{Arch, Client, CpuState, StopReason};

/// A tiny S/370 program at X'1000':
///
/// ```text
///          LA    1,5
///          LA    2,7
///          AR    1,2
///          ST    1,X'200'
///          LPSW  X'F00'          disabled wait, address X'AAAAAA'
/// ```
const PROGRAM: [u8; 18] = [
    0x41, 0x10, 0x00, 0x05, // LA   1,5
    0x41, 0x20, 0x00, 0x07, // LA   2,7
    0x1A, 0x12, //             AR   1,2
    0x50, 0x10, 0x02, 0x00, // ST   1,X'200'
    0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
];

/// BC-mode disabled wait PSW with "all tests passed" code X'AAAAAA'.
const WAIT_PSW: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA];

/// BC-mode PSW, key 0, all interruptions disabled, address X'1000'.
const START_PSW: [u8; 8] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00];

fn addr() -> Option<String> {
    std::env::var("FERRITE_ORACLE_ADDR").ok()
}

/// Instruction address of a BC- or EC-mode S/370 PSW.
fn psw_address(state: &CpuState) -> u32 {
    u32::from_be_bytes([0, state.psw[5], state.psw[6], state.psw[7]])
}

#[test]
fn steps_a_small_s370_program() {
    let Some(addr) = addr() else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping");
        return;
    };
    let timeout = Duration::from_secs(5);
    let (mut oracle, info) = Client::connect(addr).expect("connect");
    assert_eq!(info.version, 1);
    assert!(info.architectures & 1 != 0, "S/370 not supported by oracle");

    oracle.reset(Arch::S370, true).expect("reset");
    oracle.load(0x1000, &PROGRAM).expect("load program");
    oracle.load(0x0F00, &WAIT_PSW).expect("load wait PSW");

    let mut state = CpuState::new(Arch::S370);
    state.psw[..8].copy_from_slice(&START_PSW);
    oracle.set_state(&state).expect("set state");

    let s = oracle.get_state().expect("get state");
    assert_eq!(psw_address(&s), 0x1000);

    // One instruction: LA 1,5
    let r = oracle.step(1, timeout).expect("step 1");
    assert_eq!(r.executed, 1);
    assert_eq!(r.stop_reason, StopReason::CountReached);
    assert_eq!(r.state.gpr[1], 5);
    assert_eq!(psw_address(&r.state), 0x1004);

    // Three more: LA 2,7 / AR 1,2 / ST 1,X'200'
    oracle.changed_pages(true).expect("reset change bits");
    let r = oracle.step(3, timeout).expect("step 3");
    assert_eq!(r.executed, 3);
    assert_eq!(r.stop_reason, StopReason::CountReached);
    assert_eq!(r.state.gpr[1], 12);
    assert_eq!(r.state.gpr[2], 7);
    assert_eq!(psw_address(&r.state), 0x100E);
    assert_eq!(oracle.read_storage(0x200, 4).unwrap(), [0, 0, 0, 12]);
    assert_eq!(oracle.changed_pages(false).unwrap(), vec![0x0000]);

    // LPSW into a disabled wait: the run ends with a wait state.
    let r = oracle.step(10, timeout).expect("step to wait");
    assert_eq!(r.executed, 1);
    assert_eq!(r.stop_reason, StopReason::WaitState);
    // The PSW is reported as it would be stored by an interruption: in BC
    // mode that includes the ILC of the last instruction (LPSW, ILC 2).
    let mut expected = WAIT_PSW;
    expected[4] |= 0b1000_0000;
    assert_eq!(&r.state.psw[..8], &expected);
    assert_eq!(psw_address(&r.state), 0xAA_AAAA);

    oracle.bye().expect("bye");
}

#[test]
fn counts_instructions_exactly_in_a_loop() {
    let Some(addr) = addr() else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping");
        return;
    };
    // BALR 12,0 / LA 1,4095 / loop: LA 2,1(2) / BCT 1,4(12) / LPSW X'F00'
    const LOOP: [u8; 18] = [
        0x05, 0xC0, //             BALR 12,0         R12 -> X'1002'
        0x41, 0x10, 0x0F, 0xFF, // LA   1,4095
        0x41, 0x22, 0x00, 0x01, // LA   2,1(2)       loop at X'1006'
        0x46, 0x10, 0xC0, 0x04, // BCT  1,4(12)
        0x82, 0x00, 0x0F, 0x00, // LPSW X'F00'
    ];
    let timeout = Duration::from_secs(10);
    let (mut oracle, _) = Client::connect(addr).expect("connect");
    oracle.reset(Arch::S370, true).expect("reset");
    oracle.load(0x1000, &LOOP).expect("load program");
    oracle.load(0x0F00, &WAIT_PSW).expect("load wait PSW");
    let mut state = CpuState::new(Arch::S370);
    state.psw[..8].copy_from_slice(&START_PSW);
    oracle.set_state(&state).expect("set state");

    // Stop in the middle of the loop: BALR, LA and 1000 iterations.
    let r = oracle.step(2002, timeout).expect("step into loop");
    assert_eq!(r.executed, 2002);
    assert_eq!(r.stop_reason, StopReason::CountReached);
    assert_eq!(r.state.gpr[1], 4095 - 1000);
    assert_eq!(r.state.gpr[2], 1000);

    // Run to the end: the remaining 2 * 3095 loop instructions plus LPSW.
    let r = oracle.step(1_000_000, timeout).expect("step to end");
    assert_eq!(r.executed, 2 * 3095 + 1);
    assert_eq!(r.stop_reason, StopReason::WaitState);
    assert_eq!(r.state.gpr[1], 0);
    assert_eq!(r.state.gpr[2], 4095);

    oracle.bye().expect("bye");
}
