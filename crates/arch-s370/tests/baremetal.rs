//! Bare-metal test programs (`tests/baremetal/s370`, built with
//! `tools/asm/build.sh`): each is loaded by list-directed IPL and runs
//! until it enters a disabled wait. The code in the wait PSW tells the
//! result: X'AAAAAA' all tests passed, X'EEnnnn' test nnnn failed,
//! X'FFFFFF' an unexpected interruption. The result block at X'3000'
//! has the details.
//!
//! Every program must pass on Ferrite. With `FERRITE_ORACLE_ADDR` set,
//! each also runs on the oracle, which must end in the same PSW, general
//! registers and result block.

mod common;

use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{MAIN_SIZE, ORACLE_CPU_ID, oracle_state};
use ferrite_arch_s370::{ChannelType, Cpu, Psw, Reset, RunState, Step};
use ferrite_devices::dasd::{Dasd, IBM_3330};
use ferrite_devices::tape::Tape;
use ferrite_media::ckd::{CkdImage, Compression, Format, Header};
use ferrite_media::ldipl::{self, Region};
use ferrite_media::tape::{Block, TapeImage};
use ferrite_mem::MainStorage;
use ferrite_oracle::{Arch, Client, Recorded, StopReason};

/// The wait code of a program whose tests all passed.
const PASSED: u32 = 0xAA_AAAA;

/// The address and the length of the result block.
const RESULT: u64 = 0x3000;
const RESULT_LENGTH: usize = 80;

/// The list-directed IPL control files of the S/370 programs.
fn programs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/baremetal/s370/ipl");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| {
            let dir = e.unwrap().path();
            let name = dir.file_name().unwrap().to_owned();
            dir.join(name).with_extension("txt")
        })
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no programs in {}", dir.display());
    found
}

fn name(control: &Path) -> String {
    control.file_stem().unwrap().to_string_lossy().into_owned()
}

/// The I/O address of the 3330 (`tools/oracle/oracle.cnf`).
const DASD: u16 = 0x230;

/// The device header of a 3330 volume.
fn header() -> Header {
    Header {
        heads: 19,
        track_size: 13312,
        device_type: 0x30,
        serial: *b"000000000001",
    }
}

/// A 3330 volume of two cylinders with empty tracks, as made by
/// `dasdinit -r dasd.3330 3330 2`.
fn volume() -> Dasd<Cursor<Vec<u8>>> {
    let image = CkdImage::create(Cursor::new(Vec::new()), header(), 2).unwrap();
    Dasd::new(image, IBM_3330, (DASD & 7) as u8).unwrap()
}

/// The I/O address of the 3420 (`tools/oracle/oracle.cnf`).
const TAPE: u16 = 0x250;

/// An unlabeled tape, two tape marks, as made by `hetinit -d -n`.
fn tape() -> Tape<Cursor<Vec<u8>>> {
    let mut image = TapeImage::open(Cursor::new(Vec::new()));
    image.write(&Block::TapeMark).unwrap();
    image.write(&Block::TapeMark).unwrap();
    image.rewind();
    Tape::new(Some(image), false)
}

/// Storage with the program loaded and a CPU after list-directed IPL: an
/// initial CPU reset, then the PSW from location 0. The configuration
/// has the devices of the oracle that the programs use.
fn ipl(regions: &[Region]) -> (Cpu, MainStorage) {
    ipl_with(regions, volume())
}

/// As [`ipl`], with another 3330 volume.
fn ipl_with<F: Read + Write + Seek + Send + 'static>(
    regions: &[Region],
    volume: Dasd<F>,
) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(MAIN_SIZE);
    for r in regions {
        mem.write(r.address, &r.bytes).unwrap();
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.cpu_id = ORACLE_CPU_ID;
    // The oracle decrements the interval timer in real time (N2).
    cpu.interval_timer = false;
    cpu.psw = Psw::from_bytes(mem.read_u64(0).unwrap().to_be_bytes());
    cpu.io
        .attach(DASD, ChannelType::BlockMultiplexer, Box::new(volume));
    cpu.io
        .attach(TAPE, ChannelType::BlockMultiplexer, Box::new(tape()));
    (cpu, mem)
}

/// Runs a program on Ferrite until it waits.
fn run(name: &str, cpu: &mut Cpu, mem: &MainStorage) {
    for _ in 0..10_000_000 {
        match cpu.step(mem) {
            Step::Wait => return,
            Step::Unimplemented(what) => panic!("{name}: unimplemented: {what}"),
            Step::Stopped => panic!("{name}: the CPU stopped"),
            _ => {}
        }
    }
    panic!("{name}: no wait state");
}

/// The result block, explained.
fn explain(result: &[u8]) -> String {
    let word = |at: usize| u32::from_be_bytes(result[at..at + 4].try_into().unwrap());
    format!(
        "test {} (last begun {}), check at X'{:06X}': expected {:02X?}, actual {:02X?}; \
         unexpected interruption {} with old PSW {:02X?}, X'80'-X'97' {:02X?}",
        word(16),
        word(12),
        word(20),
        &result[24..32],
        &result[32..40],
        word(40),
        &result[48..56],
        &result[56..80],
    )
}

#[test]
fn programs_pass_on_ferrite() {
    for control in programs() {
        let name = name(&control);
        let regions = ldipl::load(&control).unwrap();
        let (mut cpu, mem) = ipl(&regions);
        run(&name, &mut cpu, &mem);
        let mut result = vec![0u8; RESULT_LENGTH];
        mem.read(RESULT, &mut result).unwrap();
        assert!(
            !cpu.psw.ec && cpu.psw.system_mask == 0
                || cpu.psw.ec && cpu.psw.system_mask & 0x03 == 0,
            "{name}: enabled wait"
        );
        assert_eq!(
            cpu.psw.address,
            PASSED,
            "{name}: wait code X'{:06X}': {}",
            cpu.psw.address,
            explain(&result)
        );
        eprintln!("{name}: passed");
    }
}

/// The DASD program passes on compressed volumes, CCKD and CCKD64, too.
#[test]
fn dasd_program_on_compressed_volumes() {
    let control = programs().into_iter().find(|c| name(c) == "dasd").unwrap();
    let regions = ldipl::load(&control).unwrap();
    for format in [Format::Compressed, Format::Compressed64] {
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            2,
            format,
            Compression::Zlib,
        )
        .unwrap();
        let volume = Dasd::new(image, IBM_3330, (DASD & 7) as u8).unwrap();
        let (mut cpu, mem) = ipl_with(&regions, volume);
        run("dasd", &mut cpu, &mem);
        let mut result = vec![0u8; RESULT_LENGTH];
        mem.read(RESULT, &mut result).unwrap();
        assert_eq!(
            cpu.psw.address,
            PASSED,
            "{format:?}: wait code X'{:06X}': {}",
            cpu.psw.address,
            explain(&result)
        );
    }
}

#[test]
fn programs_against_hercules() {
    let Ok(addr) = std::env::var("FERRITE_ORACLE_ADDR") else {
        eprintln!("FERRITE_ORACLE_ADDR not set; skipping");
        return;
    };
    // Live, recorded or replayed (D120).
    let recorded = Recorded::new("programs_against_hercules", &[]);
    let (mut oracle, info) = Client::open(&addr, &recorded).expect("connect to oracle");
    assert_eq!(info.main_size, MAIN_SIZE, "oracle main storage size");
    for control in programs() {
        let name = name(&control);
        let regions = ldipl::load(&control).unwrap();
        let (mut cpu, mem) = ipl(&regions);

        oracle.reset(Arch::S370, true).expect("reset");
        for r in &regions {
            oracle.load(r.address, &r.bytes).expect("load");
        }
        oracle.set_state(&oracle_state(&cpu)).expect("set state");
        let mut steps = 0;
        let r = loop {
            let r = oracle
                .step_through_wait(1_000_000, Duration::from_secs(30))
                .unwrap_or_else(|e| panic!("{name}, after {steps} steps: {e}"));
            steps += r.executed;
            match r.stop_reason {
                StopReason::CountReached if steps < 10_000_000 => continue,
                StopReason::WaitState => break r,
                other => panic!("{name}: oracle ended with {other:?} after {steps} steps"),
            }
        };
        let theirs = oracle
            .read_storage(RESULT, RESULT_LENGTH as u32)
            .expect("read storage");

        run(&name, &mut cpu, &mem);
        let mut ours = vec![0u8; RESULT_LENGTH];
        mem.read(RESULT, &mut ours).unwrap();
        let ferrite = oracle_state(&cpu);
        assert_eq!(
            ferrite.psw[..8],
            r.state.psw[..8],
            "{name}: wait PSW differs; oracle: {}",
            explain(&theirs)
        );
        assert_eq!(ferrite.gpr, r.state.gpr, "{name}: registers differ");
        assert_eq!(ours, theirs, "{name}: result block differs");
        eprintln!("{name}: identical after {steps} instructions");
    }
    oracle.bye().expect("bye");
}
