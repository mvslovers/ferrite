//! Normal and clear load (D160): the load profile's `clear`
//! presses the load-clear key, a clear reset of the configuration before
//! the load (GA22-7000-10, pp. 4-34, 4-36, 12-3); without it the
//! load-normal key keeps storage, the storage keys and the registers. At
//! the prompt, `load [profile] [clear|normal]` presses the other key for
//! one load. And while a system reset or a load resets the CPUs, none of
//! them acts on another.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::console::{Action, execute, load_by};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, load, orders, place_deck, power_on_reset};
use ferrite_arch_s370::{Psw, Reset, RunState};
use ferrite_control::StoppedBy;
use ferrite_cpc::{Ended, Input, Report};
use ferrite_mem::StorageKey;
use ferrite_se::config::CpcDirectory;

/// A byte outside what the loads read.
const FAR: u64 = 0x1_0000;
/// The interval timer (p. 4-35, Programming Note 4).
const TIMER: u64 = 80;
/// Where the list-directed IPL's second file goes.
const MARK: u64 = 0x800;

/// A CPC directory: two CPUs, 1 MiB, a 2540 reader at X'00C' (the IOCP
/// wants one), a 1403 at X'00E' (no IPL device: a
/// load from it fails, and CPU 0 stays in the load state, so that nothing
/// runs after the resets), and the load profiles `default` (list-directed:
/// a PSW of a disabled wait at 0, "LOADED" at X'800'), `clear` (the same,
/// clear), `printer` and `printer-clear` (from X'00E').
fn cpc(name: &str) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("clear-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        b"name = \"CLEAR\"\nmodel = \"3033\"\nstorage = 1\ncpus = 2\n\n\
          [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n",
    );
    write(
        "emio.toml",
        b"[device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='CLEAR LOAD'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,3))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n",
    );
    write("profiles/load/default.toml", b"ldipl = \"prog.txt\"\n");
    write(
        "profiles/load/clear.toml",
        b"ldipl = \"prog.txt\"\nclear = true\n",
    );
    write("profiles/load/printer.toml", b"address = \"00E\"\n");
    write(
        "profiles/load/printer-clear.toml",
        b"address = \"00E\"\nclear = true\n",
    );
    write("prog.txt", b"psw.bin 0x0\nmark.bin 0x800\n");
    // BC mode, the wait bit, disabled for all interruptions.
    write("psw.bin", &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF]);
    write("mark.bin", &[0xD3, 0xD6, 0xC1, 0xC4, 0xC5, 0xC4]);
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

/// What a load must keep or clear, set before it: a byte far away, the
/// interval timer, the key of the far block with its reference and change
/// bits, and CPU 1's registers. The TOD clock's value and state.
fn mark(on: &PoweredOn) -> (u64, ferrite_arch_s370::TodState) {
    let m = &on.machine;
    m.mem.write(FAR, &[0xAB]).unwrap();
    m.mem.write(TIMER, &[0x12, 0x34, 0x56, 0x78]).unwrap();
    m.mem
        .set_key(
            FAR,
            StorageKey::from_byte(0x30 | StorageKey::REFERENCE | StorageKey::CHANGE),
        )
        .unwrap();
    m.with_cpu(1, |c, _| {
        c.gpr[5] = 0x1234_5678;
        c.fpr[2] = 0x4110_0000_0000_0000;
        c.cr[0] = 0;
        c.cr[1] = 0x00AB_CDEF;
    });
    m.with_cpu(0, |c, _| (c.tod.value, c.tod.state))
}

/// The byte, the interval timer in full (it does not run while the CPU is
/// stopped or in the load state), the key byte, CPU 1's GPR 5, FPR
/// 2, CR 0 and 1, and its state.
#[allow(clippy::type_complexity)]
fn seen(on: &PoweredOn) -> (u8, u32, u8, u32, u64, u32, u32, RunState) {
    let m = &on.machine;
    let (gpr, fpr, cr0, cr1, state) =
        m.with_cpu(1, |c, _| (c.gpr[5], c.fpr[2], c.cr[0], c.cr[1], c.state));
    (
        m.mem.read_u8(FAR).unwrap(),
        m.mem.read_u32(TIMER).unwrap(),
        m.mem.key(FAR).unwrap().to_byte(),
        gpr,
        fpr,
        cr0,
        cr1,
        state,
    )
}

/// The TOD clock went on: not set back, its state kept (p. 4-35, PN 2).
fn tod_kept(on: &PoweredOn, before: (u64, ferrite_arch_s370::TodState)) {
    let after = on.machine.with_cpu(0, |c, _| (c.tod.value, c.tod.state));
    assert!(after.0 >= before.0, "TOD {after:?} after {before:?}");
    assert_eq!(after.1, before.1);
}

const KEPT: (u8, u32, u8, u32, u64, u32, u32, RunState) = (
    0xAB,
    0x1234_5678,
    0x30 | StorageKey::REFERENCE | StorageKey::CHANGE,
    0x1234_5678,
    0x4110_0000_0000_0000,
    0,
    0x00AB_CDEF,
    RunState::Stopped,
);

/// Cleared, with CPU 1's control registers at their initial values (CR 0
/// X'E0', CR 1 zero; p. 4-34) and CPU 1 stopped.
const CLEARED: (u8, u32, u8, u32, u64, u32, u32, RunState) =
    (0, 0, 0, 0, 0, 0xE0, 0, RunState::Stopped);

#[test]
fn a_normal_load_keeps_storage_keys_and_registers() {
    let (d, dir) = cpc("normal");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let before = mark(&on);
    on.stopped_by = vec![Some(StoppedBy::Operator); 2];
    // From the printer: the load fails, CPU 0 stays in the load state.
    // Both CPUs have been reset, so nobody stopped them any more.
    let e = load(&mut on, &dir, &dir.load_profile("printer").unwrap()).unwrap_err();
    assert!(e.contains("IPL from 00E failed"), "{e}");
    assert_eq!(seen(&on), KEPT);
    assert_eq!(on.machine.with_cpu(0, |c, _| c.state), RunState::Load);
    assert_eq!(on.stopped_by, [None, None]);
    tod_kept(&on, before);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_clear_load_clears_storage_keys_and_registers_first() {
    let (d, dir) = cpc("clear");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let before = mark(&on);
    let e = load(&mut on, &dir, &dir.load_profile("printer-clear").unwrap()).unwrap_err();
    assert!(e.contains("IPL from 00E failed"), "{e}");
    // Storage, the timer, the key with its reference and change bits,
    // CPU 1's registers; CPU 0 in the load state, CPU 1 stopped.
    assert_eq!(seen(&on), CLEARED);
    assert_eq!(on.machine.with_cpu(0, |c, _| c.state), RunState::Load);
    tod_kept(&on, before);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_clear_list_directed_load_clears_before_it_reads_its_files() {
    let (d, dir) = cpc("ldipl");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    mark(&on);
    load(&mut on, &dir, &dir.load_profile("clear").unwrap()).unwrap();
    let m = &on.machine;
    // The files are there; what lies beyond them is zero.
    let mut psw = [0u8; 8];
    m.mem.read(0, &mut psw).unwrap();
    assert_eq!(psw, [0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF]);
    let mut text = [0u8; 6];
    m.mem.read(MARK, &mut text).unwrap();
    assert_eq!(text, [0xD3, 0xD6, 0xC1, 0xC4, 0xC5, 0xC4]);
    assert_eq!(m.mem.read_u8(FAR).unwrap(), 0);
    assert_eq!(m.mem.key(FAR).unwrap().to_byte(), 0);
    let (gpr, cr0, state) = m.with_cpu(1, |c, _| (c.gpr[5], c.cr[0], c.state));
    assert_eq!((gpr, cr0, state), (0, 0xE0, RunState::Stopped));
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

fn command(on: &mut PoweredOn, dir: &CpcDirectory, line: &str) -> Result<String, String> {
    let mut cpc = Direct::new(on, dir);
    match execute(&mut cpc, dir, "default", line)? {
        Action::Continue(Some(m)) => Ok(m.to_string()),
        Action::Load(order) => Ok(load_by(&mut cpc, &order)?.0.to_string()),
        other => panic!("{line}: {other:?}"),
    }
}

#[test]
fn the_word_at_the_prompt_overrides_the_profile() {
    let (d, dir) = cpc("prompt");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    // `load clear`: the default profile, cleared.
    mark(&on);
    let m = command(&mut on, &dir, "load clear").unwrap();
    assert!(m.contains("load by profile default, clear"), "{m}");
    assert_eq!(on.machine.mem.read_u8(FAR).unwrap(), 0);
    // `load clear normal`: the profile says clear, the word normal.
    mark(&on);
    let m = command(&mut on, &dir, "load clear normal").unwrap();
    assert!(m.ends_with("load by profile clear"), "{m}");
    assert_eq!(on.machine.mem.read_u8(FAR).unwrap(), 0xAB);
    // `load clear` names the profile `clear` too, when the word is
    // second; a load by it without a word is a clear load.
    let m = command(&mut on, &dir, "load clear clear").unwrap();
    assert!(m.contains("load by profile clear, clear"), "{m}");
    mark(&on);
    let m = command(&mut on, &dir, "load default").unwrap();
    assert!(m.ends_with("load by profile default"), "{m}");
    assert_eq!(on.machine.mem.read_u8(FAR).unwrap(), 0xAB);
    // A second word that is no load type.
    let e = command(&mut on, &dir, "load default quick").unwrap_err();
    assert!(e.contains("the load type is clear or normal"), "{e}");
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// A device that counts its resets.
struct Resets(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl ferrite_ccw::Device for Resets {
    fn execute(&mut self, _command: u8, _data: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
        0
    }

    fn reset(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Each load is an I/O-system reset (GA22-7000-10, pp. 4-31, 4-34), from a
/// device or list-directed, normal or clear.
#[test]
fn each_load_resets_the_devices() {
    let (d, dir) = cpc("devices");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    on.machine.io().attach(
        0x0D0,
        ferrite_arch_s370::ChannelType::ByteMultiplexer,
        Box::new(Resets(count.clone())),
    );
    for profile in ["default", "clear", "printer", "printer-clear"] {
        let before = count.load(std::sync::atomic::Ordering::SeqCst);
        let _ = load(&mut on, &dir, &dir.load_profile(profile).unwrap());
        let after = count.load(std::sync::atomic::Ordering::SeqCst);
        assert!(after > before, "{profile}: no reset");
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// Where the CPU that signals the other runs, and where the other goes
/// when it is restarted: beyond what the list-directed IPL reads.
const SIGNALS: u16 = 0x900;
const RESTARTED: u16 = 0x980;

/// The CPU at `from` gives the other one, again and again, the orders
/// restart, start, external call and emergency signal of SIGNAL PROCESSOR;
/// the other runs too, and does so wherever a restart puts it.
fn signal(on: &PoweredOn, from: u16) {
    let m = &on.machine;
    let [hi, lo] = SIGNALS.to_be_bytes();
    let mut code = Vec::new();
    for order in [0x06, 0x04, 0x02, 0x03] {
        code.extend([0xAE, 0x13, 0x00, order]); // SIGP 1,3,order
    }
    code.extend([0x47, 0xF0, hi, lo]); // B SIGNALS
    m.mem.write(u64::from(SIGNALS), &code).unwrap();
    let [hi, lo] = RESTARTED.to_be_bytes();
    let branch = [0x47, 0xF0, hi, lo]; // B RESTARTED
    m.mem.write(u64::from(RESTARTED), &branch).unwrap();
    // The restart new PSW: BC mode, disabled.
    m.mem.write(0, &[0, 0, 0, 0, 0, 0, hi, lo]).unwrap();
    for (cpu, at) in [(1 - from, RESTARTED), (from, SIGNALS)] {
        m.with_cpu(cpu, move |c, _| {
            c.gpr[3] = u32::from(1 - from);
            // Out of the load state too, where a load failed before.
            c.reset(Reset::Cpu);
            c.psw = Psw::from_bytes(u64::from(at).to_be_bytes());
            c.start();
        });
    }
}

/// A system reset resets every CPU of the configuration (GA22-7000-10, pp.
/// 4-32 to 4-34), and so does the one of a load (p. 4-36). A CPU that has
/// been reset stays stopped and has no signal pending, also where another
/// CPU signaled it up to its own reset.
#[test]
fn no_cpu_starts_or_signals_one_that_is_reset() {
    let (d, dir) = cpc("signals");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    for round in 0..10 {
        for how in ["normal", "clear", "default", "clear load", "printer"] {
            for from in [0, 1] {
                signal(&on, from);
                let first = match how {
                    "normal" | "clear" => {
                        orders::reset(&mut on, how == "clear");
                        RunState::Stopped
                    }
                    "printer" => {
                        load(&mut on, &dir, &dir.load_profile(how).unwrap()).unwrap_err();
                        RunState::Load
                    }
                    _ => {
                        let profile = if how == "clear load" { "clear" } else { how };
                        load(&mut on, &dir, &dir.load_profile(profile).unwrap()).unwrap();
                        RunState::Operating
                    }
                };
                // An order left for a CPU is performed by then.
                std::thread::sleep(std::time::Duration::from_millis(1));
                for (cpu, state) in [(0, first), (1, RunState::Stopped)] {
                    let found = on.machine.with_cpu(cpu, |c, _| {
                        (c.state, c.external_call(), c.emergency_signals())
                    });
                    assert_eq!(
                        found,
                        (state, None, 0),
                        "CPU {cpu} after {how}, signals from CPU {from}, round {round}"
                    );
                }
            }
        }
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// A load that is refused for what its profile names, a device that is not
/// in the IOCDS, a file that is not there or one that goes beyond storage,
/// resets no CPU and clears
/// nothing, normal or clear.
#[test]
fn a_load_that_is_refused_changes_nothing() {
    let (d, dir) = cpc("refused");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    // The second file would begin at the end of the storage of 1 MiB.
    std::fs::write(d.join("beyond.txt"), "psw.bin 0x0\nmark.bin 0x100000\n").unwrap();
    signal(&on, 0);
    // Both CPUs loop, and neither restarts the other.
    on.machine.with_cpu(0, |c, _| {
        c.psw = Psw::from_bytes(u64::from(RESTARTED).to_be_bytes());
    });
    on.machine.mem.write(FAR, &[0xAB]).unwrap();
    let stopped_by = vec![None, Some(StoppedBy::Operator)];
    on.stopped_by.clone_from(&stopped_by);
    for clear in [false, true] {
        for (address, ldipl) in [
            (Some("0FF"), None),
            (None, Some("none.txt")),
            (None, Some("beyond.txt")),
        ] {
            let mut profile = dir.load_profile("printer").unwrap();
            profile.address = address.map(Into::into);
            profile.ldipl = ldipl.map(Into::into);
            profile.clear = clear;
            let e = load(&mut on, &dir, &profile).unwrap_err();
            let beyond = ldipl == Some("beyond.txt");
            assert_eq!(e.contains("beyond storage"), beyond, "{e}");
            for cpu in [0, 1] {
                let state = on.machine.with_cpu(cpu, |c, _| c.state);
                assert_eq!(state, RunState::Operating, "CPU {cpu}: {e}, clear {clear}");
            }
            assert_eq!(on.machine.mem.read_u8(FAR).unwrap(), 0xAB, "{e}");
            assert_eq!(on.stopped_by, stopped_by, "{e}");
        }
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// CPU 0 goes from the reset of a load to the load state (GA22-7000-10, p.
/// 4-33, CPU reset, item 6): the operator is not told that it stopped,
/// however the load is made.
#[test]
fn no_load_reports_cpu_0_stopped() {
    let (d, dir) = cpc("reports");
    let (reports, received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    // CPU 0's next report.
    let next = || loop {
        let input = received.recv_timeout(std::time::Duration::from_secs(10));
        if let Input::Cpu { cpu: 0, report } = input.expect("a report of CPU 0") {
            break report;
        }
    };
    let mut reader = dir.load_profile("printer").unwrap();
    reader.address = Some("00C".into());
    // A card with the PSW of a disabled wait, as the list-directed IPL's,
    // and a CCW that reads the next card to X'400'.
    let mut card = [0u8; 80];
    card[..8].copy_from_slice(&[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF]);
    card[8..16].copy_from_slice(&[0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x50]);
    for round in 0..20 {
        for (list, clear) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut profile = if list {
                dir.load_profile("default").unwrap()
            } else {
                place_deck(&mut on, 0x00C, vec![card, [0; 80]], true).unwrap();
                reader.clone()
            };
            profile.clear = clear;
            signal(&on, 0);
            // The reports of the time before the load.
            while next() != Report::Running {}
            load(&mut on, &dir, &profile).unwrap();
            loop {
                match next() {
                    Report::Ended(Ended::DisabledWait(_)) => break,
                    report => assert_eq!(
                        report,
                        Report::Running,
                        "round {round}, list-directed {list}, clear {clear}"
                    ),
                }
            }
        }
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}
