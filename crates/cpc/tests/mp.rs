//! Two CPUs of the real-time machine, each on its thread (D51): CPU 1 is
//! stopped after power-on, as MVS finds a second CPU, until CPU 0
//! restarts it with SIGNAL PROCESSOR; it sets a flag in storage that CPU
//! 0 waits for, and each ends in a disabled wait of its own.

use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{Answer, Psw, RateControl, RunState};
use ferrite_cpc::{Ended, Input, Machine, Report, Request, host_tod};
use ferrite_mem::MainStorage;

#[test]
fn cpu_0_restarts_cpu_1() {
    let mem = MainStorage::new(64 * 1024);
    let program: &[(u64, &[u8])] = &[
        (
            0x800,
            &[
                0xD2, 0x07, 0x00, 0x00, 0x0F, 0x00, // MVC   0(8),X'F00'    restart new PSW
                0x41, 0x30, 0x00, 0x01, //             LA    3,1            CPU 1
                0xAE, 0x23, 0x00, 0x06, //             SIGP  2,3,X'06'      restart
                0x95, 0x01, 0x0F, 0x10, //             CLI   X'F10',1       CPU 1 has run?
                0x47, 0x70, 0x08, 0x0E, //             BC    7,X'80E'
                0x82, 0x00, 0x0F, 0x08, //             LPSW  X'F08'         wait AAAAAA
            ],
        ),
        (
            0x900,
            &[
                0x92, 0x01, 0x0F, 0x10, //             MVI   X'F10',1
                0x82, 0x00, 0x0F, 0x18, //             LPSW  X'F18'         wait BBBBBB
            ],
        ),
        (0xF00, &[0, 0, 0, 0, 0, 0, 0x09, 0x00]),
        (0xF08, &[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]),
        (0xF18, &[0, 0x02, 0, 0, 0, 0xBB, 0xBB, 0xBB]),
    ];
    for (address, bytes) in program {
        mem.write(*address, bytes).unwrap();
    }
    let (reports, received) = channel();
    // A watch: after ten seconds, an input that ends the test.
    let watch = reports.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(10));
        let _ = watch.send(Input::Operator("too late".into()));
    });
    let mut m = Machine::new(
        2,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        mem,
        reports,
    );
    m.with_cpu(0, |cpu, _| {
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
        cpu.state = RunState::Operating;
    });
    let mut waits = [None, None];
    while waits.iter().any(Option::is_none) {
        match m.next(&received, &[true, true]) {
            Some(Request::Cpu {
                cpu,
                report: Report::Ended(Ended::DisabledWait(psw)),
            }) => waits[usize::from(cpu)] = Some(psw.address),
            Some(Request::Command(_)) => panic!("the CPUs did not end: {waits:?}"),
            _ => {}
        }
    }
    assert_eq!(waits, [Some(0xAA_AAAA), Some(0xBB_BBBB)]);
}

/// The storage of a machine of one CPU is written by one thread, that
/// CPU's: its writes need no barrier before their look at the marks of
/// code. With two CPUs they do, or a CPU keeps an instruction as it was
/// before the other stored into it.
#[test]
fn storage_written_by_the_threads_of_the_cpus() {
    for (cpus, one) in [(1, true), (2, false), (4, false)] {
        let (reports, _received) = channel();
        let m = Machine::new(
            cpus,
            0,
            ferrite_arch_s370::S370_STANDARD_FACILITIES,
            host_tod(),
            MainStorage::new(64 * 1024),
            reports,
        );
        assert_eq!(m.paused(|_, mem| mem.has_one_writer()), one, "{cpus} CPUs");
    }
}

/// A CPU that is running says so to the others, which wait for it when
/// the host holds its thread up (D96); one whose thread ends with the
/// machine says that it is not, or a CPU that is still in its last run
/// would wait for it, for the longest wait there is.
#[test]
fn the_cpus_of_a_machine_that_ended_are_not_running() {
    let mem = MainStorage::new(64 * 1024);
    // B X'800'
    mem.write(0x800, &[0x47, 0xF0, 0x08, 0x00]).unwrap();
    let (reports, _received) = channel();
    let mut m = Machine::new(
        2,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        mem,
        reports,
    );
    let config = m.configuration().clone();
    assert!(!config.is_running(0) && !config.is_running(1));
    for cpu in 0..2 {
        m.with_cpu(cpu, |cpu, _| {
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
            cpu.state = RunState::Operating;
        });
    }
    let began = std::time::Instant::now();
    while !(config.is_running(0) && config.is_running(1)) {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "the CPUs do not run"
        );
        thread::sleep(Duration::from_millis(1));
    }
    m.stop();
    assert!(!config.is_running(0) && !config.is_running(1));
}

/// A CPU whose thread rests is not running for the others, whatever its
/// state: here it is operating and not in the wait state, and awaits
/// the service element's answer to DIAGNOSE X'008' (D96).
#[test]
fn a_cpu_that_awaits_an_answer_is_not_running() {
    let mem = MainStorage::new(64 * 1024);
    // BCT 2,X'800', which takes a while, and DIAG 3,4,8 of "HELP".
    mem.write(0x800, &[0x46, 0x20, 0x08, 0x00, 0x83, 0x34, 0x00, 0x08])
        .unwrap();
    mem.write(0x900, &[0xC8, 0xC5, 0xD3, 0xD7]).unwrap();
    let mut facilities = ferrite_arch_s370::S370_STANDARD_FACILITIES;
    let diag8 = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .find(|f| f.id == "diag8")
        .unwrap();
    facilities.insert(diag8.index);
    let (reports, received) = channel();
    let watch = reports.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(20));
        let _ = watch.send(Input::Operator("too late".into()));
    });
    let mut m = Machine::new(2, 0, facilities, host_tod(), mem, reports);
    let config = m.configuration().clone();
    m.with_cpu(0, |cpu, _| {
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x08, 0x00]);
        cpu.gpr[2] = 100_000_000;
        cpu.gpr[3] = 0x900;
        cpu.gpr[4] = 4;
        cpu.state = RunState::Operating;
    });
    let began = std::time::Instant::now();
    while !config.is_running(0) {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "CPU 0 does not run"
        );
        thread::sleep(Duration::from_micros(100));
    }
    loop {
        match m.next(&received, &[true, true]) {
            Some(Request::Diagnose { cpu: 0, .. }) => break,
            Some(Request::Command(_)) => panic!("no DIAGNOSE"),
            _ => {}
        }
    }
    let began = std::time::Instant::now();
    while config.is_running(0) {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "CPU 0 is running"
        );
        thread::sleep(Duration::from_micros(100));
    }
}

/// What every CPU carries out at once finds none of them running: a
/// counter that CPU 0 counts up in storage has one value for CPU 0 and for
/// CPU 1, though CPU 1 is late with its look; and CPU 0 counts on after it.
#[test]
fn no_cpu_runs_while_all_carry_out_one_thing() {
    const COUNTER: u64 = 0xF20;
    let mem = MainStorage::new(64 * 1024);
    let program = [
        0x58, 0x10, 0x0F, 0x20, //             L     1,X'F20'
        0x41, 0x11, 0x00, 0x01, //             LA    1,1(1)
        0x50, 0x10, 0x0F, 0x20, //             ST    1,X'F20'
        0x47, 0xF0, 0x08, 0x00, //             B     X'800'
    ];
    mem.write(0x800, &program).unwrap();
    let (reports, _received) = channel();
    let m = Machine::new(
        2,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        mem,
        reports,
    );
    m.with_cpu(0, |cpu, _| {
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
        cpu.start();
    });
    for round in 0..20 {
        let (seen, looks) = channel();
        m.with_all_cpus(move |cpu, mem| {
            if cpu.cpu_address == 1 {
                thread::sleep(Duration::from_millis(5));
            }
            let _ = seen.send(mem.read_u32(COUNTER).unwrap());
        });
        let looks: Vec<u32> = looks.iter().collect();
        assert_eq!(looks.len(), 2, "round {round}");
        assert_eq!(looks[0], looks[1], "round {round}");
        let last = looks[0];
        let until = Instant::now() + Duration::from_secs(10);
        while m.mem.read_u32(COUNTER).unwrap() == last {
            assert!(
                Instant::now() < until,
                "round {round}: CPU 0 does not go on"
            );
            thread::sleep(Duration::from_micros(100));
        }
    }
}

/// A CPU that another one starts, whose first instruction is DIAGNOSE
/// X'008', asks the service element as any other: at the process position
/// and at instruction step, where it stops with the answer.
#[test]
fn a_cpu_started_by_another_at_diagnose_8_asks_the_service_element() {
    for rate in [RateControl::Process, RateControl::InstructionStep] {
        let mem = MainStorage::new(64 * 1024);
        // LA 3,1; SIGP 2,3,X'04' (start); a disabled wait.
        mem.write(
            0x800,
            &[
                0x41, 0x30, 0x00, 0x01, 0xAE, 0x23, 0x00, 0x04, 0x82, 0x00, 0x0F, 0x08,
            ],
        )
        .unwrap();
        // DIAG 3,4,8 of "HELP", and BC 15 to itself.
        mem.write(0x900, &[0x83, 0x34, 0x00, 0x08, 0x47, 0xF0, 0x09, 0x04])
            .unwrap();
        mem.write(0xA00, &[0xC8, 0xC5, 0xD3, 0xD7]).unwrap();
        mem.write(0xF08, &[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA])
            .unwrap();
        let mut facilities = ferrite_arch_s370::S370_STANDARD_FACILITIES;
        let diag8 = ferrite_arch_s370::S370_FACILITIES
            .iter()
            .find(|f| f.id == "diag8")
            .unwrap();
        facilities.insert(diag8.index);
        let (reports, received) = channel();
        let watch = reports.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(10));
            let _ = watch.send(Input::Operator("too late".into()));
        });
        let mut m = Machine::new(2, 0, facilities, host_tod(), mem, reports);
        m.configuration().set_rate(Some(1), rate).unwrap();
        m.with_cpu(1, |cpu, _| {
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x09, 0x00]);
            cpu.gpr[3] = 0xA00;
            cpu.gpr[4] = 4;
        });
        m.with_cpu(0, |cpu, _| {
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
            cpu.state = RunState::Operating;
        });
        let id = loop {
            match m.next(&received, &[true, true]) {
                Some(Request::Diagnose { cpu: 1, request }) => break request.id,
                Some(Request::Command(_)) => panic!("{rate:?}: no DIAGNOSE"),
                _ => {}
            }
        };
        // While it waits the CPU still carries out jobs.
        assert!(m.with_cpu(1, |cpu, _| cpu.awaits_answer()));
        m.answer(1, id, Answer::default());
        let (state, address) = m.with_cpu(1, |cpu, _| (cpu.state, cpu.psw.address));
        assert_eq!(address, 0x904, "{rate:?}");
        let expected = match rate {
            RateControl::Process => RunState::Operating,
            RateControl::InstructionStep => RunState::Stopped,
        };
        assert_eq!(state, expected, "{rate:?}");
    }
}
