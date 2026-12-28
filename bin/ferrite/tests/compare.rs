//! The address-compare controls and the rate control at the console
//! (D218): `compare`, `rate`, `display trace`, the trace that
//! `dump` writes beside the storage, and `status`'s rate and test
//! indicator.

mod common;

use common::Scratch;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ferrite::console::{Action, Origin, execute, execute_as, load_by};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, power_on_reset};
use ferrite_arch_s370::RunState;
use ferrite_arch_s370::stepped::NotExecuted;
use ferrite_control::StoppedBy;
use ferrite_cpc::{Ended, Input};
use ferrite_se::config::CpcDirectory;

/// A CPC directory: one CPU, 1 MiB, a 2540 reader at X'00C', a 1403 at
/// X'00E', and the load
/// profile `default`, list-directed: the PSW at 0 points to X'200', where
/// MVI X'800',X'FF' and LPSW of a disabled wait with code X'AAAAAA'
/// follow.
fn cpc(name: &str) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("compare-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        b"name = \"COMPARE\"\nmodel = \"3033\"\nstorage = 1\n\n\
          [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n",
    );
    write(
        "emio.toml",
        b"[device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='COMPARE'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,3))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n",
    );
    write("profiles/load/default.toml", b"ldipl = \"prog.txt\"\n");
    write("prog.txt", b"psw.bin 0x0\ncode.bin 0x200\n");
    // BC mode, disabled, X'200'.
    write("psw.bin", &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
    let mut code = vec![0u8; 0x18];
    code[0..4].copy_from_slice(&[0x92, 0xFF, 0x08, 0x00]); // MVI X'800',X'FF'
    code[4..8].copy_from_slice(&[0x82, 0x00, 0x02, 0x10]); // LPSW X'210'
    code[0x10..0x18].copy_from_slice(&[0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA]);
    write("code.bin", &code);
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

/// A command at the prompt: its message, or why it was refused.
fn command(on: &mut PoweredOn, dir: &CpcDirectory, line: &str) -> Result<String, String> {
    let mut cpc = Direct::new(on, dir);
    match execute(&mut cpc, dir, "default", line)? {
        Action::Continue(Some(m)) => Ok(m.to_string()),
        Action::Load(order) => Ok(load_by(&mut cpc, &order)?.0.to_string()),
        other => panic!("{line}: {other:?}"),
    }
}

/// How CPU 0's run ends.
fn ended(on: &mut PoweredOn, inputs: &Receiver<Input>) -> Ended {
    on.machine.until_ended(inputs, 0)
}

#[test]
fn the_commands_of_the_compares() {
    let (d, dir) = cpc("commands");
    let (events, _inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    let mut run = |line: &str| command(&mut on, &dir, line);
    assert_eq!(run("compare").unwrap(), "FE0317I no compare is set");
    assert_eq!(
        run("compare instruction 200").unwrap(),
        "FE0317I compare 1: instruction 000200 logical, stop"
    );
    assert_eq!(
        run("COMPARE Store 800 absolute trace").unwrap(),
        "FE0317I compare 2: store 000800 absolute, trace"
    );
    // A channel's addresses are absolute (D218 Q3).
    assert_eq!(
        run("compare io 3000 stop all").unwrap(),
        "FE0317I compare 3: io 003000 absolute, stop all"
    );
    assert_eq!(
        run("compare any 10 real stop cpu 0").unwrap(),
        "FE0317I compare 4: any 000010 real, stop, CPU 0"
    );
    for (bad, why) in [
        ("compare instruction 201", "even"),
        ("compare io 3000 logical", "absolute"),
        ("compare fetch 1000000", "at most FFFFFF"),
        // The 3033's extended real addressing: 26 bits (D137).
        ("compare fetch 4000000 absolute", "at most 3FFFFFF"),
        ("compare fetch 10 cpu 1", "not a CPU address"),
        ("compare fetch 10 trace stop", "compare instruction|store"),
        ("compare fetch xyz", "not hexadecimal"),
        ("compare write 10", "compare instruction|store"),
        ("compare off 0", "1 to 8"),
        ("compare off 5", "no compare 5"),
        ("compare off 1 2", "compare instruction|store"),
    ] {
        let e = run(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let list = run("compare").unwrap();
    assert!(
        list.starts_with("FE0317I compare 1: instruction 000200 logical, stop; 0 matches\n"),
        "{list}"
    );
    assert!(list.contains("compare 4: any 000010 real, stop, CPU 0; 0 matches"));
    assert_eq!(run("compare off 3").unwrap(), "FE0317I compare 3 ended");
    // The number freed is the next one's.
    assert_eq!(
        run("compare fetch 10").unwrap(),
        "FE0317I compare 3: fetch 000010 logical, stop"
    );
    for n in 5..=8 {
        assert!(
            run("compare fetch 10")
                .unwrap()
                .contains(&format!("compare {n}:"))
        );
    }
    assert!(
        run("compare fetch 10")
            .unwrap_err()
            .contains("8 compares already")
    );
    // The test indicator: on while a compare names the CPU (D218 Q8).
    assert!(
        run("status")
            .unwrap()
            .contains("CPU 0 Stopped, PSW 00000000 00000000, rate process, test;")
    );
    assert_eq!(
        run("compare off all").unwrap(),
        "FE0317I every compare ended"
    );
    assert_eq!(run("compare off").unwrap(), "FE0317I every compare ended");
    assert!(run("status").unwrap().contains(", rate process;"));
    // The rate control (D218 Q6), and its test indicator.
    assert_eq!(
        run("rate step").unwrap(),
        "FE0318I rate control at instruction step"
    );
    assert!(
        run("status")
            .unwrap()
            .contains(", rate instruction step, test;")
    );
    assert_eq!(
        run("rate process cpu 0").unwrap(),
        "FE0318I rate control at process"
    );
    for bad in ["rate", "rate fast", "rate step cpu 1", "rate step cpu"] {
        assert!(run(bad).is_err(), "{bad}");
    }
    assert_eq!(run("display trace").unwrap(), "FE0306I the trace is empty");
    assert!(run("display trace 0").is_err());
    // DIAGNOSE X'008' may not give them; display trace it may (D218 Q7).
    for refused in ["compare", "compare instruction 200", "rate step"] {
        let m = execute_as(
            &mut Direct::new(&mut on, &dir),
            &dir,
            "default",
            refused,
            Origin::Program,
        )
        .unwrap();
        assert!(
            matches!(&m, Action::Continue(Some(m)) if m.id() == "FE0310E"),
            "{refused}: {m:?}"
        );
    }
    let m = execute_as(
        &mut Direct::new(&mut on, &dir),
        &dir,
        "default",
        "display trace",
        Origin::Program,
    )
    .unwrap();
    assert!(matches!(&m, Action::Continue(Some(m)) if m.id() == "FE0306I"));
    // Without entries, the dump writes no trace.
    let m = command(&mut on, &dir, "dump x").unwrap();
    assert!(m.ends_with(", x.keys, x.txt"), "{m}");
    assert!(!d.join("x.trace").exists());
}

#[test]
fn a_compare_traces_and_stops_and_the_dump_keeps_the_trace() {
    let (d, dir) = cpc("run");
    let (events, inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    // Set before the load, kept over its reset (D218 Q7).
    command(&mut on, &dir, "compare instruction 200 trace").unwrap();
    command(&mut on, &dir, "compare instruction 204").unwrap();
    command(&mut on, &dir, "load").unwrap();
    // Stopped before the LPSW, after the MVI.
    assert_eq!(ended(&mut on, &inputs), Ended::Stopped);
    let (state, address) = on.machine.with_cpu(0, |c, _| (c.state, c.psw.address));
    assert_eq!((state, address), (RunState::Stopped, 0x204));
    assert_eq!(on.machine.mem.read_u8(0x800).unwrap(), 0xFF);
    let trace = command(&mut on, &dir, "display trace").unwrap();
    assert!(
        trace.contains(" compare 1 CPU 0 instruction 000200 PSW 00000000 00000200 GPR 00000000 "),
        "{trace}"
    );
    assert_eq!(trace.lines().count(), 1, "{trace}");
    let list = command(&mut on, &dir, "compare").unwrap();
    assert!(
        list.contains("compare 1: instruction 000200 logical, trace; 1 match\n"),
        "{list}"
    );
    assert!(
        list.ends_with("compare 2: instruction 000204 logical, stop; 1 match"),
        "{list}"
    );
    // The next start executes the matched instruction (D218 Q5).
    command(&mut on, &dir, "start").unwrap();
    match ended(&mut on, &inputs) {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
    // The dump writes the trace beside the storage.
    let m = command(&mut on, &dir, "dump d").unwrap();
    assert!(m.ends_with(", d.keys, d.txt, d.trace (1 entry)"), "{m}");
    let text = std::fs::read_to_string(d.join("d.trace")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("FERRITE TRACE 1"));
    assert!(lines.next().unwrap().starts_with("# "));
    assert!(lines.next().unwrap().contains(" CPU 0 instruction 000200 "));
    assert_eq!(lines.next(), None);
    // The trace outlives its compares, and the load (D218 Q7).
    command(&mut on, &dir, "compare off").unwrap();
    command(&mut on, &dir, "load").unwrap();
    // The load's reset may stop the CPU first.
    let waits = (0..2).any(|_| matches!(ended(&mut on, &inputs), Ended::DisabledWait(_)));
    assert!(waits);
    let m = command(&mut on, &dir, "dump e").unwrap();
    assert!(m.ends_with(", e.keys, e.txt, e.trace (1 entry)"), "{m}");
}

#[test]
fn start_at_instruction_step_keeps_the_cpu_the_operators() {
    let (_d, dir) = cpc("step");
    let (events, _inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    command(&mut on, &dir, "rate step").unwrap();
    command(&mut on, &dir, "start").unwrap();
    // The next start without an address takes it again.
    assert_eq!(on.stopped_by, [Some(StoppedBy::Step)]);
    command(&mut on, &dir, "rate process").unwrap();
    command(&mut on, &dir, "start").unwrap();
    assert_eq!(on.stopped_by, [None]);
}

/// `status`'s steps are the instructions the CPU executed (D220's
/// `instructions`): none for an instruction compare's stop before its
/// instruction, one for a start at instruction step, none for a start
/// that finds the CPU in the wait state.
#[test]
fn the_steps_are_the_instructions_executed() {
    let (_d, dir) = cpc("count");
    let (events, inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events).unwrap();
    let steps = |on: &mut PoweredOn| {
        let status = command(on, &dir, "status").unwrap();
        assert_eq!(on.machine.instructions(0), on.machine.steps(), "{status}");
        status.rsplit("; ").next().unwrap().to_string()
    };
    command(&mut on, &dir, "compare instruction 204").unwrap();
    command(&mut on, &dir, "load").unwrap();
    // The MVI, and the stop before the LPSW.
    assert_eq!(ended(&mut on, &inputs), Ended::Stopped);
    assert_eq!(steps(&mut on), "1 steps");
    command(&mut on, &dir, "compare off").unwrap();
    command(&mut on, &dir, "rate step").unwrap();
    // The LPSW, which loads the disabled wait.
    command(&mut on, &dir, "start").unwrap();
    let Ended::Stepped(step) = ended(&mut on, &inputs) else {
        panic!("no step")
    };
    assert_eq!(step.executed[0].address, 0x204);
    assert_eq!(on.machine.with_cpu(0, |c, _| c.psw.address), 0xAA_AAAA);
    assert_eq!(steps(&mut on), "2 steps");
    // In the wait state a start executes nothing, and the CPU stops as it
    // was; the end of the step is reported all the same (D263).
    command(&mut on, &dir, "start").unwrap();
    let Ended::Stepped(step) = ended(&mut on, &inputs) else {
        panic!("no step")
    };
    assert_eq!(step.none, Some(NotExecuted::Wait));
    // What asks after a start finds its step done, also where both came
    // before the CPU's thread looked.
    let held = on.machine.queue(
        0,
        |_, _| std::thread::sleep(Duration::from_millis(50)),
        || {},
    );
    let started = on.machine.queue(0, |c, _| c.start(), || {});
    let state = on.machine.with_cpu(0, |c, _| c.state);
    assert_eq!(state, RunState::Stopped);
    let end = Instant::now() + Duration::from_secs(10);
    assert!(held.within(end).is_some() && started.within(end).is_some());
    assert_eq!(steps(&mut on), "2 steps");
}

/// The first line from `from` on that holds `text`, waited for.
fn expect(received: &Receiver<String>, seen: &mut Vec<String>, from: usize, text: &str) -> usize {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(k) = seen[from..].iter().position(|l| l.contains(text)) {
            return from + k;
        }
        match received.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => seen.push(line),
            Err(_) => assert!(Instant::now() < end, "{text:?} not shown: {seen:#?}"),
        }
    }
}

/// In `ferrite run`: an io compare on the printer's data stops the CPU at
/// the end of its START I/O, with FE0237I and no FE0211I beside it; the
/// state line and `status` show the test indicator; `start` without an
/// address starts the CPU again (D218 Q4, Q5, Q8).
#[test]
fn an_io_compare_stops_the_cpu_in_a_run() {
    let d = common::directory("compare-io-run");
    common::cpc(&d);
    let (mut child, received) = common::start_with(&d, &["--no-load"]);
    let mut stdin = child.stdin.take().unwrap();
    let mut command = |line: &str| {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    };
    let mut seen = Vec::new();
    expect(&received, &mut seen, 0, "FE0204I");
    // The printer's data, "READY" at X'A10', and its CCW at X'A00'.
    command("compare io a12");
    command("compare io a00 trace");
    command("load");
    let at = expect(&received, &mut seen, 0, "FE0237I");
    assert!(
        seen[at].ends_with(
            "FE0237I compare 1: io-write by device 00E at 000A12 absolute; the CPU stops"
        ),
        "{seen:#?}"
    );
    command("status");
    let status = expect(&received, &mut seen, at, "FE0304I");
    // Stopped after SIO X'00E', before the branch.
    assert!(
        seen[status].contains("CPU 0 Stopped, PSW ")
            && seen[status].contains("080E, rate process, test;"),
        "{seen:#?}"
    );
    command("display trace");
    let trace = expect(&received, &mut seen, status, "FE0306I");
    assert!(
        seen[trace].contains(" compare 2 device 00E ccw 000A00"),
        "{seen:#?}"
    );
    // The stop was the compare's: no FE0211I beside FE0237I.
    assert!(!seen.iter().any(|l| l.contains("FE0211I")), "{seen:#?}");
    command("start");
    let started = expect(&received, &mut seen, trace, "FE0301I");
    command("compare off");
    command("status");
    let status = expect(&received, &mut seen, started, "FE0304I");
    assert!(
        seen[status].contains("CPU 0 Operating, PSW ")
            && seen[status].contains("080E, rate process;"),
        "{seen:#?}"
    );
    command("quit force");
    let end = common::ended(&mut child, &seen);
    assert!(end.success(), "{end:?}: {seen:#?}");
}
