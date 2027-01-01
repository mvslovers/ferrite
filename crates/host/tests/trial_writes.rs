//! A trial: what a connection takes while its other end reads nothing.
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

fn run(name: &'static str, send_buffer: Option<usize>, block: usize, gap: u64) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut s = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    socket2::SockRef::from(&peer)
        .set_recv_buffer_size(1 << 17)
        .unwrap();
    let own = socket2::SockRef::from(&s);
    println!("{name}: send buffer {:?}", own.send_buffer_size());
    if let Some(n) = send_buffer {
        own.set_send_buffer_size(n).unwrap();
    }
    drop(own);
    let start = Instant::now();
    thread::spawn(move || {
        let data = vec![1u8; block];
        let mut total = 0;
        loop {
            let at = Instant::now();
            let n = match s.write(&data) {
                Ok(n) => n,
                Err(e) => {
                    println!("{name}: {e}");
                    return;
                }
            };
            total += n;
            if at.elapsed() > Duration::from_millis(50) || total < 4 * block {
                println!(
                    "{name}: at {:?} took {n} after {:?}, {total} in all",
                    start.elapsed(),
                    at.elapsed()
                );
            }
            thread::sleep(Duration::from_millis(gap));
        }
    });
    thread::sleep(Duration::from_secs(75));
    drop(peer);
}

#[test]
fn trial() {
    let runs = [
        ("default, 64 KiB", None, 1 << 16, 0),
        ("default, 64 KiB, each 100 ms", None, 1 << 16, 100),
        ("64 KiB buffer, 64 KiB", Some(1 << 16), 1 << 16, 0),
        ("256 KiB buffer, 64 KiB", Some(1 << 18), 1 << 16, 0),
        ("1 MiB buffer, 64 KiB", Some(1 << 20), 1 << 16, 0),
    ];
    let all: Vec<_> = runs
        .into_iter()
        .map(|(n, b, k, g)| thread::spawn(move || run(n, b, k, g)))
        .collect();
    for t in all {
        t.join().unwrap();
    }
}
