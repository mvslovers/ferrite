//! A 3287 at 0C7 on a local 3274 with a print file (D66): a
//! program loaded by list-directed IPL writes a printout with Start Print
//! and enters a disabled wait; `ferrite run` ends, and the print file has
//! the printout as text.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::directory;

/// The program at 0: the IPL PSW to X'800'; SIO X'0C7' with the CAW at
/// 72 to the CCW at X'A00', Erase/Write of `first` at X'B00'; TIO until
/// the device end is taken; SIO of the CCW at X'A08', a Write of `second`
/// at X'B80' in a chain of its own; then a disabled wait (X'ABC').
fn program(first: &[u8], second: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; 0xC00];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    put(&mut m, 0x800, &[0x9C, 0x00, 0x00, 0xC7]); // SIO   X'0C7'
    put(&mut m, 0x804, &[0x9D, 0x00, 0x00, 0xC7]); // TIO   X'0C7'
    put(&mut m, 0x808, &[0x47, 0x70, 0x08, 0x04]); // BNZ   *-4
    put(&mut m, 0x80C, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x10]); // MVC 72(4),X'910'
    put(&mut m, 0x812, &[0x9C, 0x00, 0x00, 0xC7]); // SIO   X'0C7'
    put(&mut m, 0x816, &[0x82, 0x00, 0x09, 0x00]); // LPSW  X'900'
    put(
        &mut m,
        0x900,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xBC],
    );
    put(&mut m, 0x910, &[0x00, 0x00, 0x0A, 0x08]);
    for (at, command, data, stream) in
        [(0xA00, 0x05, 0xB00u16, first), (0xA08, 0x01, 0xB80, second)]
    {
        let [c0, c1] = (stream.len() as u16).to_be_bytes();
        let [d0, d1] = data.to_be_bytes();
        put(&mut m, at, &[command, 0x00, d0, d1, 0x20, 0x00, c0, c1]);
        put(&mut m, usize::from(data), stream);
    }
    m
}

#[test]
fn a_printout_into_the_print_file() {
    let dir = directory("printer3287");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"PRT3287\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [device.\"0C7\"]\nprint_line = 40\n",
    );
    write(
        "emio.toml",
        "[device.\"0C7\"]\nbackend = \"print-file\"\npath = \"prt0c7.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='3287 TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3274,              X\n\
         \x20              UNITADD=((C7,1))\n\
         \x20        IODEVICE ADDRESS=0C7,UNIT=3287,CUNUMBR=001\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    // WCC X'48' (reset, Start Print), unformatted: "HELLO", NL, then 45
    // characters on a line of 40, EM. Then a Write of "B" and EM with
    // Start Print in a new chain: it starts at the cursor, address 0, so
    // only "B" prints (the print file passes the chain's end on).
    let mut first = vec![0x48];
    first.extend(ferrite_media::ebcdic::encode("HELLO"));
    first.push(0x15);
    first.extend(ferrite_media::ebcdic::encode(&"X".repeat(45)));
    first.push(0x19);
    let second = [0x48, 0xC2, 0x19];
    std::fs::write(dir.join("prog.bin"), program(&first, &second)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    let messages = String::from_utf8_lossy(&out.stderr);
    assert!(messages.contains("disabled wait"), "{messages}");
    assert!(!messages.contains("not modelled"), "{messages}");
    let printed = std::fs::read_to_string(dir.join("prt0c7.txt")).unwrap();
    assert_eq!(
        printed,
        format!("HELLO\n{}\n{}\nB\n", "X".repeat(40), "X".repeat(5))
    );
    let _ = std::fs::remove_dir_all(&dir);
}
