//! The operator's look into the machine (D63): `display` of
//! storage (absolute, real, virtual), storage keys and registers, `store
//! status`, `dump`, and the dump at a disabled wait (`[diagnostics]` of
//! `cpc.toml`). A program loads CR0 and CR1 (4K pages, 64K segments,
//! the segment table at X'1000', page 1 of segment 0 at X'5000', page 0
//! invalid) and the GPRs with known values, sets the prefix X'8000', and
//! enters a disabled wait.

mod common;

use std::io::Write;
use std::process::Child;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use common::{Run, cpc, directory, ended, start_with};

/// The GPRs the program loads: C1C2C3C4 ("ABCD" in EBCDIC), then
/// 00000001 to 0000000F.
fn gprs() -> [u32; 16] {
    let mut r = [0; 16];
    r[0] = 0xC1C2_C3C4;
    for (i, g) in r.iter_mut().enumerate().skip(1) {
        *g = i as u32;
    }
    r
}

/// The program, loaded at 0 by list-directed IPL.
fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x9000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]); //            IPL PSW: BC, disabled
    put(&mut m, 0x800, &[0xB7, 0x01, 0x09, 0x00]); //               LCTL  0,1,X'900'
    put(&mut m, 0x804, &[0x98, 0x0F, 0x0A, 0x00]); //               LM    0,15,X'A00'
    put(&mut m, 0x808, &[0xB2, 0x10, 0x0C, 0x00]); //               SPX   X'C00'
    // From here real X'0000'-X'0FFF' is absolute X'8000'-X'8FFF'.
    put(&mut m, 0x880C, &[0x82, 0x00, 0x0B, 0x00]); //              LPSW  X'B00'
    put(&mut m, 0xC00, &0x0000_8000u32.to_be_bytes()); //           the prefix
    put(&mut m, 0x8B00, &[0x00, 0x02, 0, 0, 0, 0, 0x01, 0x23]); //  the wait PSW
    // Shown with the ILC of the LPSW (2, X'80'), as store status stores
    // the PSW (a model choice: the ILC is unpredictable).
    // "PREFIXED" in EBCDIC at real X'10', absolute X'8010'.
    put(
        &mut m,
        0x8010,
        &[0xD7, 0xD9, 0xC5, 0xC6, 0xC9, 0xE7, 0xC5, 0xC4],
    );
    put(&mut m, 0x900, &0x0080_0000u32.to_be_bytes()); //           CR0: 4K pages, 64K segments
    put(&mut m, 0x904, &0x0000_1000u32.to_be_bytes()); //           CR1: segment table X'1000'
    for (i, g) in gprs().iter().enumerate() {
        put(&mut m, 0xA00 + 4 * i, &g.to_be_bytes());
    }
    put(&mut m, 0x1000, &0xF000_1100u32.to_be_bytes()); //          segment 0: page table X'1100', 16 pages
    put(&mut m, 0x1100, &0x0008u16.to_be_bytes()); //               page 0 invalid
    put(&mut m, 0x1102, &0x0050u16.to_be_bytes()); //               page 1 at X'5000'
    put(&mut m, 0x1104, &0x0000u16.to_be_bytes()); //               page 2 at X'0000', the prefix area
    // "VIRTUAL PAGE ONE" in EBCDIC at X'5230'.
    put(
        &mut m,
        0x5230,
        &[
            0xE5, 0xC9, 0xD9, 0xE3, 0xE4, 0xC1, 0xD3, 0x40, 0xD7, 0xC1, 0xC7, 0xC5, 0x40, 0xD6,
            0xD5, 0xC5,
        ],
    );
    m
}

/// A CPC directory with this program; `extra` goes into `cpc.toml`.
fn bed(name: &str, cpus: u16, extra: &str) -> common::Scratch {
    let dir = directory(name);
    cpc(&dir);
    std::fs::write(
        dir.join("cpc.toml"),
        format!(
            "name = \"INSPECT\"\nmodel = \"3033\"\nstorage = 1\ncpus = {cpus}\n\n[tn3270]\nport = 0\n{extra}"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    dir
}

/// Waits for a line of standard error that contains `text`, among the
/// lines after `from`; the index of the line.
fn line(received: &Receiver<String>, seen: &mut Vec<String>, from: usize, text: &str) -> usize {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(i) = seen.iter().skip(from).position(|l| l.contains(text)) {
            return from + i;
        }
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "no line with {text:?}: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// A command, and the lines up to and including the one with `text`.
fn ask(
    child: &mut Child,
    received: &Receiver<String>,
    seen: &mut Vec<String>,
    command: &str,
    text: &str,
) -> String {
    let from = seen.len();
    writeln!(child.stdin.as_mut().unwrap(), "{command}").unwrap();
    let at = line(received, seen, from, text);
    // The rest of a message of several lines comes with it.
    thread::sleep(Duration::from_millis(100));
    seen.extend(received.try_iter());
    seen[at..].join("\n")
}

fn quit(mut child: Run, received: &Receiver<String>, mut seen: Vec<String>) {
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
}

#[test]
fn display_store_status_and_dump() {
    let dir = bed("inspect", 1, "");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, 0, "FE0210W");
    let c = &mut child;
    let r = &received;
    let s = &mut seen;

    // Registers.
    let out = ask(c, r, s, "display gpr", "FE0306I");
    assert!(
        out.contains("GPR 0-3 C1C2C3C4 00000001 00000002 00000003"),
        "{out}"
    );
    assert!(
        out.contains("GPR C-F 0000000C 0000000D 0000000E 0000000F"),
        "{out}"
    );
    let out = ask(c, r, s, "display psw", "FE0306I");
    assert!(out.contains("CPU 0 PSW 00020000 80000123"), "{out}");
    let out = ask(c, r, s, "display cr cpu 0", "FE0306I");
    assert!(out.contains("CR 0-3 00800000 00001000"), "{out}");
    let out = ask(c, r, s, "display cpu", "FE0306I");
    assert!(
        out.contains("CPU 0 disabled_wait, PSW 00020000 80000123, prefix 00008000"),
        "{out}"
    );
    let out = ask(c, r, s, "display prefix", "FE0306I");
    assert!(out.contains("CPU 0 prefix 00008000"), "{out}");
    // Real X'10' under the prefix X'8000' is absolute X'8010'; real X'8010'
    // is absolute X'10'.
    let out = ask(c, r, s, "display storage real 10 8", "FE0306I");
    assert!(
        out.contains("000010 (absolute 008010)  D7D9C5C6 C9E7C5C4"),
        "{out}"
    );
    assert!(out.contains("*PREFIXED"), "{out}");
    // The same by the short forms.
    let long = ask(c, r, s, "display storage real 10.8", "FE0306I");
    for line in ["dr 10.8", "d s r 10.8", "dr 10 8 cpu 0"] {
        assert_eq!(ask(c, r, s, line, "FE0306I"), long, "{line}");
    }
    let out = ask(c, r, s, "display storage real 8010 8", "FE0306I");
    assert!(out.contains("008010 (absolute 000010)"), "{out}");

    // Storage: virtual X'1230' is real X'5230'.
    let out = ask(c, r, s, "display storage virtual 1230 10", "FE0306I");
    assert!(
        out.contains("001230 (real 005230, absolute 005230)  E5C9D9E3 E4C1D340 D7C1C7C5 40D6D5C5  *VIRTUAL PAGE ONE*"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage real 5230 10", "FE0306I");
    assert!(out.contains("005230 (absolute 005230)  E5C9D9E3"), "{out}");
    let out = ask(c, r, s, "display storage abs 5234", "FE0306I");
    // Whole lines: without a length X'40' bytes from X'5234', to X'5273'.
    assert!(out.contains("005230  E5C9D9E3"), "{out}");
    assert!(out.contains("005270  00000000"), "{out}");
    assert!(!out.contains("005280"), "{out}");
    // Virtual X'2010' is real X'10', under the prefix absolute X'8010'.
    let out = ask(c, r, s, "display storage virtual 2010 8", "FE0306I");
    assert!(
        out.contains("002010 (real 000010, absolute 008010)  D7D9C5C6 C9E7C5C4"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage virt 10", "FE0306I");
    assert!(
        out.contains("000010  page-translation exception (page invalid, entry at 001100)"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage virt 100000", "FE0306I");
    assert!(
        out.contains("segment-translation exception (segment-table length"),
        "{out}"
    );
    let out = ask(c, r, s, "display key 800", "FE0306I");
    assert!(
        out.contains("000800 key 0, fetch protection 0, reference 1"),
        "{out}"
    );
    // The console shows at most X'1000' bytes at a time; an order of the
    // control connection takes up to 64K (D229 step 3b).
    let out = ask(c, r, s, "display storage absolute 0 1001", "FE0300E");
    assert!(out.contains("the length is 1 to 1000"), "{out}");
    let out = ask(c, r, s, "display storage elsewhere 0", "FE0300E");
    assert!(out.contains("absolute, real or virtual"), "{out}");

    // The dump: storage, keys, states.
    let file = dir.join("d1");
    let out = ask(c, r, s, &format!("dump {}", file.display()), "FE0308I");
    assert!(out.contains(": 1048576 bytes of storage"), "{out}");
    let storage = std::fs::read(&file).unwrap();
    assert_eq!(storage.len(), 0x10_0000);
    assert_eq!(&storage[0x5230..0x5234], &[0xE5, 0xC9, 0xD9, 0xE3]);
    let keys = std::fs::read(dir.join("d1.keys")).unwrap();
    assert_eq!(keys.len(), 0x10_0000 / 2048);
    // The program's block was referenced (key 0, R on: X'04').
    assert_eq!(keys[0x800 / 2048] & 0xF6, 0x04);
    let text = std::fs::read_to_string(dir.join("d1.txt")).unwrap();
    assert!(text.starts_with("FERRITE DUMP 1\n"), "{text}");
    assert!(text.contains("\nSTORAGE 00100000\n"), "{text}");
    assert!(
        text.contains("\nCPU 0 disabled_wait PSW 0002000080000123 PREFIX 00008000\n"),
        "{text}"
    );
    assert!(text.contains("\nGPR C1C2C3C4 00000001 00000002"), "{text}");
    assert!(text.contains("\nCR 00800000 00001000 "), "{text}");

    // Alter needs every CPU stopped; refused, it changes nothing.
    let out = ask(c, r, s, "alter storage abs 5234 C1C2C3C4", "FE0300E");
    assert!(out.contains("CPU 0 is not stopped"), "{out}");
    let out = ask(c, r, s, "display storage abs 5230 8", "FE0306I");
    assert!(out.contains("005230  E5C9D9E3 E4C1D340"), "{out}");

    // Store status needs the stopped state; then the GPRs are at X'180'.
    let out = ask(c, r, s, "store status", "FE0300E");
    assert!(out.contains("is not stopped"), "{out}");
    ask(c, r, s, "stop", "FE0211I");
    ask(c, r, s, "store status", "FE0307I");
    let out = ask(c, r, s, "display storage abs 180 10", "FE0306I");
    assert!(
        out.contains("000180  C1C2C3C4 00000001 00000002 00000003"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage abs 100 8", "FE0306I");
    assert!(out.contains("000100  00020000 80000123"), "{out}");

    // Alter, the CPU stopped: absolute, the bytes in two words; the keys
    // stay as they are.
    let keys = ask(c, r, s, "display key 5000 800", "FE0306I");
    let out = ask(c, r, s, "alter storage abs 5234 C1C2 c3c4", "FE0315I");
    assert!(out.contains("005234  4 bytes altered"), "{out}");
    let out = ask(c, r, s, "display storage abs 5230 10", "FE0306I");
    assert!(
        out.contains("005230  E5C9D9E3 C1C2C3C4 D7C1C7C5 40D6D5C5"),
        "{out}"
    );
    let after = ask(c, r, s, "display key 5000 800", "FE0306I");
    assert_eq!(keys.lines().nth(1), after.lines().nth(1), "{keys}\n{after}");
    // Real X'10' is absolute X'8010' under the prefix X'8000'.
    let out = ask(c, r, s, "alter storage real 10 F1F2", "FE0315I");
    assert!(
        out.contains("000010 (absolute 008010)  2 bytes altered"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage abs 8010 4", "FE0306I");
    assert!(out.contains("008010  F1F2C5C6"), "{out}");
    // Virtual X'1FFE'-X'2001' crosses from page 1 (real X'5000') to page 2
    // (real 0, absolute X'8000'): two pieces.
    let out = ask(c, r, s, "alter storage virtual 1FFE 01020304", "FE0315I");
    assert!(
        out.contains("001FFE (real 005FFE, absolute 005FFE)  2 bytes altered"),
        "{out}"
    );
    assert!(
        out.contains("002000 (real 000000, absolute 008000)  2 bytes altered"),
        "{out}"
    );
    let out = ask(c, r, s, "display storage abs 5FF0 10", "FE0306I");
    assert!(
        out.contains("005FF0  00000000 00000000 00000000 00000102"),
        "{out}"
    );
    // The count is decimal.
    let sixteen = format!("alter storage abs 9000 {}", "00".repeat(16));
    let out = ask(c, r, s, &sixteen, "FE0315I");
    assert!(out.contains("009000  16 bytes altered"), "{out}");
    let out = ask(c, r, s, "alter storage abs 9000 00", "FE0315I");
    assert!(out.contains("009000  1 byte altered"), "{out}");
    let out = ask(c, r, s, "display storage abs 8000 4", "FE0306I");
    assert!(out.contains("008000  0304"), "{out}");
    // A page that does not translate, or bytes beyond storage: nothing
    // altered, also not the bytes before them.
    let out = ask(c, r, s, "alter storage virtual FFE 0A0B0C0D", "FE0300E");
    assert!(out.contains("page-translation exception"), "{out}");
    assert!(out.contains("nothing altered"), "{out}");
    let out = ask(c, r, s, "alter storage abs FFFFE 0A0B0C0D", "FE0300E");
    assert!(out.contains("beyond storage; nothing altered"), "{out}");
    let out = ask(c, r, s, "display storage abs FFFF0 10", "FE0306I");
    assert!(
        out.contains("0FFFF0  00000000 00000000 00000000 00000000"),
        "{out}"
    );
    let out = ask(c, r, s, "alter storage abs 100 ABC", "FE0300E");
    assert!(out.contains("even number of hex digits"), "{out}");
    let out = ask(c, r, s, "alter storage abs 100", "FE0300E");
    assert!(out.contains("alter storage absolute|real|virtual"), "{out}");

    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each disabled wait gives the next numbered dump in the directory.
#[test]
fn dump_at_a_disabled_wait() {
    let dir = bed(
        "inspect-wait",
        1,
        "\n[diagnostics]\ndump_on_disabled_wait = \"dumps\"\n",
    );
    for n in 1..=2 {
        let (child, received) = start_with(&dir, &[]);
        let mut seen = Vec::new();
        let at = line(&received, &mut seen, 0, "FE0214I");
        let want = format!("wait-{n:03}");
        assert!(seen[at].contains(&want), "{seen:?}");
        let text = std::fs::read_to_string(dir.join("dumps").join(format!("{want}.txt"))).unwrap();
        assert!(
            text.contains("CPU 0 disabled_wait PSW 0002000080000123"),
            "{text}"
        );
        assert!(dir.join("dumps").join(&want).exists());
        assert!(dir.join("dumps").join(format!("{want}.keys")).exists());
        quit(child, &received, seen);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A disabled wait's dump in `dumps/` lies in the dumps directory that
/// `[diagnostics] dumps` names (D247 Q6).
#[test]
fn dump_at_a_disabled_wait_in_the_dumps_directory() {
    let dir = bed(
        "inspect-wait-dumps",
        1,
        "\n[diagnostics]\ndumps = \"kept\"\ndump_on_disabled_wait = \"dumps/waits\"\n",
    );
    let (child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = line(&received, &mut seen, 0, "FE0214I");
    assert!(seen[at].contains("wait-001"), "{seen:?}");
    let waits = dir.join("kept").join("waits");
    assert!(waits.join("wait-001.txt").is_file(), "{seen:?}");
    assert!(!dir.join("dumps").exists());
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With two CPUs, `display cpu` and the dump have both.
#[test]
fn two_cpus() {
    let dir = bed("inspect-mp", 2, "");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, 0, "FE0210W");
    let out = ask(&mut child, &received, &mut seen, "display cpu", "FE0306I");
    assert!(out.contains("CPU 0 disabled_wait"), "{out}");
    assert!(out.contains("CPU 1 stopped"), "{out}");
    let out = ask(
        &mut child,
        &received,
        &mut seen,
        "display gpr cpu 1",
        "FE0306I",
    );
    assert!(out.contains("GPR 0-3 00000000"), "{out}");
    let out = ask(
        &mut child,
        &received,
        &mut seen,
        "display psw cpu 2",
        "FE0300E",
    );
    assert!(out.contains("no CPU 2"), "{out}");
    let file = dir.join("d2");
    ask(
        &mut child,
        &received,
        &mut seen,
        &format!("dump {}", file.display()),
        "FE0308I",
    );
    let text = std::fs::read_to_string(dir.join("d2.txt")).unwrap();
    assert!(text.contains("\nCPU 0 disabled_wait PSW"), "{text}");
    assert!(text.contains("\nCPU 1 stopped PSW"), "{text}");
    assert_eq!(text.matches("\nGPR ").count(), 2, "{text}");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The alter of a stopped CPU's registers (D244 Q3): FE0322I gives the
/// registers altered as the CPU holds them after it, and `display` agrees;
/// refused, with nothing altered, for a CPU not stopped, a register the
/// set does not have, a prefix area beyond storage and a value of the
/// wrong width.
#[test]
fn alter_registers() {
    let dir = bed("inspect-alter", 2, "");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, 0, "FE0210W");
    let c = &mut child;
    let r = &received;
    let s = &mut seen;
    let out = ask(c, r, s, "alter gpr 3 0000ABCD 00000001 cpu 1", "FE0322I");
    assert!(
        out.contains("FE0322I CPU 1 altered: GPR 3 0000ABCD 4 00000001"),
        "{out}"
    );
    let out = ask(c, r, s, "display gpr cpu 1", "FE0306I");
    assert!(
        out.contains("GPR 0-3 00000000 00000000 00000000 0000ABCD"),
        "{out}"
    );
    assert!(out.contains("GPR 4-7 00000001 00000000"), "{out}");
    let out = ask(c, r, s, "alter psw 00080000 00001000 cpu 1", "FE0322I");
    assert!(
        out.contains("CPU 1 altered: PSW 00080000 00001000"),
        "{out}"
    );
    // As SET PREFIX sets it: bits 8-19 of the value.
    let out = ask(c, r, s, "alter prefix 00011FFF cpu 1", "FE0322I");
    assert!(out.contains("CPU 1 altered: prefix 00011000"), "{out}");
    let out = ask(c, r, s, "alter prefix 00100000 cpu 1", "FE0300E");
    assert!(
        out.contains(
            "CPU 1 prefix: the prefix area at 00100000 lies beyond storage; nothing altered"
        ),
        "{out}"
    );
    let out = ask(c, r, s, "display prefix cpu 1", "FE0306I");
    assert!(out.contains("CPU 1 prefix 00011000"), "{out}");
    let out = ask(c, r, s, "alter fpr 1 0000000000000000 cpu 1", "FE0300E");
    assert!(
        out.contains("CPU 1 fpr: the set has no register 1; nothing altered"),
        "{out}"
    );
    let out = ask(c, r, s, "alter gpr 1 0001 cpu 1", "FE0300E");
    assert!(out.contains("a value is 8 hex digits"), "{out}");
    // CPU 0 is in its disabled wait, which is the operating state.
    let out = ask(c, r, s, "alter gpr 1 00000001", "FE0300E");
    assert!(
        out.contains("CPU 0 is not stopped: registers are altered in the stopped state (stop 0)"),
        "{out}"
    );
    let out = ask(c, r, s, "display gpr", "FE0306I");
    assert!(out.contains("GPR 0-3 C1C2C3C4 00000001"), "{out}");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The check-stop state by the operator's command (D118 Q1, Q4): FE0226W,
/// `status` and `display cpu` show it, the start and stop
/// keys are not effective in it, `store status` needs the stopped state,
/// and a CPU reset (`reset normal`) leaves it for the stopped state.
#[test]
fn checkstop() {
    let dir = bed("inspect-checkstop", 2, "");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, 0, "FE0210W");
    let out = ask(&mut child, &received, &mut seen, "checkstop 1", "FE0226W");
    assert!(out.contains("FE0226W CPU 1: check stop"), "{out}");
    let out = ask(&mut child, &received, &mut seen, "status 1", "FE0304I");
    assert!(out.contains("CPU 1 check stop, PSW"), "{out}");
    let out = ask(&mut child, &received, &mut seen, "display cpu 1", "FE0306I");
    assert!(out.contains("CPU 1 check_stop"), "{out}");
    for command in ["start 1", "stop 1"] {
        let out = ask(&mut child, &received, &mut seen, command, "FE0300E");
        assert!(out.contains("CPU 1 is in the check-stop state"), "{out}");
    }
    let out = ask(
        &mut child,
        &received,
        &mut seen,
        "store status cpu 1",
        "FE0300E",
    );
    assert!(out.contains("check-stop state: reset normal"), "{out}");
    ask(
        &mut child,
        &received,
        &mut seen,
        "reset normal",
        "FE0211I CPU 1 stopped",
    );
    let out = ask(&mut child, &received, &mut seen, "status 1", "FE0304I");
    assert!(out.contains("CPU 1 Stopped, PSW"), "{out}");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program that reads virtual X'1000' into GPR 5 in a loop, DAT on:
/// page 0 at real 0, page 1 at real X'5000' (X'11111111'); at real
/// X'6000' X'22222222'.
fn tlb_program() -> Vec<u8> {
    let mut m = vec![0u8; 0x7000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]); //             IPL PSW: BC, disabled
    put(&mut m, 0x800, &[0xB7, 0x01, 0x09, 0x00]); //               LCTL  0,1,X'900'
    put(&mut m, 0x804, &[0x82, 0x00, 0x0A, 0x00]); //               LPSW  X'A00'
    put(&mut m, 0x810, &[0x41, 0x10, 0x0F, 0xFF]); //               LA    1,X'FFF'
    put(&mut m, 0x814, &[0x41, 0x10, 0x10, 0x01]); //               LA    1,1(,1)
    put(&mut m, 0x818, &[0x58, 0x50, 0x10, 0x00]); //               L     5,0(,1)
    put(&mut m, 0x81C, &[0x47, 0xF0, 0x08, 0x18]); //               B     X'818'
    put(&mut m, 0x900, &0x0080_0000u32.to_be_bytes()); //           CR0: 4K pages, 64K segments
    put(&mut m, 0x904, &0x0000_1000u32.to_be_bytes()); //           CR1: segment table X'1000'
    put(&mut m, 0xA00, &[0x04, 0x08, 0, 0, 0, 0, 0x08, 0x10]); //   EC, DAT on, X'810'
    put(&mut m, 0x1000, &0xF000_1100u32.to_be_bytes()); //          segment 0: page table X'1100'
    put(&mut m, 0x1100, &0x0000u16.to_be_bytes()); //               page 0 at 0
    put(&mut m, 0x1102, &0x0050u16.to_be_bytes()); //               page 1 at X'5000'
    for p in 2..16 {
        put(&mut m, 0x1100 + 2 * p, &0x0008u16.to_be_bytes()); //  invalid
    }
    put(&mut m, 0x5000, &0x1111_1111u32.to_be_bytes());
    put(&mut m, 0x6000, &0x2222_2222u32.to_be_bytes());
    m
}

/// After alter the CPU translates by the tables as they are now: page 1
/// moved to X'6000' by altering its page-table entry, the loop reads
/// X'22222222' (with the TLB of before, X'11111111').
#[test]
fn alter_clears_the_tlb() {
    let dir = bed("inspect-tlb", 1, "");
    std::fs::write(dir.join("prog.bin"), tlb_program()).unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, 0, "FE0201I");
    let c = &mut child;
    let r = &received;
    let s = &mut seen;
    thread::sleep(Duration::from_millis(300));
    ask(c, r, s, "stop", "FE0211I");
    let out = ask(c, r, s, "display gpr", "FE0306I");
    assert!(out.contains("GPR 4-7 00000000 11111111"), "{out}");
    ask(c, r, s, "alter storage abs 1102 0060", "FE0315I");
    ask(c, r, s, "start", "FE0301I");
    thread::sleep(Duration::from_millis(300));
    ask(c, r, s, "stop", "FE0211I");
    let out = ask(c, r, s, "display gpr", "FE0306I");
    assert!(out.contains("GPR 4-7 00000000 22222222"), "{out}");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}
