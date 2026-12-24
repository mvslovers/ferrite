//! A CTCI pair with the built-in NAT (D73): devices 100 and
//! 101 of the network `lan`. A program loaded by list-directed IPL writes
//! a UDP datagram "PING" from the guest (192.168.200.1, port 1025) to the
//! host's address (192.168.200.2) on 101, which the NAT sends to an echo
//! server on the host's loopback address; reads the answer on 100; writes
//! a block that is not valid (count 1); prints the answer's data on the
//! 1403; and enters a disabled wait.

mod common;

use std::net::UdpSocket;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::directory;
use ferrite_media::ebcdic;

/// The block of one IPv4 UDP datagram from the guest to `port` of the
/// host's address.
fn block(port: u16, data: &[u8]) -> Vec<u8> {
    let total = (20 + 8 + data.len()) as u16;
    let mut ip = vec![
        0x45, 0, 0, 0, 0, 1, 0, 0, 64, 17, 0, 0, 192, 168, 200, 1, 192, 168, 200, 2,
    ];
    ip[2..4].copy_from_slice(&total.to_be_bytes());
    let mut sum: u32 = ip
        .chunks(2)
        .map(|w| u32::from(u16::from_be_bytes([w[0], w[1]])))
        .sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    ip[10..12].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    // UDP without a checksum.
    ip.extend_from_slice(&1025u16.to_be_bytes());
    ip.extend_from_slice(&port.to_be_bytes());
    ip.extend_from_slice(&((8 + data.len()) as u16).to_be_bytes());
    ip.extend_from_slice(&[0, 0]);
    ip.extend_from_slice(data);
    let mut b = (2 + 6 + ip.len() as u16).to_be_bytes().to_vec();
    b.extend_from_slice(&((ip.len() + 6) as u16).to_be_bytes());
    b.extend_from_slice(&[0x08, 0, 0, 0]);
    b.extend_from_slice(&ip);
    b.extend_from_slice(&[0, 0]);
    b
}

fn program(port: u16) -> Vec<u8> {
    let mut m = vec![0u8; 0x8000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x01, 0x01]), // SIO   X'101' (write)
        (0x804, &[0x9D, 0x00, 0x01, 0x01]), // TIO   X'101'
        (0x808, &[0x47, 0x70, 0x08, 0x04]), // BNZ   *-4
        (0x80C, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x10]), // MVC   72(4),X'910'
        (0x812, &[0x9C, 0x00, 0x01, 0x00]), // SIO   X'100' (read)
        (0x816, &[0x9D, 0x00, 0x01, 0x00]), // TIO   X'100'
        (0x81A, &[0x47, 0x70, 0x08, 0x16]), // BNZ   *-4
        (0x81E, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x14]), // MVC   72(4),X'914'
        (0x824, &[0x9C, 0x00, 0x01, 0x01]), // SIO   X'101' (count 1)
        (0x828, &[0x9D, 0x00, 0x01, 0x01]), // TIO   X'101'
        (0x82C, &[0x47, 0x70, 0x08, 0x28]), // BNZ   *-4
        (0x830, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x18]), // MVC   72(4),X'918'
        (0x836, &[0x9C, 0x00, 0x00, 0x0E]), // SIO   X'00E' (print)
        (0x83A, &[0x9D, 0x00, 0x00, 0x0E]), // TIO   X'00E'
        (0x83E, &[0x47, 0x70, 0x08, 0x3A]), // BNZ   *-4
        (0x842, &[0x82, 0x00, 0x09, 0x00]), // LPSW  X'900'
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
    put(&mut m, 0x918, &[0x00, 0x00, 0x0A, 0x18]);
    let w = block(port, &ebcdic::encode("PING"));
    let n = (w.len() as u16).to_be_bytes();
    // Write the block from X'3100'; Read up to X'5000' at X'4000' (SLI);
    // Write 1 byte; print the answer's 4 data bytes, after the block's
    // 2 + 6 + 20 + 8 bytes of headers.
    put(
        &mut m,
        0xA00,
        &[0x01, 0x00, 0x31, 0x00, 0x00, 0x00, n[0], n[1]],
    );
    put(
        &mut m,
        0xA08,
        &[0x02, 0x00, 0x40, 0x00, 0x20, 0x00, 0x50, 0x00],
    );
    put(
        &mut m,
        0xA10,
        &[0x01, 0x00, 0x31, 0x00, 0x20, 0x00, 0x00, 0x01],
    );
    put(
        &mut m,
        0xA18,
        &[0x09, 0x00, 0x40, 0x24, 0x00, 0x00, 0x00, 0x04],
    );
    put(&mut m, 0x3100, &w);
    m
}

#[test]
fn a_datagram_through_the_nat_and_its_answer() {
    // The host's echo server answers "PONG" in EBCDIC.
    let echo = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = echo.local_addr().unwrap().port();
    echo.set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let server = std::thread::spawn(move || {
        let mut b = [0u8; 64];
        let (n, from) = echo.recv_from(&mut b).ok()?;
        echo.send_to(&ebcdic::encode("PONG"), from).unwrap();
        Some(b[..n].to_vec())
    });
    let dir = directory("ctci");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"CTCI\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write(
        "emio.toml",
        "[device.\"100\"]\nbackend = \"ctci\"\nnetwork = \"lan\"\n\
         [device.\"101\"]\nbackend = \"ctci\"\nnetwork = \"lan\"\n\
         [device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n\
         [network.lan]\nguest = \"192.168.200.1\"\nhost = \"192.168.200.2\"\n\
         dns = \"127.0.0.1\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='CTCI TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,2))\n\
         \x20        IODEVICE ADDRESS=100,UNIT=3088,CUNUMBR=010\n\
         \x20        IODEVICE ADDRESS=101,UNIT=3088,CUNUMBR=010\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program(port)).unwrap();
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
    assert!(
        messages.contains(
            "FE0207I network lan: CTCI 100, 101, guest 192.168.200.1, host 192.168.200.2 (NAT); name server 127.0.0.1:53"
        ),
        "{messages}"
    );
    assert!(
        messages.contains("FE0216W device 101: count 1 is shorter than hwOffset"),
        "{messages}"
    );
    assert_eq!(server.join().unwrap(), Some(ebcdic::encode("PING")));
    let printed = std::fs::read_to_string(dir.join("prt.txt")).unwrap();
    assert_eq!(printed, "PONG\n");
    let _ = std::fs::remove_dir_all(&dir);
}
