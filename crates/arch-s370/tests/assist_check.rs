//! The compare mode of FIX PAGE and SVC ASSIST (D186 Q3;
//! `FERRITE_ASSIST_CHECK`). The mode is taken from the environment once
//! per process, so the test runs the program in a process of its own: this
//! test binary again, with the variable set.
//!
//! A program in the manner of MVS/SP: an SVC whose first-level handler
//! issues SVC ASSIST, then does in software what the assist would, up to
//! its own mark of the start of the type routine of types 2-4 (MONITOR
//! CALL class 7, X'EFE'), takes an SVRB into GR5 and enters the SVC
//! routine; there FIX PAGE in the form for dual address space, whose
//! routine at MPLPFAL counts and returns to GR14; then a disabled wait.
//! The page FIX PAGE fixes is private, in a frame fixed once already, so
//! its plan assists, and the line compares what it would leave with what
//! the routine left at the next instruction. The SVC meets every condition
//! of p. 8, its entry assistable (SVCASF, D188), so the plan assists, and
//! the line compares what the assist would leave with what the handler
//! left: at the mark, and for the SVRB at the SVC routine's entry point.
//! The mode writes a line for each of the two, and the CPU takes the
//! simplified paths in place of the complete forms, as before they became
//! active (D186 Q3 (b)), and sets no reference bit by what the mode reads.

use std::process::Command;

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::{MainStorage, StorageKey};

const MAPL: u32 = 0x3000;
const SVC_TABLE: u32 = 0x4000;
const ESVC1: u32 = 0x5100;
const RSVC1: u32 = 0x5104;
const ESVC2: u32 = 0x5200;
const RSVC2: u32 = 0x5204;
const ESVC6: u32 = 0x5600;
const RSVC6: u32 = 0x5604;
const ROUTINE: u32 = 0x5400;
const PFAL: u32 = 0x5800;
const PFCM: u32 = 0x5900;
const PFT: u32 = 0x6000;
const CNTRS: u32 = 0x7000;
const ASCB: u32 = 0x8000;
const TCB: u32 = 0x8100;
const RB: u32 = 0x8400;
const ASVT: u32 = 0x7800;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

fn put(mem: &MainStorage, at: u32, bytes: &[u8]) {
    mem.write(u64::from(at), bytes).unwrap();
}

fn word(mem: &MainStorage, at: u32, w: u32) {
    put(mem, at, &w.to_be_bytes());
}

#[test]
fn the_compare_mode_notes_what_mvs_does_and_changes_nothing() {
    let file = std::env::temp_dir().join(format!("ferrite-assist-check-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "program", "--ignored", "--test-threads=1"])
        .env("FERRITE_ASSIST_CHECK", &file)
        .status()
        .unwrap();
    let lines = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let lines = lines.unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines.len(), 2, "{lines:#?}");
    let svc = lines[0];
    // The first form: MPLSVCTA's bit 0 is zero (D187 Q1, p. 8).
    assert!(
        svc.starts_with("E503 cpu 0 at 001100 form first svc 0D ilc 1 "),
        "{svc}"
    );
    assert!(
        svc.contains(" ascb 00008000 tcb 00008100 mapl 003000"),
        "{svc}"
    );
    assert!(svc.contains(" entry 004068=00005400C1008000"), "{svc}");
    // The words of p. 8's conditions as read at the E503, all met: the
    // plan assists, and names what it would load that the handler's path
    // does not show (D188): the RB, MPLESVC2 and MPLRSVC2, the pool
    // element, the entry's address, and the instruction address.
    assert!(
        svc.contains(
            " rb 008400 ascb+80 00000000 psa+2f8 00000000 psa+49c 00000000 tcb+cb 00 \
             tcb+f0 00 plan assists (not compared: gr8 00008400 gr9 00005200 gr11 00008800 \
             gr12 00004068 gr14 00005204 psw 00005200) | "
        ),
        "{svc}"
    );
    // What the assist would leave for this type 3 or 4 SVC, compared at
    // the mark: the program saved the registers as the assist would, but
    // stored a wrong ILC byte, no status in the RB, and loaded neither
    // operand into GR4 or GR7.
    assert!(
        svc.contains(
            " | as-if differs (plan/mvs): RB+10 0308000000001002/0000000000000000 \
             RB-3 02/0C RB-2 000D/0000 gr4 00008100/00000000 gr7 00008000/00003000 | then "
        ),
        "{svc}"
    );
    // MVS's path met its mark of the start of the type routine of types
    // 2-4 after the STM and the MVI. It stored the registers into
    // TCB+X'30': the bytes that changed, GR0's low halfword first; and a
    // byte of the RB's prefix.
    let (to_mark, from_mark) = svc
        .split_once(" | then entry at 005400 after 7 | gr ")
        .expect(svc);
    assert!(
        to_mark.contains("| mvs MC7 EFE at 00110E after 2 |"),
        "{svc}"
    );
    assert!(to_mark.contains(" | changed TCB+32 0000>9123 "), "{svc}");
    assert!(to_mark.contains(" RB-3 00>0C | as-if "), "{svc}");
    // From the mark the watch went on to the SVC routine's entry point,
    // where GR5 holds the SVRB: shown from X'30' before it. Nothing in the
    // areas changed since the mark.
    let (gr, rest) = from_mark
        .split_once(" | changed | as-if at entry ")
        .expect(svc);
    assert!(gr.contains(" 00008828 "), "{svc}");
    // The SVRB the assist would have dequeued, compared there: the program
    // took its SVRB without the pool's work, and left RBLINK, the
    // registers, TCBRBP and TCB+X'94' as they were, and in GR4, GR6 and
    // GR7 what it had there.
    let regs: String = [
        0x9123,
        0x0012_3000,
        0x0012_3FFF,
        0,
        0,
        RB,
        CNTRS,
        MAPL,
        0x8000,
    ]
    .iter()
    .map(|r: &u32| format!("{r:08X}"))
    .collect::<String>()
        + &"0".repeat(7 * 8);
    let want = format!(
        "differs (plan/mvs): ASCB+10 00008A0000000001/0000880000000000 SVRB+1C 00008400/00000000 \
         SVRB+20 {regs}/{} TCB+0 00008828/00008400 TCB+94 20/00 gr4 00008100/00000000 \
         gr6 00005400/00007000 gr7 00008000/00003000",
        "0".repeat(128)
    );
    let (as_if, gr5) = rest.split_once(" | gr5-30 ").expect(svc);
    assert_eq!(as_if, want, "{svc}");
    assert_eq!(gr5.len(), 2 * 0x120, "{svc}");
    assert_eq!(&gr5[2 * 0x30..2 * 0x31], "5A", "{svc}");
    let fix = lines[1];
    // The form for dual address space: MPLPFTP's bit 0 is one.
    assert!(
        fix.starts_with(
            "E502 cpu 0 at 005400 form das gr0 00009123 gr1 00123000 gr2 00123FFF mapl 003000"
        ),
        "{fix}"
    );
    // MPLLCSA and MPLLPRIV as MVS/SP has them; the frame's PFTE (frame 9,
    // fixed once) and the counters' first 16 bytes, as they are at the
    // instruction.
    assert!(fix.contains(" mapl+20 87001000"), "{fix}");
    assert!(
        fix.contains(&format!(
            " pfte {}0001{}8000 cntrs {} psaaold ",
            "0".repeat(16),
            "0".repeat(8),
            "0".repeat(32)
        )),
        "{fix}"
    );
    // The dual-address-space form: the ASN from CR4, its ASCB at
    // MPLASVTP + 4n, beside PSAAOLD. The page is private and its frame
    // fixed already: the plan raises the fix count, and with the group's
    // only page done and the threshold not reached it goes on at the
    // next instruction with GR15 zero.
    assert!(
        fix.contains(
            " psaaold 00008000 asn 0001 ascb 00008000 case fix plan assists (not compared: \
             psw 00005406) | "
        ),
        "{fix}"
    );
    // The routine at MPLPFAL came back to the next instruction after two
    // instructions, having changed the counter, and there the plan is
    // compared: the routine left the fix count, and GR15 as the simplified
    // path loaded it.
    assert!(fix.contains("| mvs next at 005406 after 2 |"), "{fix}");
    assert!(
        fix.ends_with(
            " | changed CNTRS+3 00>01 | as-if differs (plan/mvs): PFTE+8 0002/0001 \
             gr15 00000000/00005800"
        ),
        "{fix}"
    );
}

/// The program, in the process of the test above with the mode on: the
/// CPU takes the simplified paths although both plans assist, and what
/// only the mode reads gets no reference bit.
#[test]
#[ignore = "run by the_compare_mode_notes_what_mvs_does_and_changes_nothing"]
fn program() {
    assert!(std::env::var_os("FERRITE_ASSIST_CHECK").is_some());
    let (mut cpu, mem) = mvs_like();
    run_to_wait(&mut cpu, &mem);
    // SVC ASSIST's simplified path: the handler's own path ran (its ILC
    // byte X'0C' in the RB's prefix), and the pool and the TCB's RB are as
    // they were.
    assert_eq!(
        (mem.read_u32(u64::from(RB - 4)).unwrap() >> 16) & 0xFF,
        0x0C
    );
    assert_eq!(mem.read_u32(u64::from(ASCB + 0x10)).unwrap(), 0x8800);
    assert_eq!(mem.read_u32(u64::from(TCB)).unwrap(), RB);
    // The simplified paths: the routine at MPLPFAL ran and came back.
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!(cpu.gpr[14], ROUTINE + 6);
    assert_eq!(cpu.gpr[15], PFAL);
    assert_eq!(mem.read_u32(u64::from(CNTRS)).unwrap(), 1);
    // What only the mode read has no reference bit: the SVC table, the
    // PFT's frame entry.
    for page in [SVC_TABLE, PFT] {
        let key = mem.key(u64::from(page)).unwrap();
        assert_eq!(key.to_byte() & StorageKey::REFERENCE, 0, "{page:X}");
    }
}

/// The same program without the mode, in the test's own process: SVC
/// ASSIST's complete form acts (GA22-7079-1, pp. 8-9). It dequeues the
/// SVRB, stores the status of the SVC in the RB and the SVRB, loads the
/// registers of p. 9 and branches to MPLESVC2, so that none of the
/// handler's own path after it runs. MPLESVC2 here is a disabled wait.
#[test]
fn without_the_mode_svc_assist_acts() {
    assert!(std::env::var_os("FERRITE_ASSIST_CHECK").is_none());
    let (mut cpu, mem) = mvs_like();
    // MPLESVC2: LPSW X'F00', a disabled wait at X'BBBBBB'.
    put(&mem, ESVC2, &[0x82, 0x00, 0x0F, 0x00]);
    put(&mem, 0xF00, &[0x00, 0x0A, 0, 0, 0, 0xBB, 0xBB, 0xBB]);
    run_to_wait(&mut cpu, &mem);
    assert_eq!(cpu.psw.address, 0xBB_BBBB);
    // The registers of p. 9: GR4 the TCB (op2), GR5 the SVRB, GR6 the
    // routine, GR7 the ASCB (op1), GR8 the RB, GR9 MPLESVC2, GR11 the pool
    // element, GR12 the entry's address, GR14 MPLRSVC2.
    for (r, want) in [
        (4, TCB),
        (5, 0x8828),
        (6, ROUTINE),
        (7, ASCB),
        (8, RB),
        (9, ESVC2),
        (11, 0x8800),
        (12, SVC_TABLE + 8 * 13),
        (14, RSVC2),
    ] {
        assert_eq!(cpu.gpr[r], want, "gr{r}");
    }
    let w = |at: u32| mem.read_u32(u64::from(at)).unwrap();
    // The SVRB dequeued: the pool's next element, the sequence number plus
    // one; the SVRB chained to the RB and current in the TCB.
    assert_eq!((w(ASCB + 0x10), w(ASCB + 0x14)), (0x8A00, 1));
    assert_eq!(w(0x8828 + 0x1C), RB);
    assert_eq!(w(TCB), 0x8828);
    // The status of the SVC in the RB: the old PSW, and the ILC and the
    // code in its prefix, not the handler's X'0C'.
    assert_eq!(
        mem.read_u64(u64::from(RB + 0x10)).unwrap(),
        0x0308_0000_0000_1002
    );
    assert_eq!(w(RB - 4) & 0x00FF_FFFF, 0x02_000D);
    // The SVC table was read as an operand: it has its reference bit.
    let key = mem.key(u64::from(SVC_TABLE)).unwrap();
    assert_ne!(key.to_byte() & StorageKey::REFERENCE, 0);
}

/// FIX PAGE without the mode, in the test's own process: its complete
/// form acts (GA22-7079-1, p. 6). The CPU starts at the SVC routine. The
/// page is private and its frame fixed once already: FIX PAGE raises the
/// fix count to 2, leaves the counts of fixed frames as they are, loads
/// GR15 with zero and goes on at the next instruction, so that MVS's
/// routine at MPLPFAL does not run and GR14 keeps what it had.
#[test]
fn without_the_mode_fix_page_acts() {
    assert!(std::env::var_os("FERRITE_ASSIST_CHECK").is_none());
    let (mut cpu, mem) = mvs_like();
    cpu.psw.address = ROUTINE;
    cpu.gpr[14] = 0x0E0E_0E0E;
    cpu.gpr[15] = 0x0F0F_0F0F;
    run_to_wait(&mut cpu, &mem);
    assert_eq!(cpu.psw.address, 0xAA_AAAA);
    assert_eq!((cpu.gpr[14], cpu.gpr[15]), (0x0E0E_0E0E, 0));
    let half = |at: u32| mem.read_u16(u64::from(at)).unwrap();
    assert_eq!(half(PFT + 0x98), 2);
    assert_eq!((half(CNTRS + 6), half(CNTRS + 0xA)), (0, 0));
    // The routine at MPLPFAL did not count.
    assert_eq!(mem.read_u32(u64::from(CNTRS)).unwrap(), 0);
    // The PFTE was read and stored as an operand: its page has its
    // reference bit.
    let key = mem.key(u64::from(PFT)).unwrap();
    assert_ne!(key.to_byte() & StorageKey::REFERENCE, 0);
}

/// The CPU and storage of the program: an SVC whose handler issues SVC
/// ASSIST and then does the work in software, the SVC routine with FIX
/// PAGE, and the control blocks they use.
fn mvs_like() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    // SVC new PSW: EC, disabled, supervisor, key 0, at X'1100'.
    put(&mem, 0x60, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
    // The MAPL at X'A4', and its fields (GA22-7079-1, p. 2).
    word(&mem, 0xA4, MAPL);
    for (off, w) in [
        (0x00, SVC_TABLE),
        (0x04, 0x28),
        (0x08, ESVC1),
        (0x0C, RSVC1),
        (0x10, ESVC2),
        (0x14, RSVC2),
        (0x18, ESVC6),
        (0x1C, RSVC6),
        (0x24, 0x8000_0000 | PFT),
        (0x2C, CNTRS),
        (0x34, PFAL),
        (0x38, PFCM),
        (0x40, ASVT),
    ] {
        word(&mem, MAPL + off, w);
    }
    put(&mem, MAPL + 0x2A, &[0x01, 0x00]);
    // MPLLCSA and MPLLPRIV, MVS/SP's; frame 9's PFTE: fixed once, on the
    // local frame queue.
    put(&mem, MAPL + 0x20, &[0x87, 0x00, 0x10, 0x00]);
    put(&mem, PFT + 0x98, &[0x00, 0x01]);
    put(&mem, PFT + 0x9E, &[0x80]);
    // SVC 13's entry: the routine's entry point, attributes (type 3 or
    // 4, assistable) and locks.
    put(
        &mem,
        SVC_TABLE + 8 * 13,
        &[0x00, 0x00, 0x54, 0x00, 0xC1, 0x00, 0x80, 0x00],
    );
    // PSATOLD and PSAAOLD; TCBRBP; ASN 1's ASCB at MPLASVTP + 4 (MVS/SP's
    // MPLASVTP is its ASVT + X'20C').
    word(&mem, 0x21C, TCB);
    word(&mem, 0x224, ASCB);
    word(&mem, TCB, RB);
    word(&mem, ASVT + 4, ASCB);
    // The ASCB's SVRB pool: X'8800', then X'8A00'; sequence 0.
    word(&mem, ASCB + 0x10, 0x8800);
    word(&mem, 0x8804, 0x8A00);
    // The program: SVC 13.
    put(&mem, 0x1000, &[0x0A, 0x0D]);
    // The handler: SVC ASSIST X'224'(0),X'21C'(0); STM 0,15,X'8130'
    // (TCB+X'30'); MVI X'83FD',X'0C' (RB-3); MONITOR CALL X'EFE',7; LA
    // 5,X'8828' (an SVRB at X'28' in its pool element); MVI X'8828',X'5A';
    // L 15,X'100'(7) (a copy of the routine's entry point, so that only
    // the mode reads the SVC table); BR 15.
    put(
        &mem,
        0x1100,
        &[
            0xE5, 0x03, 0x02, 0x24, 0x02, 0x1C, // E503
            0x90, 0x0F, 0x81, 0x30, // STM 0,15,X'130'(8) with GR8 = X'8000'
            0x92, 0x0C, 0x83, 0xFD, // MVI X'3FD'(8),X'0C'
            0xAF, 0x07, 0x0E, 0xFE, // MC X'EFE',7
            0x41, 0x50, 0x88, 0x28, // LA 5,X'828'(8)
            0x92, 0x5A, 0x50, 0x00, // MVI 0(5),X'5A'
            0x58, 0xF0, 0x71, 0x00, // L 15,X'100'(7)
            0x07, 0xFF, // BR 15
        ],
    );
    // The SVC routine: FIX PAGE X'200'(0),X'0A4'(0) (the first operand,
    // the loop's address, is only a place to watch for here); then LPSW of
    // a disabled wait.
    put(
        &mem,
        ROUTINE,
        &[
            0xE5, 0x02, 0x02, 0x00, 0x00, 0xA4, // E502
            0x82, 0x00, 0x72, 0x00, // LPSW X'200'(7)
        ],
    );
    put(&mem, MAPL + 0x200, &[0x00, 0x0A, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    word(&mem, MAPL + 0x100, ROUTINE);
    // MPLPFAL's routine: MVI X'003'(6),X'01' (a counter, GR6 = X'7000');
    // BR 14.
    put(&mem, PFAL, &[0x92, 0x01, 0x60, 0x03, 0x07, 0xFE]);

    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for id in ["mvs-assists", "dual-address-space", "mvs-assists-3033x"] {
        cpu.facilities.insert(facility(id));
    }
    cpu.cr[4] = 1; // PASN 1
    cpu.state = RunState::Operating;
    // Enabled for I/O and external interruptions, with every external
    // subclass masked and no I/O: the SVC old PSW meets p. 8's condition,
    // and nothing interrupts.
    cpu.cr[0] = 0;
    cpu.psw = Psw::from_bytes([0x03, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[0] = 0x0000_9123; // a real address in the frame at X'9000'
    cpu.gpr[1] = 0x0012_3000;
    cpu.gpr[2] = 0x0012_3FFF;
    cpu.gpr[5] = RB;
    cpu.gpr[6] = CNTRS;
    cpu.gpr[7] = MAPL;
    cpu.gpr[8] = 0x8000;
    (cpu, mem)
}

/// Runs the CPU until it enters a wait.
fn run_to_wait(cpu: &mut Cpu, mem: &MainStorage) {
    let mut steps = 0;
    loop {
        let (n, step) = cpu.run(mem, 1000);
        steps += n;
        match step {
            Step::Unimplemented(w) => panic!("{w}"),
            _ if cpu.psw.wait => break,
            _ => assert!(steps < 100_000, "no wait"),
        }
    }
}
