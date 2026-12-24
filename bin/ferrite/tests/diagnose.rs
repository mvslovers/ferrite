//! DIAGNOSE X'008' end to end (D71): a program loaded by
//! list-directed IPL gives Ferrite's commands by DIAGNOSE X'008', one
//! request after another from a table, and stores each return code, Ry+1
//! and condition code; then it enters a disabled wait. Its last request
//! starts a script, which waits for that disabled wait, dumps storage and
//! ends `ferrite run`. The test reads the results from the dump.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::directory;
use ferrite_media::ebcdic;

/// The requests: the command text (EBCDIC, X'15' between commands, given
/// here as '\n') and the response buffer's length, none for no buffer.
const REQUESTS: [(&str, Option<u32>); 8] = [
    // The CPU waits in DIAGNOSE while `display gpr` reads its registers.
    ("display gpr", Some(256)),
    // A buffer too short for all lines: the first one only.
    ("display gpr", Some(60)),
    // Refused to the program.
    ("quit", Some(256)),
    // Stops at the command that fails.
    ("display storage real E00 4\nbogus\ndisplay gpr", Some(256)),
    ("dump ../escape", Some(256)),
    // A host shell command, its exit status the return code.
    ("sh echo hello; exit 4", Some(256)),
    // Without a buffer: shown, the condition code unchanged.
    ("status", None),
    // A script in the background.
    ("script s.txt", None),
];

/// Where the request table, the texts, the results and the buffers are.
const TABLE: usize = 0xC00;
const RESULTS: usize = 0xD00;
const TEXTS: usize = 0xE00;
const BUFFERS: usize = 0x1000;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; BUFFERS + 0x100 * REQUESTS.len()];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    // IPL PSW: BC mode, disabled, X'800'.
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    // Program new PSW: a disabled wait with X'BAD'.
    put(&mut m, 104, &[0x00, 0x02, 0, 0, 0, 0, 0x0B, 0xAD]);
    let n = REQUESTS.len() as u8;
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x41, 0x70, 0x0C, 0x00]), // LA    7,TABLE
        (0x804, &[0x41, 0x80, 0x0D, 0x00]), // LA    8,RESULTS
        (0x808, &[0x41, 0x90, 0x00, n]),    // LA    9,n
        (0x80C, &[0x98, 0x25, 0x70, 0x00]), // LM    2,5,0(7)
        (0x810, &[0x83, 0x24, 0x00, 0x08]), // DIAG  2,4,X'008'
        (0x814, &[0x05, 0x60]),             // BALR  6,0 (the cc in bits 2-3)
        (0x816, &[0x90, 0x46, 0x80, 0x00]), // STM   4,6,0(8)
        (0x81A, &[0x41, 0x77, 0x00, 0x10]), // LA    7,16(7)
        (0x81E, &[0x41, 0x88, 0x00, 0x10]), // LA    8,16(8)
        (0x822, &[0x46, 0x90, 0x08, 0x0C]), // BCT   9,X'80C'
        (0x826, &[0x82, 0x00, 0x0A, 0x20]), // LPSW  X'A20'
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    put(&mut m, 0xA20, &[0x00, 0x02, 0, 0, 0, 0, 0x0A, 0xBC]);
    // The table: text, buffer, Ry, Ry+1 (R2 to R5).
    let mut text_at = TEXTS;
    for (k, (text, buffer)) in REQUESTS.iter().enumerate() {
        let text: Vec<u8> = text
            .split('\n')
            .map(ebcdic::encode)
            .collect::<Vec<_>>()
            .join(&0x15);
        put(&mut m, text_at, &text);
        let buffer_at = (BUFFERS + 0x100 * k) as u32;
        let flags = if buffer.is_some() { 0x4000_0000 } else { 0 };
        let entry = [
            text_at as u32,
            buffer_at,
            flags | text.len() as u32,
            buffer.unwrap_or(0xEEEE),
        ];
        let entry: Vec<u8> = entry.iter().flat_map(|w| w.to_be_bytes()).collect();
        put(&mut m, TABLE + 16 * k, &entry);
        text_at += text.len().next_multiple_of(16);
    }
    m
}

/// A request's results: the return code, Ry+1, the condition code, and
/// the response's lines.
#[derive(Debug, PartialEq)]
struct Result {
    code: u32,
    after: u32,
    cc: u8,
    lines: Vec<String>,
}

fn results(dump: &[u8], k: usize) -> Result {
    let word = |at: usize| u32::from_be_bytes(dump[at..at + 4].try_into().unwrap());
    let at = RESULTS + 16 * k;
    let buffer = &dump[BUFFERS + 0x100 * k..BUFFERS + 0x100 * (k + 1)];
    let stored = buffer.iter().rposition(|b| *b == 0x15).map_or(0, |p| p + 1);
    Result {
        code: word(at),
        after: word(at + 4),
        cc: ((word(at + 8) >> 28) & 3) as u8,
        lines: buffer[..stored]
            .split(|b| *b == 0x15)
            .filter(|l| !l.is_empty())
            .map(ebcdic::decode)
            .collect(),
    }
}

#[test]
fn a_program_gives_commands() {
    let dir = directory("diagnose");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"DIAG8\"\nmodel = \"3033\"\nstorage = 1\nfacilities = [\"diag8\"]\n\n\
         [tn3270]\nport = 0\n\n[diag8]\nshell = true\n",
    );
    write(
        "emio.toml",
        "[device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='DIAG8 TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    // The script waits for the program's disabled wait, dumps storage and
    // ends the run: commands a script started by the program may give.
    write(
        "s.txt",
        "# the test's script\nwait \"disabled wait\" 30\ndump out\nquit\n",
    );
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    // Started elsewhere: the paths are the CPC directory's.
    let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let messages = String::from_utf8_lossy(&out.stderr);
    let dump = std::fs::read(dir.join("out")).unwrap_or_else(|e| panic!("{e}\n{messages}"));
    assert!(
        messages.contains("disabled wait, PSW 0002000080000ABC"),
        "{messages}"
    );
    // Each command shown, the script's steps too.
    for shown in [
        "FE0309I DIAGNOSE X'008': display gpr",
        "FE0309I DIAGNOSE X'008': bogus",
        "FE0309I DIAGNOSE X'008': sh echo hello; exit 4",
        "FE0304I CPU 0 Operating",
        "FE0311I script s.txt started, 3 steps",
        "FE0311I script s.txt: dump out",
    ] {
        assert!(messages.contains(shown), "{shown}\n{messages}");
    }
    // Not after the command that failed.
    assert_eq!(messages.matches("DIAGNOSE X'008': display gpr").count(), 2);

    let gpr = results(&dump, 0);
    assert_eq!((gpr.code, gpr.cc), (0, 0), "{gpr:?}");
    let first = format!(
        "FE0306I GPR 0-3 00000000 00000000 {:08X} {:08X}",
        TEXTS, BUFFERS
    );
    assert_eq!(gpr.lines.len(), 4, "{gpr:?}");
    assert_eq!(gpr.lines[0], first);
    assert!(gpr.lines[1].starts_with("        GPR 4-7 4000000B 00000100 "));
    let length: usize = gpr.lines.iter().map(|l| l.len() + 1).sum();
    assert_eq!(gpr.after as usize, length);

    // 60 bytes take the first line only; Ry+1 the bytes that did not fit.
    let short = results(&dump, 1);
    assert_eq!((short.code, short.cc), (0, 1), "{short:?}");
    assert_eq!(short.lines.len(), 1);
    assert_eq!(short.after as usize, length - (short.lines[0].len() + 1));

    let quit = results(&dump, 2);
    assert_eq!((quit.code, quit.cc), (310, 0), "{quit:?}");
    assert!(quit.lines[0].starts_with("FE0310E quit controls the machine"));

    let failed = results(&dump, 3);
    assert_eq!((failed.code, failed.cc), (300, 0), "{failed:?}");
    assert_eq!(failed.lines.len(), 2);
    assert!(failed.lines[0].starts_with("FE0306I 000E00"));
    assert!(failed.lines[1].starts_with("FE0300E unknown command \"bogus\""));

    let escape = results(&dump, 4);
    assert_eq!(escape.code, 310, "{escape:?}");
    assert!(!dir.join("../escape").exists());

    // Windows has no `sh`.
    #[cfg(unix)]
    assert_eq!(
        results(&dump, 5),
        Result {
            code: 4,
            after: 6,
            cc: 0,
            lines: vec!["hello".into()]
        }
    );

    // Without a buffer: Ry+1 and the condition code as they were (the cc
    // of the BALR before, which the program's LA and BCT left alone), and
    // nothing stored.
    let status = results(&dump, 6);
    assert_eq!((status.code, status.after, status.cc), (0, 0xEEEE, 0));
    assert!(status.lines.is_empty());
    let script = results(&dump, 7);
    assert_eq!((script.code, script.after), (0, 0xEEEE));
    assert!(out.status.success(), "{messages}");
    let _ = std::fs::remove_dir_all(&dir);
}
