//! What a channel program changed on a DASD is in the image file when the
//! program has ended, whether the CPU runs on or waits; a machine that
//! stops flushes its media.

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{ChannelType, Psw, RunState, WRITE_BACK_AGE};
use ferrite_cpc::{Input, Machine, Request, host_tod};
use ferrite_devices::dasd::{Dasd, IBM_3330};
use ferrite_media::ckd::{CkdImage, Header, Track};
use ferrite_mem::MainStorage;

/// SIO X'190', then `then` at X'804'.
fn program(then: &[u8]) -> MainStorage {
    let mem = MainStorage::new(64 * 1024);
    let parts: &[(u64, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x01, 0x90]), //  SIO   X'190'
        (0x804, then),
        (72, &[0x00, 0x00, 0x20, 0x00]), //     CAW   X'2000'
        (
            0x2000,
            &[
                0x07, 0x00, 0x21, 0x00, 0x40, 0x00, 0x00, 0x06, // Seek 0,1
                0x31, 0x00, 0x21, 0x08, 0x40, 0x00, 0x00, 0x05, // Search ID Equal R0
                0x08, 0x00, 0x20, 0x08, 0x00, 0x00, 0x00, 0x00, // TIC  back
                0x1D, 0x00, 0x22, 0x00, 0x00, 0x00, 0x00, 0x0D, // Write CKD R1
            ],
        ),
        (0x2100, &[0, 0, 0, 0, 0, 1]),
        (0x2108, &[0, 0, 0, 1, 0]),
        (
            0x2200,
            &[0, 0, 0, 1, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6],
        ),
        (0xF08, &[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]),
    ];
    for (address, bytes) in parts {
        mem.write(*address, bytes).unwrap();
    }
    mem
}

/// A machine with a 3330 of one cylinder at X'190', its image in a new
/// file; CPU 0 started at X'800'.
fn machine(name: &str, then: &[u8]) -> (Machine, Receiver<Input>, PathBuf) {
    let (m, received, path) = machine_of(name, program(then), |_| {});
    m.with_cpu(0, |cpu, _| {
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
        cpu.state = RunState::Operating;
    });
    (m, received, path)
}

/// A machine with `mem` as its storage and a 3330 of one cylinder at
/// X'190', its image in a new file and set up by `image`; CPU 0 is
/// stopped.
fn machine_of(
    name: &str,
    mem: MainStorage,
    image: impl FnOnce(&mut CkdImage<File>),
) -> (Machine, Receiver<Input>, PathBuf) {
    let setup = image;
    let path =
        std::env::temp_dir().join(format!("ferrite-media-{name}-{}.ckd", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    let header = Header {
        heads: 19,
        track_size: 13312,
        device_type: 0x30,
        serial: *b"000000000001",
    };
    let mut image = CkdImage::create(file, header, 1).unwrap();
    setup(&mut image);
    let dasd = Dasd::new(image, IBM_3330, 0).unwrap();
    let (reports, received) = channel();
    let m = Machine::new(
        1,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        mem,
        reports,
    );
    m.io()
        .attach(0x190, ChannelType::BlockMultiplexer, Box::new(dasd));
    (m, received, path)
}

/// Whether the image file has R1 on cylinder 0, head 1.
fn written(path: &PathBuf) -> bool {
    let mut image = CkdImage::open(File::open(path).unwrap()).unwrap();
    let t = Track::parse(&image.read_track(0, 1).unwrap()).unwrap();
    t.records.len() == 2
}

/// Waits up to `limit` for the image file to have R1.
fn written_within(path: &PathBuf, limit: Duration) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if written(path) {
            return Some(start.elapsed());
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

#[test]
fn a_program_s_changes_are_in_the_file_at_its_end() {
    // SIO, then a loop that never waits: the track is in the file when
    // the program has ended, not a second later.
    let (m, _inputs, path) = machine("loop", &[0x47, 0xF0, 0x08, 0x04]);
    let took = written_within(&path, WRITE_BACK_AGE / 2).expect("written");
    assert!(took < WRITE_BACK_AGE / 2);
    drop(m);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_waiting_cpu_has_nothing_left_to_write() {
    // SIO, then a disabled wait.
    let (m, _inputs, path) = machine("wait", &[0x82, 0x00, 0x0F, 0x08]);
    assert!(written_within(&path, WRITE_BACK_AGE / 2).is_some());
    drop(m);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_stopped_machine_flushes_its_media() {
    let (mut m, _inputs, path) = machine("stop", &[0x47, 0xF0, 0x08, 0x04]);
    assert!(written_within(&path, WRITE_BACK_AGE / 2).is_some());
    m.stop();
    assert!(m.io().flush_all().is_empty());
    assert!(written(&path));
    drop(m);
    let _ = std::fs::remove_file(path);
}

/// The passes of a compactor: when each came, and the time before which
/// it was to pack.
type Passes = std::sync::Arc<std::sync::Mutex<Vec<(Instant, Option<Instant>)>>>;

/// What fails of a compactor's passes: packing, synchronizing.
type Fails = std::sync::Arc<[std::sync::atomic::AtomicBool; 2]>;

/// A device whose medium has something to pack: its compactor notes the
/// time before which it is to pack, and fails as `fail` says.
struct Unpacked {
    passes: Passes,
    fail: Fails,
}

struct Notes {
    passes: Passes,
    fail: Fails,
}

impl ferrite_ccw::Compact for Notes {
    fn compact(&self, before: Option<Instant>) -> ferrite_ccw::Compacted {
        self.passes.lock().unwrap().push((Instant::now(), before));
        let fails = |kind: usize, text: &str| {
            self.fail[kind]
                .load(std::sync::atomic::Ordering::SeqCst)
                .then(|| text.to_owned())
        };
        ferrite_ccw::Compacted {
            packing: fails(0, "disk full"),
            unsynced: fails(1, "no sync"),
            ..ferrite_ccw::Compacted::default()
        }
    }
}

impl ferrite_ccw::Device for Unpacked {
    fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
        0x0C
    }
    fn compactor(&mut self) -> Option<std::sync::Arc<dyn ferrite_ccw::Compact>> {
        Some(std::sync::Arc::new(Notes {
            passes: std::sync::Arc::clone(&self.passes),
            fail: std::sync::Arc::clone(&self.fail),
        }))
    }
}

/// What the machine asks of its caller, who tells the operator, for the
/// failures of packing and of synchronizing reported so far: which of
/// the two, the device and the host's error.
fn told(m: &mut Machine, inputs: &Receiver<Input>) -> Vec<(&'static str, u16, String)> {
    let (relay, relayed) = channel();
    for input in inputs.try_iter() {
        relay.send(input).unwrap();
    }
    drop(relay);
    let mut told = Vec::new();
    while let Some(request) = m.next(&relayed, &[false]) {
        match request {
            Request::Packing { device, failure } => told.push(("packing", device, failure)),
            Request::Unsynced { device, failure } => told.push(("unsynced", device, failure)),
            _ => {}
        }
    }
    // By device: a pass that is under way when the failures begin can have
    // the first drive behind it, and then the second one is told first.
    told.sort();
    told
}

/// A storage control's writer packs what its drives' images hold
/// unpacked for a second, again and again while the machine runs; a
/// drive whose packing fails is told once until it works, and so is one
/// whose file cannot be synchronized; a machine that stops has no writer
/// left.
#[test]
fn a_writer_for_each_storage_control() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let (mut m, inputs, path) = machine("writer", &[0x82, 0x00, 0x0F, 0x08]);
    // An uncompressed image has nothing to pack: no writer.
    assert_eq!(m.start_writers(), 0);
    let passes = Arc::new(Mutex::new(Vec::new()));
    let fail: Fails = Arc::new([AtomicBool::new(false), AtomicBool::new(false)]);
    let control = ferrite_ccw::ControlUnit::new(Some(0x021));
    for address in [0x250, 0x251] {
        m.io().attach_to(
            0,
            address,
            ChannelType::BlockMultiplexer,
            &control,
            Box::new(Unpacked {
                passes: Arc::clone(&passes),
                fail: Arc::clone(&fail),
            }),
        );
    }
    // One storage control with two drives: one writer.
    assert_eq!(m.start_writers(), 1);
    thread::sleep(Duration::from_millis(700));
    let seen = passes.lock().unwrap().clone();
    assert!(seen.len() >= 4, "{}", seen.len());
    for (at, before) in &seen {
        let before = before.expect("before a time");
        assert!(*at - before >= WRITE_BACK_AGE);
        assert!(*at - before < WRITE_BACK_AGE + Duration::from_millis(100));
    }
    // Packing fails: told once for each drive, not at every pass.
    fail[0].store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(
        told(&mut m, &inputs),
        [
            ("packing", 0x250, "disk full".to_owned()),
            ("packing", 0x251, "disk full".to_owned())
        ]
    );
    // It works, and fails again: told again.
    fail[0].store(false, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(600));
    fail[0].store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(600));
    assert_eq!(told(&mut m, &inputs).len(), 2);
    // The files cannot be synchronized: told for itself, once, while
    // packing still fails and is not told again.
    fail[1].store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(
        told(&mut m, &inputs),
        [
            ("unsynced", 0x250, "no sync".to_owned()),
            ("unsynced", 0x251, "no sync".to_owned())
        ]
    );
    fail[1].store(false, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(600));
    fail[1].store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(600));
    assert_eq!(told(&mut m, &inputs).len(), 2);
    // Started anew, the old writer is gone: one pass at a time.
    assert_eq!(m.start_writers(), 1);
    // Stopped: no pass any more.
    m.stop();
    let passed = passes.lock().unwrap().len();
    thread::sleep(Duration::from_millis(600));
    assert_eq!(passes.lock().unwrap().len(), passed);
    drop(m);
    let _ = std::fs::remove_file(path);
}

/// A drive whose image is synchronized with the host's disk at each
/// program's end has that done by the writer of its storage control: the
/// CPU that started the program goes on while the synchronization takes
/// its time, and the program's ending comes when it is done, with unit
/// check if it failed.
#[test]
fn a_writer_commits_for_a_drive_synchronized_always() {
    use ferrite_media::ckd::Fsync;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    // After the SIO: a mark at X'E00', then an enabled wait. The I/O
    // interruption: a mark at X'E01', then a disabled wait.
    let then = [0x92, 0xAA, 0x0E, 0x00, 0x82, 0x00, 0x0F, 0x10];
    for fails in [false, true] {
        let mem = program(&then);
        mem.write(0xF10, &[0x40, 0x02, 0, 0, 0, 0, 0, 0]).unwrap();
        mem.write(120, &[0, 0, 0, 0, 0, 0, 0x09, 0x00]).unwrap();
        mem.write(0x900, &[0x92, 0xBB, 0x0E, 0x01, 0x82, 0x00, 0x0F, 0x08])
            .unwrap();
        // A synchronization that waits until it is let go, and counts.
        let (held, begun) = (
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicUsize::new(0)),
        );
        let (hold, count) = (Arc::clone(&held), Arc::clone(&begun));
        let name = if fails { "always-fails" } else { "always" };
        let (mut m, _inputs, path) = machine_of(name, mem, move |image| {
            image.set_fsync(
                Fsync::Always,
                Arc::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    while hold.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    match fails {
                        true => Err(std::io::Error::other("no sync")),
                        false => Ok(()),
                    }
                }),
            );
        });
        // The synchronization is let go when this ends, also by an
        // assertion that fails: a CPU that made it itself would never
        // end otherwise, and the machine could not be stopped.
        struct Release(Arc<AtomicBool>);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _release = Release(Arc::clone(&held));
        // An image synchronized always has a writer, uncompressed too.
        assert_eq!(m.start_writers(), 1);
        m.with_cpu(0, |cpu, _| {
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x08, 0x00]);
            cpu.state = RunState::Operating;
        });
        let mark = |m: &Machine, at: u64| m.mem.read_u8(at).unwrap();
        let within = |what: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !what() && start.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(2));
            }
            what()
        };
        // The writer synchronizes, and the CPU is past the SIO.
        assert!(within(&|| begun.load(Ordering::SeqCst) == 1), "{name}");
        assert!(within(&|| mark(&m, 0xE00) == 0xAA), "{name}");
        // No ending while the synchronization is not done.
        thread::sleep(Duration::from_millis(100));
        assert_eq!(mark(&m, 0xE01), 0, "{name}");
        assert_eq!(begun.load(Ordering::SeqCst), 1, "{name}");
        held.store(false, Ordering::SeqCst);
        assert!(within(&|| mark(&m, 0xE01) == 0xBB), "{name}");
        // The CSW: the CCW after the write, channel end and device end,
        // and unit check if the image could not be synchronized.
        let csw = m.mem.read_u64(64).unwrap();
        let unit = if fails { 0x0E } else { 0x0C };
        assert_eq!(csw, 0x0000_2020_0000_0000 | unit << 24, "{name}");
        m.stop();
        if !fails {
            assert!(m.io().flush_all().is_empty(), "{name}");
            assert!(written(&path), "{name}");
        }
        drop(m);
        let _ = std::fs::remove_file(path);
    }
}

/// What a drive whose commits a writer serves shares with its test.
#[derive(Default)]
struct Served {
    /// What the writer serves it with.
    service: std::sync::Mutex<
        Option<(
            std::sync::Arc<std::sync::atomic::AtomicBool>,
            ferrite_ccw::Wake,
        )>,
    >,
    /// A commit is handed over.
    handed: std::sync::atomic::AtomicBool,
    /// When the writer's passes came, and when it made commits.
    passes: std::sync::Mutex<Vec<Instant>>,
    commits: std::sync::Mutex<Vec<Instant>>,
    /// The next pass says that it stopped for a commit.
    pauses: std::sync::atomic::AtomicBool,
    /// How often the writer left; and whether a commit is handed over
    /// as it does.
    left: std::sync::atomic::AtomicUsize,
    late: std::sync::atomic::AtomicBool,
    /// How many commits hand the next one over as they are made, whose
    /// wake-up they take themselves.
    chain: std::sync::atomic::AtomicUsize,
    /// A commit takes 20 ms, and the wake-up that came meanwhile.
    slow: std::sync::atomic::AtomicBool,
    /// How often the channel asked the drive for status of its own.
    asked: std::sync::atomic::AtomicUsize,
}

impl Served {
    /// Hands a commit over, as a drive does at a program's end.
    fn hand_over(&self) {
        use std::sync::atomic::Ordering;
        self.handed.store(true, Ordering::SeqCst);
        let (waiting, wake) = self.service.lock().unwrap().clone().expect("served");
        waiting.store(true, Ordering::SeqCst);
        wake();
    }
}

struct ServedDrive(std::sync::Arc<Served>);

impl ferrite_ccw::Device for ServedDrive {
    fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
        0x0C
    }
    fn status(&mut self) -> Option<u8> {
        self.0
            .asked
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    }
    fn compactor(&mut self) -> Option<std::sync::Arc<dyn ferrite_ccw::Compact>> {
        Some(std::sync::Arc::new(Serves(std::sync::Arc::clone(&self.0))))
    }
}

struct Serves(std::sync::Arc<Served>);

impl ferrite_ccw::Compact for Serves {
    fn compact(&self, _: Option<Instant>) -> ferrite_ccw::Compacted {
        self.0.passes.lock().unwrap().push(Instant::now());
        ferrite_ccw::Compacted {
            paused: self
                .0
                .pauses
                .swap(false, std::sync::atomic::Ordering::SeqCst),
            ..ferrite_ccw::Compacted::default()
        }
    }
    fn serve(
        &self,
        waiting: std::sync::Arc<std::sync::atomic::AtomicBool>,
        wake: ferrite_ccw::Wake,
    ) {
        *self.0.service.lock().unwrap() = Some((waiting, wake));
    }
    fn leave(&self) {
        use std::sync::atomic::Ordering;
        self.0.left.fetch_add(1, Ordering::SeqCst);
        if self.0.late.load(Ordering::SeqCst) {
            self.0.handed.store(true, Ordering::SeqCst);
        }
    }
    fn commit(&self) -> bool {
        let handed = self
            .0
            .handed
            .swap(false, std::sync::atomic::Ordering::SeqCst);
        if handed {
            self.0.commits.lock().unwrap().push(Instant::now());
            use std::sync::atomic::Ordering;
            if self.0.slow.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(20));
                thread::park_timeout(Duration::ZERO);
            }
            let left = self.0.chain.load(Ordering::SeqCst);
            if left > 0 {
                self.0.chain.store(left - 1, Ordering::SeqCst);
                self.0.hand_over();
                thread::park_timeout(Duration::ZERO);
            }
        }
        handed
    }
}

/// A writer makes the commits its drives hand over at once, not at its
/// next pass, and then signals the channels, whichever drive it was; a
/// pass that stopped for a commit goes on right after; and a writer that
/// ends tells its drives and makes what was handed over until then.
#[test]
fn a_writer_makes_commits_before_it_packs() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    // Well below the time between two passes of a writer.
    const SOON: Duration = Duration::from_millis(125);
    // SIO, then a loop: the CPU runs, and looks at its devices when the
    // channels are signalled.
    let (mut m, _inputs, path) = machine("commits", &[0x47, 0xF0, 0x08, 0x04]);
    let drives: [Arc<Served>; 2] = Default::default();
    let control = ferrite_ccw::ControlUnit::new(Some(0x021));
    for (address, drive) in [0x250, 0x251].into_iter().zip(&drives) {
        m.io().attach_to(
            0,
            address,
            ChannelType::BlockMultiplexer,
            &control,
            Box::new(ServedDrive(Arc::clone(drive))),
        );
    }
    assert_eq!(m.start_writers(), 1);
    let within = |what: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !what() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        what()
    };
    let passes = |d: &Served| d.passes.lock().unwrap().len();
    // Right after a pass, so that the next one is a tick away: a commit
    // handed over is made at once.
    let seen = passes(&drives[1]);
    assert!(within(&|| passes(&drives[1]) > seen + 1));
    let asked = drives[0].asked.load(Ordering::SeqCst);
    let handed = Instant::now();
    drives[0].hand_over();
    assert!(within(&|| !drives[0].commits.lock().unwrap().is_empty()));
    let made = drives[0].commits.lock().unwrap()[0];
    assert!(made - handed < SOON, "{:?}", made - handed);
    assert!(drives[1].commits.lock().unwrap().is_empty());
    // The channels were signalled: the CPU asks its devices.
    assert!(within(&|| drives[0].asked.load(Ordering::SeqCst) > asked));
    // A pass that stopped for a commit goes on at once.
    let seen = passes(&drives[0]);
    assert!(within(&|| passes(&drives[0]) > seen));
    let before = passes(&drives[0]);
    drives[0].pauses.store(true, Ordering::SeqCst);
    assert!(within(&|| passes(&drives[0]) >= before + 2));
    let (stopped, next) = {
        let p = drives[0].passes.lock().unwrap();
        (p[before], p[before + 1])
    };
    assert!(next - stopped < SOON, "{:?}", next - stopped);
    // The machine stops: the writer leaves each drive, and makes the
    // commit that one hands over as it does.
    drives[1].late.store(true, Ordering::SeqCst);
    m.stop();
    for drive in &drives {
        assert_eq!(drive.left.load(Ordering::SeqCst), 1);
    }
    assert_eq!(drives[1].commits.lock().unwrap().len(), 1);
    assert_eq!(drives[0].commits.lock().unwrap().len(), 1);
    drop(m);
    let _ = std::fs::remove_file(path);
}

/// A commit handed over while the writer makes another one is made right
/// after it, also where that one took the wake-up: it does not wait for
/// the writer's next pass, 250 ms later.
#[test]
fn a_commit_handed_over_during_a_commit_does_not_wait() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    const COMMITS: usize = 80;
    let (mut m, _inputs, path) = machine("chain", &[0x47, 0xF0, 0x08, 0x04]);
    let drive = Arc::new(Served::default());
    let control = ferrite_ccw::ControlUnit::new(Some(0x021));
    m.io().attach_to(
        0,
        0x250,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(ServedDrive(Arc::clone(&drive))),
    );
    assert_eq!(m.start_writers(), 1);
    drive.chain.store(COMMITS - 1, Ordering::SeqCst);
    let begun = Instant::now();
    drive.hand_over();
    let made = || drive.commits.lock().unwrap().len();
    while made() < COMMITS && begun.elapsed() < Duration::from_secs(20) {
        thread::sleep(Duration::from_millis(1));
    }
    let took = begun.elapsed();
    assert_eq!(made(), COMMITS);
    // Three at each pass would be over 6 s.
    assert!(took < Duration::from_millis(2500), "{took:?}");
    m.stop();
    let _ = std::fs::remove_file(path);
}

/// A writer that is ended while it makes a commit ends right after it, also
/// where the commit took the wake-up: not at its next pass, 250 ms later.
#[test]
fn a_writer_ended_during_a_commit_does_not_wait() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    const ROUNDS: usize = 20;
    let (mut m, _inputs, path) = machine("end", &[0x47, 0xF0, 0x08, 0x04]);
    let drive = Arc::new(Served::default());
    drive.slow.store(true, Ordering::SeqCst);
    let control = ferrite_ccw::ControlUnit::new(Some(0x021));
    m.io().attach_to(
        0,
        0x250,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(ServedDrive(Arc::clone(&drive))),
    );
    let until = |what: &dyn Fn() -> bool| {
        let begun = Instant::now();
        while !what() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
    };
    assert_eq!(m.start_writers(), 1);
    until(&|| !drive.passes.lock().unwrap().is_empty());
    let mut took = Duration::ZERO;
    for round in 0..ROUNDS {
        // Right after a writer's first pass: the next one is a tick away.
        drive.hand_over();
        until(&|| drive.commits.lock().unwrap().len() > round);
        // The old writer ends, and a new one begins with a pass.
        let ended = Instant::now();
        let seen = drive.passes.lock().unwrap().len();
        assert_eq!(m.start_writers(), 1);
        took += ended.elapsed();
        until(&|| drive.passes.lock().unwrap().len() > seen);
    }
    // Up to 230 ms more for each otherwise.
    assert!(took < Duration::from_millis(2500), "{took:?}");
    m.stop();
    let _ = std::fs::remove_file(path);
}
