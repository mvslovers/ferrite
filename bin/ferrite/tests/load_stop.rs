//! Load and stop (D179): with the rate control at the
//! instruction-step position, the CPU enters the stopped state, with the
//! manual indicator on, after the new PSW is loaded (GA22-7000-10, pp.
//! 4-3, 4-36, 12-4); a device end that comes apart from the channel end
//! of the load becomes an I/O interruption condition, taken once the CPU
//! is started; a failed load stays in the load state. The load profile's
//! `stop`, or the last word `stop` of `load` at the prompt. The load and
//! stop of the activation is in `tests/no_load.rs`.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use ferrite::console::{Action, execute, load_by};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, place_deck, power_on_reset};
use ferrite_arch_s370::RunState;
use ferrite_control::StoppedBy;
use ferrite_cpc::{Ended, Input};
use ferrite_se::config::CpcDirectory;

/// What the list-directed program's MVI sets.
const MARK: u64 = 0x800;
/// The I/O old and new PSWs.
const IO_OLD: u64 = 0x38;
const IO_NEW: u64 = 0x78;

/// A CPC directory: one CPU, 1 MiB, a 2540 reader at X'00C', a 1403 at
/// X'00E' (no IPL device: a load from it fails), a 3370 at X'100' on a
/// 3880 with the IPL record of [`fba_blocks`], and the load profiles
/// `default` (list-directed: the PSW at 0 points to X'200', where MVI
/// X'800',X'FF' and LPSW of a disabled wait with code X'AAAAAA' follow),
/// `reader` (from X'00C', with `stop = true`), `printer` (from X'00E',
/// with `stop = true`) and `fba` (from X'100', with `stop = true`).
fn cpc(name: &str) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("load-stop-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        b"name = \"LOADSTOP\"\nmodel = \"3033\"\nstorage = 1\n\n\
          [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n",
    );
    write(
        "emio.toml",
        b"[device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n\
          [device.\"100\"]\nbackend = \"fba\"\npath = \"vol.fba\"\n",
    );
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='LOAD AND STOP'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,3))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n\
          \x20        CNTLUNIT CUNUMBR=020,PATH=01,SHARED=N,UNIT=3880,              X\n\
          \x20              UNITADD=((00,8))\n\
          \x20        IODEVICE ADDRESS=(100,1),UNIT=3370,CUNUMBR=020\n",
    );
    write("profiles/load/default.toml", b"ldipl = \"prog.txt\"\n");
    write(
        "profiles/load/reader.toml",
        b"address = \"00C\"\nstop = true\n",
    );
    write(
        "profiles/load/printer.toml",
        b"address = \"00E\"\nstop = true\n",
    );
    write(
        "profiles/load/fba.toml",
        b"address = \"100\"\nstop = true\n",
    );
    write("prog.txt", b"psw.bin 0x0\ncode.bin 0x200\n");
    // BC mode, disabled, X'200'.
    write("psw.bin", &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
    let mut code = vec![0u8; 0x18];
    code[0..4].copy_from_slice(&[0x92, 0xFF, 0x08, 0x00]); // MVI X'800',X'FF'
    code[4..8].copy_from_slice(&[0x82, 0x00, 0x02, 0x10]); // LPSW X'210'
    code[0x10..0x18].copy_from_slice(&[0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA]);
    write("code.bin", &code);
    let mut f = std::fs::File::create(d.join("vol.fba")).unwrap();
    f.write_all(&fba_blocks()).unwrap();
    f.set_len(1000 * 512).unwrap();
    drop(f);
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

/// Blocks 0 and 1 of the 3370: in block 0 the IPL record, whose Read IPL
/// reads block 0 again to X'200' and a TIC goes to its offset X'80': a
/// Locate of block 1 and a Read of it to location 0. Block 1 holds the
/// PSW, EC mode, enabled for I/O, a wait at X'3370', and at X'78' the I/O
/// new PSW, a disabled wait with code X'BAD', which no interruption
/// should load.
fn fba_blocks() -> Vec<u8> {
    let mut b0 = [0u8; 512];
    let mut b1 = [0u8; 512];
    let put = |b: &mut [u8; 512], at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(
        &mut b0,
        8,
        &[0x02, 0x00, 0x02, 0x00, 0x60, 0x00, 0x02, 0x00],
    ); // Read IPL
    put(
        &mut b0,
        16,
        &[0x08, 0x00, 0x02, 0x80, 0x00, 0x00, 0x00, 0x00],
    ); // TIC
    put(
        &mut b0,
        0x80,
        &[0x43, 0x00, 0x02, 0xA8, 0x40, 0x00, 0x00, 0x08],
    ); // Locate
    put(
        &mut b0,
        0x88,
        &[0x42, 0x00, 0x00, 0x00, 0x20, 0x00, 0x02, 0x00],
    ); // Read
    put(
        &mut b0,
        0xA8,
        &[0x06, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01],
    ); // block 1
    put(
        &mut b1,
        0,
        &[0x02, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x33, 0x70],
    );
    put(
        &mut b1,
        0x78,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0B, 0xAD],
    );
    [b0, b1].concat()
}

/// A command at the prompt, with the load profile `default` of the reset
/// profile: its message.
fn command(on: &mut PoweredOn, dir: &CpcDirectory, line: &str) -> Result<String, String> {
    let mut cpc = Direct::new(on, dir);
    match execute(&mut cpc, dir, "default", line)? {
        Action::Continue(Some(m)) => Ok(m.to_string()),
        Action::Load(order) => Ok(load_by(&mut cpc, &order)?.0.to_string()),
        other => panic!("{line}: {other:?}"),
    }
}

/// CPU 0's state and PSW.
fn cpu0(on: &PoweredOn) -> (RunState, [u8; 8]) {
    on.machine.with_cpu(0, |c, _| (c.state, c.psw.to_bytes()))
}

/// The CPU stays stopped: after a while it has run nothing, and storage
/// at `at` is still `byte`.
fn stays_stopped(on: &PoweredOn, at: u64, byte: u8) {
    let steps = on.machine.steps();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(on.machine.steps(), steps);
    assert_eq!(cpu0(on).0, RunState::Stopped);
    assert_eq!(on.machine.mem.read_u8(at).unwrap(), byte);
}

/// Started, CPU 0 runs to a disabled wait: its PSW's address (in BC
/// mode the interruption code is in its low 24 bits).
fn disabled_wait(on: &mut PoweredOn, inputs: &Receiver<Input>) -> u64 {
    match on.machine.until_ended(inputs, 0) {
        Ended::DisabledWait(psw) => u64::from(psw.address),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_list_directed_load_and_stop_runs_nothing_until_started() {
    let (d, dir) = cpc("ldipl");
    let (events, inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    let m = command(&mut on, &dir, "load stop").unwrap();
    assert!(
        m.ends_with("load by profile default, stopped after the load"),
        "{m}"
    );
    // Stopped at the PSW of location 0; the operator's start starts it.
    assert_eq!(
        cpu0(&on),
        (RunState::Stopped, [0, 0, 0, 0, 0, 0, 0x02, 0x00])
    );
    assert_eq!(on.stopped_by, [Some(StoppedBy::Load)]);
    stays_stopped(&on, MARK, 0);
    let m = command(&mut on, &dir, "start").unwrap();
    assert!(m.ends_with("start"), "{m}");
    assert_eq!(on.stopped_by, [None]);
    assert_eq!(disabled_wait(&mut on, &inputs), 0xAA_AAAA);
    assert_eq!(on.machine.mem.read_u8(MARK).unwrap(), 0xFF);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_device_end_of_a_load_and_stop_is_taken_once_started() {
    let (d, dir) = cpc("reader");
    let (events, inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    // Card 1: the PSW (BC mode, enabled for channel 0, a wait) and a CCW
    // that reads card 2 to X'400'; card 2 marked. The I/O new PSW, a
    // disabled wait with code X'BBBBBB', which the normal load keeps.
    let mut card1 = [0u8; 80];
    card1[0..8].copy_from_slice(&[0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    card1[8..16].copy_from_slice(&[0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x50]);
    let card2 = [0xC2u8; 80];
    place_deck(&mut on, 0x00C, vec![card1, card2], true).unwrap();
    on.machine
        .mem
        .write(IO_NEW, &[0x00, 0x02, 0x00, 0x00, 0x00, 0xBB, 0xBB, 0xBB])
        .unwrap();
    let m = command(&mut on, &dir, "load reader").unwrap();
    assert!(
        m.ends_with("load by profile reader, stopped after the load"),
        "{m}"
    );
    // The PSW with the device address; card 2 read. The reader's device
    // end, after its feed, comes while the CPU is stopped and is not
    // taken (p. 4-36).
    assert_eq!(
        cpu0(&on),
        (RunState::Stopped, [0x80, 0x02, 0x00, 0x0C, 0, 0, 0, 0])
    );
    assert_eq!(on.machine.mem.read_u8(0x400).unwrap(), 0xC2);
    // The PSW as the CPU holds it, in the BC mode with the load's I/O
    // address in its interruption code: `status`. As store status stores
    // it, with the interruption code zero: `display` (D63).
    let m = command(&mut on, &dir, "status").unwrap();
    assert!(m.contains("CPU 0 Stopped, PSW 8002000C 00000000,"), "{m}");
    let m = command(&mut on, &dir, "display psw").unwrap();
    assert_eq!(m, "FE0306I CPU 0 PSW 80020000 00000000");
    let m = command(&mut on, &dir, "display cpu").unwrap();
    assert!(m.contains("CPU 0 stopped, PSW 80020000 00000000,"), "{m}");
    stays_stopped(&on, IO_OLD, 0);
    assert_eq!(on.machine.mem.read_u64(IO_OLD).unwrap(), 0);
    // Started, the CPU takes it: device end alone, from X'00C'.
    command(&mut on, &dir, "start").unwrap();
    assert_eq!(disabled_wait(&mut on, &inputs), 0xBB_BBBB);
    assert_eq!(on.machine.mem.read_u16(IO_OLD + 2).unwrap(), 0x000C);
    assert_eq!(on.machine.mem.read_u8(68).unwrap(), 0x04);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_load_and_stop_from_a_3370_leaves_nothing_pending() {
    let (d, dir) = cpc("fba");
    let (events, _inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    let m = command(&mut on, &dir, "load fba").unwrap();
    assert!(
        m.ends_with("load by profile fba, stopped after the load"),
        "{m}"
    );
    // Block 1's PSW, after the whole channel program; channel end and
    // device end came together (N53).
    let psw = [0x02, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x33, 0x70];
    assert_eq!(cpu0(&on), (RunState::Stopped, psw));
    assert_eq!(on.machine.mem.read_u16(186).unwrap(), 0x0100);
    // In the EC mode the PSW has no interruption code: `status` and
    // `display` show the same.
    let m = command(&mut on, &dir, "status").unwrap();
    assert!(m.contains("CPU 0 Stopped, PSW 020A0000 00003370,"), "{m}");
    let m = command(&mut on, &dir, "display psw").unwrap();
    assert_eq!(m, "FE0306I CPU 0 PSW 020A0000 00003370");
    stays_stopped(&on, IO_OLD, 0);
    // Started, it waits enabled for I/O, and no interruption comes.
    command(&mut on, &dir, "start").unwrap();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(cpu0(&on), (RunState::Operating, psw));
    assert_eq!(on.machine.mem.read_u64(IO_OLD).unwrap(), 0);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_failed_load_and_stop_stays_in_the_load_state() {
    let (d, dir) = cpc("printer");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let e = command(&mut on, &dir, "load printer").unwrap_err();
    assert!(e.contains("IPL from 00E failed"), "{e}");
    assert_eq!(cpu0(&on).0, RunState::Load);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// A list-directed load checks the PSW at location 0 as a load from a
/// device does: one that is not valid leaves the CPU in the load state
/// (GA22-7000-10 p. 6-9), and the next load has a valid one again.
#[test]
fn a_list_directed_load_of_an_invalid_psw_stays_in_the_load_state() {
    let (d, dir) = cpc("invalid");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let valid = std::fs::read(d.join("psw.bin")).unwrap();
    // EC mode, X'200', with a one in the unassigned bit 24, and in 17.
    for byte in [3, 2] {
        let mut psw = [0x00, 0x08, 0, 0, 0, 0, 0x02, 0x00];
        psw[byte] = if byte == 3 { 0x80 } else { 0x40 };
        std::fs::write(d.join("psw.bin"), psw).unwrap();
        for line in ["load", "load stop", "load clear"] {
            let e = command(&mut on, &dir, line).unwrap_err();
            assert_eq!(e, "IPL by prog.txt failed: InvalidPsw", "{line}");
            assert_eq!(cpu0(&on).0, RunState::Load, "{line}");
            assert_eq!(on.machine.mem.read_u8(MARK).unwrap(), 0, "{line}");
        }
    }
    std::fs::write(d.join("psw.bin"), valid).unwrap();
    command(&mut on, &dir, "load stop").unwrap();
    assert_eq!(cpu0(&on).0, RunState::Stopped);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn stop_is_the_last_word_of_load() {
    let (d, dir) = cpc("prompt");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let m = command(&mut on, &dir, "load default stop").unwrap();
    assert!(
        m.ends_with("load by profile default, stopped after the load"),
        "{m}"
    );
    let m = command(&mut on, &dir, "load default clear stop").unwrap();
    assert!(
        m.ends_with("load by profile default, clear, stopped after the load"),
        "{m}"
    );
    let m = command(&mut on, &dir, "load clear STOP").unwrap();
    assert!(
        m.ends_with("load by profile default, clear, stopped after the load"),
        "{m}"
    );
    assert_eq!(cpu0(&on).0, RunState::Stopped);
    // The words after the profile in any order (D185 Q3).
    let m = command(&mut on, &dir, "load default stop clear").unwrap();
    assert!(
        m.ends_with("load by profile default, clear, stopped after the load"),
        "{m}"
    );
    assert_eq!(cpu0(&on).0, RunState::Stopped);
    // A load without it: the process position again, CPU 0 runs.
    let m = command(&mut on, &dir, "load").unwrap();
    assert!(m.ends_with("load by profile default"), "{m}");
    assert_eq!(on.stopped_by, [None]);
    assert_ne!(cpu0(&on).0, RunState::Stopped);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}
