//! A standalone program loaded by initial program load from a 3330 volume
//! and from a tape, on Ferrite alone: the first record holds the PSW and
//! a CCW that reads the next one, the bare-metal test program "psw"
//! (`tests/baremetal/s370`), to location 0.

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ferrite_arch_s370::{ChannelType, Cpu, Step};
use ferrite_ccw::{DataTransfer, Device};
use ferrite_devices::dasd::{Dasd, IBM_3330};
use ferrite_devices::tape::Tape;
use ferrite_media::ckd::{CkdImage, Header, Record, Track};
use ferrite_media::ldipl;
use ferrite_media::tape::{Block, TapeImage};
use ferrite_mem::MainStorage;

/// The I/O address of the disk drive.
const DRIVE: u16 = 0x230;

/// The I/O address of the tape drive.
const TAPE: u16 = 0x250;

/// The bare-metal program "psw", an image to load at location 0.
fn program() -> Vec<u8> {
    let control =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/baremetal/s370/ipl/psw/psw.txt");
    let regions = ldipl::load(&control).unwrap();
    assert_eq!((regions.len(), regions[0].address), (1, 0));
    regions.into_iter().next().unwrap().bytes
}

/// The first record: the PSW of the program, then a read of `command`
/// for the next record to location 0 with SLI.
fn ipl_record(program: &[u8], command: u8) -> Vec<u8> {
    let mut first = program[..8].to_vec();
    let [c0, c1] = (program.len() as u16).to_be_bytes();
    first.extend_from_slice(&[command, 0, 0, 0, 0x20, 0, c0, c1]);
    first.extend_from_slice(&[0; 8]);
    first
}

/// Runs the loaded program to its end.
fn run_to_end(cpu: &mut Cpu, mem: &MainStorage) {
    for _ in 0..100_000 {
        if cpu.step(mem) == Step::Wait {
            break;
        }
    }
    assert!(cpu.psw.wait);
    assert_eq!(cpu.psw.address, 0xAA_AAAA, "the program's tests failed");
}

/// A 3330 volume of one cylinder whose first track holds the IPL
/// records for `program`, an image to load at location 0.
fn volume(program: &[u8]) -> CkdImage<Cursor<Vec<u8>>> {
    let header = Header {
        heads: 19,
        track_size: 13312,
        device_type: 0x30,
        serial: *b"000000000001",
    };
    let mut image = CkdImage::create(Cursor::new(Vec::new()), header, 1).unwrap();
    // IPL1: the PSW of the program, then READ DATA of R2.
    let ipl1 = ipl_record(program, 0x06);
    let record = |r: u8, key: &[u8], data: Vec<u8>| Record {
        overflow: false,
        cylinder: 0,
        head: 0,
        record: r,
        key: key.to_vec(),
        data,
    };
    let mut track = Track::empty(0, 0);
    track.records.push(record(1, b"\xC9\xD7\xD3\xF1", ipl1)); // IPL1
    track
        .records
        .push(record(2, b"\xC9\xD7\xD3\xF2", program.to_vec())); // IPL2
    image
        .write_track(0, 0, &track.to_bytes(13312).unwrap())
        .unwrap();
    image
}

#[test]
fn a_program_ipls_from_a_3330() {
    let program = &program();

    let mem = MainStorage::new(1024 * 1024);
    let mut cpu = Cpu::new();
    let dasd = Dasd::new(volume(program), IBM_3330, 0).unwrap();
    cpu.io
        .attach(DRIVE, ChannelType::BlockMultiplexer, Box::new(dasd));
    cpu.ipl(&mem, DRIVE).unwrap();
    // The program is in storage, the IPL PSW loaded, the device address
    // stored at 2-3 (BC mode).
    let mut loaded = vec![0u8; program.len()];
    mem.read(0, &mut loaded).unwrap();
    assert_eq!(loaded[0x400..], program[0x400..]);
    assert_eq!(mem.read_u16(2).unwrap(), DRIVE);
    run_to_end(&mut cpu, &mem);
}

/// An IPL PSW with bit 16 one in the EC mode ends the load with an error
/// without dual address space: the loading sequence is not completed
/// (GA22-7000-10, p. 6-9). With the facility it is loaded.
#[test]
fn an_ipl_psw_in_the_secondary_space_mode_needs_dual_address_space() {
    let mut program = program();
    program[..8].copy_from_slice(&[0x00, 0x08, 0x80, 0, 0, 0, 0x04, 0]);
    let mut without = ferrite_arch_s370::S370_STANDARD_FACILITIES;
    let das = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .find(|f| f.id == "dual-address-space")
        .unwrap();
    without.remove(das.index);
    for (facilities, loaded) in [
        (ferrite_arch_s370::S370_STANDARD_FACILITIES, true),
        (without, false),
    ] {
        let mem = MainStorage::new(1024 * 1024);
        let mut cpu = Cpu::new();
        cpu.facilities = facilities;
        let dasd = Dasd::new(volume(&program), IBM_3330, 0).unwrap();
        cpu.io
            .attach(DRIVE, ChannelType::BlockMultiplexer, Box::new(dasd));
        let result = cpu.ipl(&mem, DRIVE);
        if loaded {
            result.unwrap();
            assert!(cpu.psw.space_control);
        } else {
            assert_eq!(result.unwrap_err(), ferrite_arch_s370::IplError::InvalidPsw);
        }
    }
}

/// A drive that keeps the time base each of its programs starts at
/// (D232 Q10).
struct Started<D> {
    device: D,
    starts: Arc<Mutex<Vec<Option<u64>>>>,
}

impl<D: Device> Device for Started<D> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.device.execute(command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.device.deferred()
    }

    fn chain_end(&mut self) {
        self.device.chain_end();
    }

    fn started(&mut self, now: Option<u64>) {
        self.starts.lock().unwrap().push(now);
        self.device.started(now);
    }

    fn elapsed(&mut self) -> u64 {
        self.device.elapsed()
    }

    fn reset(&mut self) {
        self.device.reset();
    }
}

/// The load starts the drive at the CPU's time base while the disks
/// rotate (D232 Q1 (b), Q10), and without one by default; the rotating
/// 3330 waits for its index point and loads the program as the static
/// one does.
#[test]
fn a_program_ipls_from_a_rotating_3330() {
    let program = &program();
    let base = 0x1234_5000;
    for rotate in [false, true] {
        let mem = MainStorage::new(1024 * 1024);
        let mut cpu = Cpu::new();
        if rotate {
            cpu.io.rotate();
        }
        let starts = Arc::new(Mutex::new(Vec::new()));
        let device = Dasd::new(volume(program), IBM_3330, 0).unwrap();
        cpu.io.attach(
            DRIVE,
            ChannelType::BlockMultiplexer,
            Box::new(Started {
                device,
                starts: Arc::clone(&starts),
            }),
        );
        cpu.tod.base = base;
        cpu.ipl(&mem, DRIVE).unwrap();
        assert_eq!(
            *starts.lock().unwrap(),
            [rotate.then_some(base)],
            "{rotate}"
        );
        let mut loaded = vec![0u8; program.len()];
        mem.read(0, &mut loaded).unwrap();
        assert_eq!(loaded[0x400..], program[0x400..]);
        run_to_end(&mut cpu, &mem);
    }
}

#[test]
fn a_program_ipls_from_a_tape() {
    let program = program();
    // The first block: the PSW and READ of the second block, the program.
    let mut image = TapeImage::open(Cursor::new(Vec::new()));
    image
        .write(&Block::Data(ipl_record(&program, 0x02)))
        .unwrap();
    image.write(&Block::Data(program.clone())).unwrap();
    image.write(&Block::TapeMark).unwrap();
    image.rewind();

    let mem = MainStorage::new(1024 * 1024);
    let mut cpu = Cpu::new();
    cpu.io.attach(
        TAPE,
        ChannelType::BlockMultiplexer,
        Box::new(Tape::new(Some(image), true)),
    );
    cpu.ipl(&mem, TAPE).unwrap();
    assert_eq!(mem.read_u16(2).unwrap(), TAPE);
    run_to_end(&mut cpu, &mem);
}

/// A drive the operator reaches while it is attached.
struct Shared(Arc<Mutex<Tape<Cursor<Vec<u8>>>>>);

impl Device for Shared {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.lock().unwrap().execute(command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.0.lock().unwrap().deferred()
    }

    fn chain_end(&mut self) {
        self.0.lock().unwrap().chain_end();
    }

    fn elapsed(&mut self) -> u64 {
        self.0.lock().unwrap().elapsed()
    }

    fn status(&mut self) -> Option<u8> {
        self.0.lock().unwrap().status()
    }

    fn reset(&mut self) {
        self.0.lock().unwrap().reset();
    }
}

/// A tape mounted for a load on a drive that owes device end for it, as a
/// program unloaded the drive or found it not ready, while no CPU runs to
/// take it: the load's system reset clears the device end, and the program
/// loaded sees the I/O interruptions it sees from a drive that owes none.
#[test]
fn a_load_clears_the_device_end_of_the_mount() {
    let interruptions = |owes: bool| {
        // PSW and I/O new PSW: a wait enabled for I/O.
        let mut image = TapeImage::open(Cursor::new(Vec::new()));
        let mut program = vec![0u8; 0x80];
        program[..8].copy_from_slice(&[0xFE, 0x06, 0, 0, 0, 0, 0x01, 0]);
        program[0x78..].copy_from_slice(&[0xFE, 0x06, 0, 0, 0, 0, 0x02, 0]);
        image
            .write(&Block::Data(ipl_record(&program, 0x02)))
            .unwrap();
        image.write(&Block::Data(program)).unwrap();
        image.rewind();

        let mem = MainStorage::new(1024 * 1024);
        let mut cpu = Cpu::new();
        let drive = Arc::new(Mutex::new(Tape::new(None, true)));
        cpu.io.attach(
            TAPE,
            ChannelType::BlockMultiplexer,
            Box::new(Shared(Arc::clone(&drive))),
        );
        if owes {
            // The load finds the drive not ready.
            assert!(cpu.ipl(&mem, TAPE).is_err());
        }
        drive.lock().unwrap().mount(image, true);
        cpu.io.signal();
        cpu.ipl(&mem, TAPE).unwrap();
        let steps: Vec<Step> = (0..20).map(|_| cpu.step(&mem)).collect();
        assert_eq!(steps[19], Step::Wait);
        steps.iter().filter(|s| **s != Step::Wait).count()
    };
    assert_eq!(interruptions(true), interruptions(false));
}
