//! A channel-to-channel adapter between two channels of one CPC (D67):
//! devices 100 and 200 are its two sides. A program loaded by
//! list-directed IPL reads on 200, which waits; takes the attention of 100;
//! writes "PING" on 100; waits until the read on 200 has ended; prints what
//! it read on the 1403; and enters a disabled wait.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::directory;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x3200];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x02, 0x00]), // SIO   X'200' (read)
        (0x804, &[0x9D, 0x00, 0x01, 0x00]), // TIO   X'100' (attention)
        (0x808, &[0x47, 0x70, 0x08, 0x04]), // BNZ   *-4
        (0x80C, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x10]), // MVC   72(4),X'910'
        (0x812, &[0x9C, 0x00, 0x01, 0x00]), // SIO   X'100' (write)
        (0x816, &[0x9D, 0x00, 0x02, 0x00]), // TIO   X'200'
        (0x81A, &[0x47, 0x70, 0x08, 0x16]), // BNZ   *-4
        (0x81E, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x14]), // MVC   72(4),X'914'
        (0x824, &[0x9C, 0x00, 0x00, 0x0E]), // SIO   X'00E' (print)
        (0x828, &[0x9D, 0x00, 0x00, 0x0E]), // TIO   X'00E'
        (0x82C, &[0x47, 0x70, 0x08, 0x28]), // BNZ   *-4
        (0x830, &[0x82, 0x00, 0x09, 0x00]), // LPSW  X'900'
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    put(
        &mut m,
        0x900,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xBC],
    );
    put(&mut m, 0x910, &[0x00, 0x00, 0x0A, 0x08]);
    put(&mut m, 0x914, &[0x00, 0x00, 0x0A, 0x10]);
    // Read 4 at X'3000'; Write 4 from X'3100' (SLI: equal counts give the
    // writer incorrect length); Write and space 1 of X'3000' on the 1403.
    put(
        &mut m,
        0xA00,
        &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04],
    );
    put(
        &mut m,
        0xA08,
        &[0x01, 0x00, 0x31, 0x00, 0x20, 0x00, 0x00, 0x04],
    );
    put(
        &mut m,
        0xA10,
        &[0x09, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x04],
    );
    put(&mut m, 0x3100, &ferrite_media::ebcdic::encode("PING"));
    m
}

#[test]
fn ping_through_the_adapter() {
    let dir = directory("ctca");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"CTCA\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write(
        "emio.toml",
        "[device.\"100\"]\nbackend = \"ctca\"\npeer = \"200\"\n\
         [device.\"200\"]\nbackend = \"ctca\"\npeer = \"100\"\n\
         [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='CTCA TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CHPID PATH=((02,2,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,1))\n\
         \x20        IODEVICE ADDRESS=100,UNIT=CTCA,CUNUMBR=010\n\
         \x20        CNTLUNIT CUNUMBR=020,PATH=02,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,1))\n\
         \x20        IODEVICE ADDRESS=200,UNIT=3088,CUNUMBR=020\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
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
    assert!(!messages.contains("not attached"), "{messages}");
    let printed = std::fs::read_to_string(dir.join("prt.txt")).unwrap();
    assert_eq!(printed, "PING\n");
    let _ = std::fs::remove_dir_all(&dir);
}
