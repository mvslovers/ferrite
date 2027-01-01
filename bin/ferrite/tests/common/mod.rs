//! A CPC directory for the tests of `ferrite run` with media (signals.rs,
//! locks.rs): a program writes a record to a CCKD volume, prints a line
//! and loops; and the helpers that start a run, wait for its line, and
//! end it.

#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_media::ckd::{CkdImage, Track};

mod scratch;
pub use scratch::Scratch;

#[path = "../../../../crates/host/src/free_port.rs"]
pub mod free_port;

/// A `ferrite` of a test, which is killed if the test ends before it, so
/// that a failed test leaves none behind.
pub struct Run(Option<Child>);

impl Run {
    /// The guard of `child`.
    pub fn new(child: Child) -> Self {
        Self(Some(child))
    }

    /// Waits for its end until `end`, kills it if it still runs then, and
    /// gives what it wrote to its pipes.
    pub fn output(mut self, end: Instant) -> Output {
        while self.try_wait().unwrap().is_none() && Instant::now() < end {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.kill();
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Deref for Run {
    type Target = Child;

    fn deref(&self) -> &Child {
        self.0.as_ref().unwrap()
    }
}

impl DerefMut for Run {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0
            && matches!(child.try_wait(), Ok(None))
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// `text` with `/` for each separator of Windows' paths, also those of a
/// TOML string, which has two: a path joined there has the one it was
/// written with, `\` or `/`, in each of its parts. Elsewhere as it is.
pub fn slashes(text: &str) -> String {
    if cfg!(windows) {
        text.replace("\\\\", "/").replace('\\', "/")
    } else {
        text.to_owned()
    }
}

/// Writes `bytes` over the file `path`, of the same size, at another time
/// of last write than it had: a write in place keeps the inode, so on any
/// host a base's stamp does not tell two such writes within one tick of
/// its clock apart.
pub fn rewrite(path: &Path, bytes: &[u8]) {
    let written = || std::fs::metadata(path).unwrap().modified().unwrap();
    let was = written();
    for _ in 0..1000 {
        std::fs::write(path, bytes).unwrap();
        if written() != was {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("{}: its time does not change", path.display());
}

/// A CPC directory in a scratch directory, removed with the guard.
pub fn directory(name: &str) -> Scratch {
    let d = Scratch::new(name);
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    d
}

/// The program, loaded at 0 by list-directed IPL: the IPL PSW (BC mode,
/// disabled, X'800'); at X'800' SIO X'190', the CAW of the printer, SIO
/// X'00E' and a loop. The CAW at 72 and the DASD's channel program at
/// X'2000': Seek 0/1, Search ID Equal R0 (and TIC back), Write Count, Key
/// and Data of R1 ("HELLO"); the printer's at X'A00': Write, space 1,
/// "READY".
pub fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x2210];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x20, 0x00]);
    put(&mut m, 0x800, &[0x9C, 0x00, 0x01, 0x90]); //              SIO   X'190'
    put(&mut m, 0x804, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x00]); //  MVC   72(4),X'900'
    put(&mut m, 0x80A, &[0x9C, 0x00, 0x00, 0x0E]); //              SIO   X'00E'
    put(&mut m, 0x80E, &[0x47, 0xF0, 0x08, 0x0E]); //              B     *
    put(&mut m, 0x900, &[0x00, 0x00, 0x0A, 0x00]);
    put(
        &mut m,
        0xA00,
        &[0x09, 0x00, 0x0A, 0x10, 0x20, 0x00, 0x00, 0x05],
    );
    put(&mut m, 0xA10, &[0xD9, 0xC5, 0xC1, 0xC4, 0xE8]);
    put(
        &mut m,
        0x2000,
        &[
            0x07, 0x00, 0x21, 0x00, 0x40, 0x00, 0x00, 0x06, // Seek 0/1
            0x31, 0x00, 0x21, 0x08, 0x40, 0x00, 0x00, 0x05, // Search ID Equal R0
            0x08, 0x00, 0x20, 0x08, 0x00, 0x00, 0x00, 0x00, // TIC back
            0x1D, 0x00, 0x22, 0x00, 0x00, 0x00, 0x00, 0x0D, // Write CKD R1
        ],
    );
    put(&mut m, 0x2100, &[0, 0, 0, 0, 0, 1]);
    put(&mut m, 0x2108, &[0, 0, 0, 1, 0]);
    put(
        &mut m,
        0x2200,
        &[0, 0, 0, 1, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6],
    );
    m
}

/// A CPC directory: one CPU, 1 MiB, a 3350 at X'190' on a 3880, its
/// volume a new CCKD image, a 1403 at X'00E' with a print file, a card
/// reader without a backend (the IOCP wants one), and the program by
/// list-directed IPL.
pub fn cpc(dir: &Path) {
    cpc_with(dir, "", "cckd");
}

/// As [`cpc`], with more keys for the volume in `emio.toml`, and its
/// image of the format `format` (`ferrite dasd init --format`).
pub fn cpc_with(dir: &Path, volume: &str, format: &str) {
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"SIGTERM\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write(
        "emio.toml",
        &format!(
            "[device.\"190\"]\nbackend = \"ckd\"\npath = \"vol.cckd\"\n{volume}\
             [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n"
        ),
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='SIGTERM TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3880,              X\n\
         \x20              UNITADD=((90,8))\n\
         \x20        IODEVICE ADDRESS=(190,1),UNIT=3350,CUNUMBR=010\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    let init = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "dasd",
            "init",
            dir.join("vol.cckd").to_str().unwrap(),
            "3350",
            "--raw",
            "--format",
            format,
        ])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
}

/// Whether the image has R1 on cylinder 0, head 1, and its option
/// "opened" (byte 3 of the compressed device header, X'80'). Not while a run
/// writes the image on Windows, whose locks keep every other handle from
/// reading it.
pub fn state(path: &Path) -> (bool, bool) {
    let opened = std::fs::read(path).unwrap()[512 + 3] & 0x80 != 0;
    let mut image = CkdImage::open(std::fs::File::open(path).unwrap()).unwrap();
    let t = Track::parse(&image.read_track(0, 1).unwrap()).unwrap();
    (t.records.len() == 2, opened)
}

/// The first line of a run.
pub fn first(seen: &[String]) -> &str {
    &seen[0]
}

/// `ferrite run` on the directory, and the lines of its standard error.
pub fn start(dir: &Path) -> (Run, Receiver<String>) {
    start_with(dir, &[])
}

/// `ferrite run` on the directory with more arguments, and the lines of
/// its standard error; its standard input is a pipe for commands.
pub fn start_with(dir: &Path, args: &[&str]) -> (Run, Receiver<String>) {
    start_env(dir, args, &[])
}

/// Gives `ferrite` places of its own in `run/` of the CPC directory `dir`
/// for what it takes from the user's: the data with the media library, the
/// settings and the records of the SEs that run. The records and the
/// tokens stay in the user's profile on Windows, where
/// [`Scratch`] removes them.
pub fn at_home<'a>(ferrite: &'a mut Command, dir: &Path) -> &'a mut Command {
    let run = dir.join("run");
    ferrite
        .env("FERRITE_HOME", run.join("home"))
        .env("XDG_CONFIG_HOME", run.join("config"))
        .env("APPDATA", run.join("config"))
        .env("XDG_STATE_HOME", run.join("state"))
}

/// [`start_with`] with environment variables for the run.
pub fn start_env(dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> (Run, Receiver<String>) {
    let child = at_home(&mut Command::new(env!("CARGO_BIN_EXE_ferrite")), dir)
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .args(args)
        .envs(vars.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = Run::new(child);
    let (lines, received) = channel();
    let stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    (child, received)
}

/// `ferrite cpc` on the directory with more arguments (D229 step 2), and
/// the lines of its standard error; nothing on its standard input.
pub fn start_cpc(dir: &Path, args: &[&str]) -> (Run, Receiver<String>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferrite"));
    command.args(["cpc", dir.to_str().unwrap()]).args(args);
    spawn_cpc(command)
}

/// Spawns `command`, which starts `ferrite cpc`, and the lines of its
/// standard error; nothing on its standard input.
pub fn spawn_cpc(mut command: Command) -> (Run, Receiver<String>) {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = Run::new(child);
    let (lines, received) = channel();
    let stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    (child, received)
}

/// Waits, as a starter does, for the CPC process's port file, and reads
/// the port and the token (D229 Q12); fails when the
/// process ends first or 30 seconds pass.
pub fn serving(dir: &Path, child: &mut Child, said: &Receiver<String>) -> (u16, String) {
    let files = ferrite_control::files::Files::of(dir).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(written) = files.read() {
            return written;
        }
        if let Some(status) = child.try_wait().unwrap() {
            let seen: Vec<String> = said.try_iter().collect();
            panic!("ferrite cpc ended ({status}) without its port: {seen:?}");
        }
        assert!(
            Instant::now() < end,
            "no port: {:?}",
            said.try_iter().collect::<Vec<_>>()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

/// Waits for the program's line in the print file; the record was
/// written before it, to the DASD's storage.
pub fn printed(dir: &Path, received: &Receiver<String>, seen: &mut Vec<String>) {
    let end = Instant::now() + Duration::from_secs(30);
    let printed = dir.join("prt.txt");
    while !std::fs::read_to_string(&printed).is_ok_and(|t| t.contains("READY")) {
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "nothing printed: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The names of the run's threads, where the host tells them.
pub fn threads(child: &Child) -> Option<Vec<String>> {
    std::fs::read_dir(format!("/proc/{}/task", child.id()))
        .ok()
        .map(|tasks| {
            tasks
                .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
                .map(|name| name.trim().to_owned())
                .collect()
        })
}

/// The names of the run's threads once one of them is `name`, after ten
/// seconds as they are: a thread gives itself its name when it first
/// runs, which on a busy host can be after the program has printed.
pub fn threads_with(child: &Child, name: &str) -> Option<Vec<String>> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let names = threads(child)?;
        if names.iter().any(|n| n == name) || Instant::now() >= end {
            return Some(names);
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// Sends SIGTERM to the run.
pub fn sigterm(child: &Child) {
    signal(child, "TERM");
}

/// Sends a signal to the run, by its name without SIG.
pub fn signal(child: &Child, name: &str) {
    let kill = Command::new("kill")
        .args([&format!("-{name}"), &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
}

/// Waits for the run to end.
pub fn ended(child: &mut Child, seen: &[String]) -> ExitStatus {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        assert!(Instant::now() < end, "ferrite run did not end: {seen:?}");
        thread::sleep(Duration::from_millis(50));
    }
}
