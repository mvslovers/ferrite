//! A load profile's script (D185): `ferrite run` alone loads
//! and answers the questions the system asks at its IPL. A program loaded
//! by list-directed IPL asks two questions at the integrated 3215 at
//! X'009', as VM/ESA does ("Change TOD clock", "Start ((WARM|...")), reads
//! each answer and enters a disabled wait: code X'AAAAAA' when the
//! answers were `no` and `warm`, X'EE0001' or X'EE0002' when not.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::ChildStdin;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::{Scratch, directory, ended, start_with};
use ferrite_media::ebcdic;

const QUESTION_1: &str = "CHANGE TOD CLOCK (YES|NO)";
const QUESTION_2: &str = "START ((WARM|CKPT|FORCE|COLD) (DRAIN))|(SHUTDOWN)";
/// The disabled wait of answers that were right (LPSW: ILC 2).
const RIGHT: &str = "disabled wait, PSW 0002000080AAAAAA";

/// The program, loaded at 0 (BC mode, disabled). Four channel programs
/// one after the other: a Write of the first question, a Read of its
/// answer, the second question and its answer. Each: the CAW; START I/O
/// X'009' again while it stores a status (condition code 1: the attention
/// of a line typed before the Read, which the Read then takes, D117); TEST
/// I/O while the device is busy (condition code 2). Then the answers
/// compared, and a disabled wait.
fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0xE00];
    let mut put = |at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(0, &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00]);
    // One I/O operation at `at`, 22 bytes, its CAW at `caw`.
    let io = |at: u16, caw: u16| -> Vec<u8> {
        let [c, w] = caw.to_be_bytes();
        let [s, i] = (at + 6).to_be_bytes();
        let [t, o] = (at + 14).to_be_bytes();
        [
            0xD2, 0x03, 0x00, 0x48, c, w, //   MVC   72(4),caw
            0x9C, 0x00, 0x00, 0x09, //         SIO   X'009'
            0x47, 0x40, s, i, //               BC    4,the SIO
            0x9D, 0x00, 0x00, 0x09, //         TIO   X'009'
            0x47, 0x20, t, o, //               BC    2,the TIO
        ]
        .to_vec()
    };
    for k in 0..4u16 {
        put(
            usize::from(0x800 + 22 * k),
            &io(0x800 + 22 * k, 0xA00 + 4 * k),
        );
        // The CAWs: the channel programs at X'C00', X'C08', ...
        put(
            usize::from(0xA00 + 4 * k),
            &[0x00, 0x00, 0x0C, (8 * k) as u8],
        );
    }
    let code: &[(usize, &[u8])] = &[
        (0x858, &[0xD5, 0x01, 0x0B, 0x00, 0x0B, 0x20]), // CLC   X'B00'(2),X'B20'
        (0x85E, &[0x47, 0x70, 0x08, 0x70]),             // BC    7,X'870'
        (0x862, &[0xD5, 0x03, 0x0B, 0x10, 0x0B, 0x24]), // CLC   X'B10'(4),X'B24'
        (0x868, &[0x47, 0x70, 0x08, 0x74]),             // BC    7,X'874'
        (0x86C, &[0x82, 0x00, 0x0A, 0x80]),             // LPSW  X'A80'
        (0x870, &[0x82, 0x00, 0x0A, 0x88]),             // LPSW  X'A88'
        (0x874, &[0x82, 0x00, 0x0A, 0x90]),             // LPSW  X'A90'
    ];
    for (at, b) in code {
        put(*at, b);
    }
    // The disabled waits: right, the first answer wrong, the second.
    put(0xA80, &[0x00, 0x02, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0xAA]);
    put(0xA88, &[0x00, 0x02, 0x00, 0x00, 0x00, 0xEE, 0x00, 0x01]);
    put(0xA90, &[0x00, 0x02, 0x00, 0x00, 0x00, 0xEE, 0x00, 0x02]);
    // The answers wanted; the buffers they are read into, blank.
    put(0xB20, &ebcdic::encode("no"));
    put(0xB24, &ebcdic::encode("warm"));
    put(0xB00, &[0x40; 8]);
    put(0xB10, &[0x40; 8]);
    // The CCWs: Write with automatic carrier return, Read with SLI.
    for (k, question) in [QUESTION_1, QUESTION_2].iter().enumerate() {
        let text = 0xD00 + 0x80 * k;
        let answer = 0xB00 + 0x10 * k;
        put(text, &ebcdic::encode(question));
        let write = [
            0x09,
            0x00,
            (text >> 8) as u8,
            text as u8,
            0x00,
            0x00,
            0x00,
            question.len() as u8,
        ];
        let read = [
            0x0A,
            0x00,
            (answer >> 8) as u8,
            answer as u8,
            0x20,
            0x00,
            0x00,
            0x08,
        ];
        put(0xC00 + 0x10 * k, &write);
        put(0xC08 + 0x10 * k, &read);
    }
    m
}

/// The scripts of the bed's load profiles.
const SCRIPTS: [(&str, &str); 4] = [
    (
        "ipl.script",
        "# The IPL's questions (D185).\n\
         wait \"Change TOD clock\" 30\n\
         /no\n\
         wait \"(SHUTDOWN)\" 30\n\
         /warm\n",
    ),
    ("never.script", "wait \"NEVER SHOWN\" 0.5\n/no\n"),
    ("slow.script", "wait \"NEVER SHOWN\"\n/no\n"),
    ("loads.script", "load\nwait \"Change TOD clock\" 30\n/no\n"),
];

/// A CPC directory: one CPU, 1 MiB, the integrated 3215 at X'009', the
/// program, and the load profiles `default` (its script `ipl.script`
/// answers the questions), `never` (its wait times out), `slow` (its
/// wait has no time-out) and `loads` (its script loads: refused); and
/// `op.script`, which loads and answers.
fn bed(name: &str) -> Scratch {
    let d = directory(&format!("load-script-{name}"));
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        b"name = \"LOADSCR\"\nmodel = \"3033\"\nstorage = 1\n\n\
          [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n",
    );
    write("emio.toml", b"[device.\"009\"]\nbackend = \"integrated\"\n");
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='LOADSCR'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,1))\n\
          \x20        CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
          \x20              UNITADD=((09,1))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n",
    );
    for (profile, script) in [
        ("default", "ipl.script"),
        ("never", "never.script"),
        ("slow", "slow.script"),
        ("loads", "loads.script"),
    ] {
        write(
            &format!("profiles/load/{profile}.toml"),
            format!("ldipl = \"prog.txt\"\nscript = \"{script}\"\n").as_bytes(),
        );
    }
    for (file, text) in SCRIPTS {
        write(file, text.as_bytes());
    }
    write(
        "op.script",
        b"load\nwait \"Change TOD clock\" 30\n/no\nwait \"(SHUTDOWN)\" 30\n/warm\n",
    );
    write("prog.txt", b"prog.bin 0x0\n");
    write("prog.bin", &program());
    d
}

/// A run and what it has shown on standard error.
struct Run {
    child: common::Run,
    stdin: ChildStdin,
    received: Receiver<String>,
    seen: Vec<String>,
}

impl Run {
    fn start(dir: &Path, args: &[&str]) -> Self {
        let (mut child, received) = start_with(dir, args);
        let stdin = child.stdin.take().unwrap();
        Self {
            child,
            stdin,
            received,
            seen: Vec::new(),
        }
    }

    fn command(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The first line shown from `from` on that contains `text`, waited
    /// for: its index.
    fn expect_from(&mut self, from: usize, text: &str) -> usize {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(k) = self.seen[from..].iter().position(|l| l.contains(text)) {
                return from + k;
            }
            match self.received.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => self.seen.push(line),
                Err(_) => assert!(Instant::now() < end, "{text:?} not shown: {:#?}", self.seen),
            }
        }
    }

    fn expect(&mut self, text: &str) -> usize {
        self.expect_from(0, text)
    }

    /// `status` and its answer: what was shown before it is all there.
    fn settle(&mut self) -> usize {
        let from = self.seen.len();
        self.command("status");
        self.expect_from(from, "FE0304I")
    }

    fn shown(&self, text: &str) -> usize {
        self.seen.iter().filter(|l| l.contains(text)).count()
    }

    fn quit(mut self) -> Vec<String> {
        self.command("quit force");
        let status = ended(&mut self.child, &self.seen);
        self.seen.extend(self.received.try_iter());
        assert!(status.success(), "{status:?}: {:#?}", self.seen);
        self.seen
    }
}

#[test]
fn ferrite_run_alone_answers_the_questions() {
    let d = bed("alone");
    let mut run = Run::start(&d, &[]);
    let started = run.expect("FE0311I load profile default: script ipl.script started, 4 steps");
    run.expect(RIGHT);
    let end = run.expect("FE0311I script ipl.script ended");
    assert!(started < end);
    let seen = run.quit();
    assert!(!seen.iter().any(|l| l.contains("FE0312E")), "{seen:#?}");
}

#[test]
fn a_wait_that_does_not_come_ends_the_script_and_the_operator_answers() {
    let d = bed("never");
    let mut run = Run::start(&d, &["--load", "never"]);
    run.expect("FE0311I load profile never: script never.script started, 2 steps");
    run.expect(
        "FE0312E script never.script, line 1: \"NEVER SHOWN\" not seen in 0.5 s; the script ends",
    );
    // The run goes on; the operator takes over.
    run.command("/no");
    run.command("/warm");
    run.expect(RIGHT);
    let seen = run.quit();
    assert!(
        !seen.iter().any(|l| l.contains("script never.script: /no")),
        "{seen:#?}"
    );
}

#[test]
fn no_script_and_noscript_leave_the_script_out() {
    let d = bed("noscript");
    let mut run = Run::start(&d, &["--no-script"]);
    run.settle();
    assert_eq!(run.shown("FE0311I"), 0, "{:#?}", run.seen);
    // `noscript` at the prompt, in any order with the other words.
    run.command("load noscript clear");
    run.expect("FE0302I load by profile default, clear, without its script");
    run.settle();
    assert_eq!(run.shown("FE0311I"), 0, "{:#?}", run.seen);
    // A load without it runs the script; FE0302I names it.
    run.command("load clear");
    run.expect("FE0302I load by profile default, clear, script ipl.script");
    run.expect("FE0311I load profile default: script ipl.script started, 4 steps");
    run.expect(RIGHT);
    run.expect("FE0311I script ipl.script ended");
    run.quit();
}

#[test]
fn a_new_load_a_reset_and_the_end_of_the_run_end_a_load_script() {
    let d = bed("ended");
    let mut run = Run::start(&d, &["--load", "slow"]);
    run.expect("FE0311I load profile slow: script slow.script started, 2 steps");
    run.settle();
    // A new load ends it, and starts its own script, which answers.
    run.command("load default clear");
    let new_load =
        run.expect("FE0316W script slow.script of the load by profile slow ended: a new load");
    let started = run.expect("FE0311I load profile default: script ipl.script started, 4 steps");
    assert!(new_load < started, "{:#?}", run.seen);
    run.expect(RIGHT);
    run.expect("FE0311I script ipl.script ended");
    // A load script that has come to its end is not ended again.
    run.command("load slow clear");
    let from = run.expect("FE0302I load by profile slow, clear, script slow.script");
    assert_eq!(run.shown("ended: a new load"), 1, "{:#?}", run.seen);
    // A system reset ends it.
    run.command("reset normal");
    run.expect_from(
        from,
        "FE0316W script slow.script of the load by profile slow ended: a system reset",
    );
    // The end of the run ends it.
    run.command("load slow clear");
    let from = run.expect_from(
        from + 1,
        "FE0302I load by profile slow, clear, script slow.script",
    );
    run.command("quit");
    let status = ended(&mut run.child, &run.seen);
    run.seen.extend(run.received.try_iter());
    assert!(status.success(), "{status:?}: {:#?}", run.seen);
    run.expect_from(
        from,
        "FE0316W script slow.script of the load by profile slow ended: the run ends",
    );
    assert_eq!(run.shown("script slow.script: /no"), 0, "{:#?}", run.seen);
}

#[test]
fn a_load_script_that_loads_does_not_start() {
    let d = bed("loads");
    let mut run = Run::start(&d, &["--load", "loads"]);
    run.expect(
        "FE0312E load profile loads: the script does not start: loads.script, line 1: a load profile's script may not load",
    );
    // The load goes on; the operator answers.
    run.command("/no");
    run.command("/warm");
    run.expect(RIGHT);
    run.command("load loads clear");
    run.expect("FE0302I load by profile loads, clear, without its script");
    let seen = run.quit();
    assert!(!seen.iter().any(|l| l.contains("started")), "{seen:#?}");
}

#[test]
fn a_load_that_a_script_gives_runs_no_script() {
    let d = bed("scripted");
    let mut run = Run::start(&d, &["--no-load"]);
    run.command("script op.script");
    run.expect("FE0302I load by profile default, without its script");
    run.expect(RIGHT);
    run.expect("FE0311I script op.script ended");
    let seen = run.quit();
    assert!(
        !seen.iter().any(|l| l.contains("script ipl.script")),
        "{seen:#?}"
    );
}
