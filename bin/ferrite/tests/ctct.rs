//! A CTCT pair (D76): devices 100 and 101, each connected to a
//! partner of this test, as MVSDDT's client talks to its server on TK5. A
//! program loaded by list-directed IPL reads a command on 100 (a block of
//! 1034 bytes for the default bufsize of 1024, which the partner sends in
//! two pieces); writes its first four bytes back on 101; and enters a
//! disabled wait.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::directory;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x2000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x01, 0x00]), // SIO   X'100' (read)
        (0x804, &[0x9D, 0x00, 0x01, 0x00]), // TIO   X'100'
        (0x808, &[0x47, 0x70, 0x08, 0x04]), // BNZ   *-4
        (0x80C, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x10]), // MVC   72(4),X'910'
        (0x812, &[0xD2, 0x03, 0x0B, 0x08, 0x0C, 0x08]), // MVC   X'B08'(4),X'C08'
        (0x818, &[0x9C, 0x00, 0x01, 0x01]), // SIO   X'101' (write)
        (0x81C, &[0x9D, 0x00, 0x01, 0x01]), // TIO   X'101'
        (0x820, &[0x47, 0x70, 0x08, 0x1C]), // BNZ   *-4
        (0x824, &[0x82, 0x00, 0x09, 0x00]), // LPSW  X'900'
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
    // Read 1034 bytes at X'C00'; Write the block at X'B00': hwOffset 12,
    // one segment of 10 bytes, its payload the command's first 4 bytes.
    put(
        &mut m,
        0xA00,
        &[0x02, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x04, 0x0A],
    );
    put(
        &mut m,
        0xA08,
        &[0x01, 0x00, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x0E],
    );
    put(
        &mut m,
        0xB00,
        &[
            0x00, 0x0C, 0x00, 0x0A, 0x08, 0x00, 0x00, 0x00, 0, 0, 0, 0, 0, 0,
        ],
    );
    m
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Writes the CPC directory with the 3088 pair 100/101 and `emio`.
fn cpc(name: &str, emio: &str) -> common::Scratch {
    let dir = directory(name);
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"CTCT\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write("emio.toml", emio);
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='CTCT TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,2))\n\
         \x20        IODEVICE ADDRESS=100,UNIT=3088,CUNUMBR=010\n\
         \x20        IODEVICE ADDRESS=101,UNIT=3088,CUNUMBR=010\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    dir
}

/// Runs the CPC for at most `limit`: its messages.
fn run(dir: &std::path::Path, limit: Duration) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + limit;
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_command_read_on_the_even_address_and_an_answer_on_the_odd() {
    let commands = TcpListener::bind("127.0.0.1:0").unwrap();
    let answers = TcpListener::bind("127.0.0.1:0").unwrap();
    let (r0, r1) = (
        commands.local_addr().unwrap().port(),
        answers.local_addr().unwrap().port(),
    );
    let (l0, l1) = (free_port(), free_port());
    let dir = cpc(
        "ctct",
        &format!(
            "[device.\"100\"]\nbackend = \"ctct\"\nlport = {l0}\nrhost = \"127.0.0.1\"\nrport = {r0}\n\
             [device.\"101\"]\nbackend = \"ctct\"\nlport = {l1}\nrhost = \"127.0.0.1\"\nrport = {r1}\n"
        ),
    );
    // The partner: a command of 1024 bytes in two pieces; the answer.
    let partner = std::thread::spawn(move || {
        let (mut c, from) = commands.accept().unwrap();
        assert_eq!(from.port(), l0);
        let (mut a, from) = answers.accept().unwrap();
        assert_eq!(from.port(), l1);
        a.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut command = b"DDT1".to_vec();
        command.resize(1024, 0x40);
        c.write_all(&command[..1000]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        c.write_all(&command[1000..]).unwrap();
        let mut answer = [0u8; 4];
        a.read_exact(&mut answer).unwrap();
        (c, a, answer)
    });
    let messages = run(&dir, Duration::from_secs(30));
    assert!(messages.contains("disabled wait"), "{messages}");
    assert!(!messages.contains("not attached"), "{messages}");
    for (d, r, l) in [(100, r0, l0), (101, r1, l1)] {
        let want = format!("FE0217I device {d}: CTCT connected to 127.0.0.1:{r} from port {l}");
        assert!(messages.contains(&want), "{want}\n{messages}");
    }
    let (_c, _a, answer): (TcpStream, TcpStream, [u8; 4]) = partner.join().unwrap();
    assert_eq!(&answer, b"DDT1");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn both_addresses_of_the_pair_are_ctct() {
    let dir = cpc(
        "ctct-pair",
        "[device.\"100\"]\nbackend = \"ctct\"\nlport = 1\nrhost = \"127.0.0.1\"\nrport = 2\n",
    );
    let messages = run(&dir, Duration::from_secs(30));
    assert!(
        messages.contains(
            "device 100: backend ctct, but device 101, the other address of its pair, is not ctct"
        ),
        "{messages}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bufsize_is_1_to_65527() {
    for (bufsize, want) in [
        (0, "bufsize 0 is not 1 to 65527"),
        (65528, "bufsize 65528 is not 1 to 65527"),
    ] {
        let dir = cpc(
            &format!("ctct-bufsize-{bufsize}"),
            &format!(
                "[device.\"100\"]\nbackend = \"ctct\"\nlport = 1\nrhost = \"127.0.0.1\"\nrport = 2\n\
                 bufsize = {bufsize}\n\
                 [device.\"101\"]\nbackend = \"ctct\"\nlport = 3\nrhost = \"127.0.0.1\"\nrport = 4\n"
            ),
        );
        let messages = run(&dir, Duration::from_secs(30));
        assert!(
            messages.contains(&format!("device 100: {want}")),
            "{messages}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
