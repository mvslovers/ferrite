//! The operator's commands on the example CPC `examples/cpc/echo`.

use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::console::{Action, Origin, execute, execute_as};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, hash_seed, host_seed, power_on_reset};
use ferrite_arch_s370::RunState;
use ferrite_se::config::CpcDirectory;

#[test]
fn commands() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/cpc/echo");
    let dir = CpcDirectory::open(&path).unwrap();
    let (reports, _received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    let mut run = |line: &str| execute(&mut Direct::new(&mut on, &dir), &dir, "default", line);
    assert!(
        matches!(run("status"), Ok(Action::Continue(Some(m))) if m.text.starts_with("CPU ") && m.id() == "FE0304I")
    );
    // The service element carries out the load (D185).
    assert!(matches!(run("load"), Ok(Action::Load(o)) if o.name == "default" && !o.noscript));
    assert!(
        matches!(run("load noscript stop"), Ok(Action::Load(o)) if o.noscript && o.profile.stop)
    );
    assert!(matches!(run("help"), Ok(Action::Continue(Some(_)))));
    assert_eq!(run(""), Ok(Action::Continue(None)));
    assert_eq!(run("quit"), Ok(Action::Quit { force: false }));
    assert_eq!(run("quit force"), Ok(Action::Quit { force: true }));
    assert_eq!(run("QUIT Force"), Ok(Action::Quit { force: true }));
    assert!(run("quit now").is_err());
    for bad in [
        "bogus",
        "reset",
        "reset hard",
        "mount 00E x",
        "mount XYZ x",
        "unmount 00C",
    ] {
        assert!(run(bad).is_err(), "{bad}");
    }
    // A deck into the reader's hopper, relative to the CPC directory.
    let m = run("mount 00C README.md").unwrap();
    assert!(
        matches!(m, Action::Continue(Some(t)) if t.text.contains("cards in the hopper of 00C"))
    );
    // No integrated console in this CPC.
    assert!(run("/d a,l").is_err());
    // `sh` is off without [diag8] shell; a script that is not there.
    assert!(matches!(run("sh echo x"), Ok(Action::Continue(Some(m))) if m.id() == "FE0314E"));
    assert!(run("script no-such-file").is_err());
    // The clear reset sets the floating-point registers to zero, all
    // sixteen (SA22-7201-08, Figure 4-8), whether or not the facility
    // of the additional ones is installed.
    on.machine.with_cpu(0, |cpu, _| {
        for r in 0..16 {
            cpu.set_fp_reg(r, u64::MAX);
        }
    });
    // The wrapping keys of the message-security-assist extension 3: the
    // host's at the power-on reset, not the fixed ones of a configuration
    // given none; a normal reset leaves them, a clear reset makes new ones
    // (D110).
    let keys = on.machine.configuration().wrapping_keys();
    let fixed = ferrite_arch_s370::mp::Configuration::new(1).wrapping_keys();
    assert_ne!(keys, fixed);
    execute(
        &mut Direct::new(&mut on, &dir),
        &dir,
        "default",
        "reset normal",
    )
    .unwrap();
    assert_eq!(on.machine.configuration().wrapping_keys(), keys);
    execute(
        &mut Direct::new(&mut on, &dir),
        &dir,
        "default",
        "reset clear",
    )
    .unwrap();
    assert_ne!(on.machine.configuration().wrapping_keys(), keys);
    let (state, registers) = on.machine.with_cpu(0, |cpu, _| {
        (
            cpu.state,
            (0..16).map(|r| cpu.fp_reg(r)).collect::<Vec<_>>(),
        )
    });
    assert_eq!(registers, [0; 16]);
    assert_eq!(state, RunState::Stopped);
    assert_eq!(on.machine.mem.read_u64(0).unwrap(), 0);
    the_program_may_not_control_the_machine(&mut on, &dir);
}

/// What DIAGNOSE X'008' may not give: the commands that control the
/// machine, and paths that are not relative or leave the
/// CPC directory.
fn the_program_may_not_control_the_machine(on: &mut PoweredOn, dir: &CpcDirectory) {
    let mut program = |line: &str| {
        execute_as(
            &mut Direct::new(on, dir),
            dir,
            "default",
            line,
            Origin::Program,
        )
    };
    for refused in [
        "quit",
        "QUIT",
        "load",
        "reset clear",
        "restart",
        "start",
        "stop 0",
        "interrupt",
        "s",
        "S 0",
        "c i 200",
        "a s a 200 00",
        "aa 200 00",
        "ar 200 00",
        "av 200 00",
        "mount 00C /etc/passwd",
        "mount 00C ../README.md",
        "dump d/../../x",
        "script /tmp/x",
    ] {
        assert!(
            matches!(program(refused), Ok(Action::Continue(Some(m))) if m.id() == "FE0310E"),
            "{refused}"
        );
    }
    // Relative paths inside, and the other commands, are the program's.
    assert!(
        matches!(program("mount 00C ./README.md"), Ok(Action::Continue(Some(m))) if m.id() == "FE0401I")
    );
    assert!(matches!(program("status"), Ok(Action::Continue(Some(m))) if m.id() == "FE0304I"));
    let state = on.machine.with_cpu(0, |cpu, _| cpu.state);
    assert_eq!(state, RunState::Stopped);
}

#[test]
fn the_seeds_of_the_wrapping_keys() {
    // The host's randomness differs from one power-on reset to the next;
    // so does the fallback, whose four parts are hashed apart.
    assert_ne!(host_seed(), host_seed());
    let (a, b) = (hash_seed(), hash_seed());
    assert_ne!(a, b);
    let parts = a.as_chunks::<8>().0;
    for i in 0..4 {
        for j in i + 1..4 {
            assert_ne!(parts[i], parts[j]);
        }
    }
}
