//! The CPC's control interface in process (D224) runs the
//! interface's suite (`ferrite_control::suite`, Q9): the bed writes CPC
//! directories with the suite's programs, loaded by list-directed IPL,
//! and powers them on with `InProcess`. The same suite runs through the
//! control connection (D229 Q11): `InProcess` served on the loopback, and
//! `Remote` as the bed's CPC; and through the CPC process, `ferrite cpc`
//! (D229 step 2), started and powered off as its service element does.

mod common;

use std::cell::Cell;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::{Scratch, directory};
use ferrite::inprocess::InProcess;
use ferrite_control::suite::{self, ALTERED, Bed, HELLO, LOOP, Program, Setup, WAIT};
use ferrite_control::{
    Cpc, DeviceState, Ending, Event, LoadFrom, Order, OrderKind, Refused, Remote, Reply, ReplyKind,
    Server,
};
use ferrite_cpc::Hold;
use ferrite_host::client::Client;
use ferrite_media::ebcdic;
use ferrite_se::config::CpcDirectory;

/// The beds' CPC directories, numbered within the test process.
static BEDS: AtomicUsize = AtomicUsize::new(0);

/// The bed: a CPC directory per CPC, kept until the bed ends.
#[derive(Default)]
struct Ferrite {
    dirs: Vec<Scratch>,
}

/// Puts `bytes` at `at` of `m`.
fn put(m: &mut [u8], at: usize, bytes: &[u8]) {
    m[at..at + bytes.len()].copy_from_slice(bytes);
}

/// The first bytes of storage the programs have in common: the IPL PSW
/// (BC mode, disabled, X'800'), and the program new PSW, a disabled wait
/// with X'BAD'.
fn storage() -> Vec<u8> {
    let mut m = vec![0u8; 0x1000];
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 104, &[0x00, 0x02, 0, 0, 0, 0, 0x0B, 0xAD]);
    m
}

/// [`Program::Hello`] for the integrated 3215 at X'009': SIO, TIO until
/// it is no longer busy, and a loop at [`LOOP`]; the CAW at 72 names the
/// Write (carrier return after it) at X'A00'.
fn hello() -> Vec<u8> {
    let mut m = storage();
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    put(&mut m, 0x800, &[0x9C, 0x00, 0x00, 0x09]); // SIO   X'009'
    put(&mut m, 0x804, &[0x9D, 0x00, 0x00, 0x09]); // TIO   X'009'
    put(&mut m, 0x808, &[0x47, 0x20, 0x08, 0x04]); // BC    2,X'804'
    let [_, _, hi, lo] = LOOP.to_be_bytes();
    put(&mut m, LOOP as usize, &[0x47, 0xF0, hi, lo]); // B     *
    let text = ebcdic::encode(HELLO);
    let n = text.len() as u8;
    put(
        &mut m,
        0xA00,
        &[0x09, 0x00, 0x0A, 0x10, 0x20, 0x00, 0x00, n],
    );
    put(&mut m, 0xA10, &text);
    assert!(ALTERED as usize >= m.len());
    m
}

/// [`Program::Diagnose`]: DIAGNOSE X'008' with `display psw`, a buffer of
/// 256 bytes; then LPSW of a disabled wait with [`WAIT`].
fn diagnose() -> Vec<u8> {
    let mut m = storage();
    let text = ebcdic::encode("display psw");
    put(&mut m, 0x800, &[0x41, 0x20, 0x0A, 0x00]); // LA    2,X'A00'
    put(&mut m, 0x804, &[0x41, 0x30, 0x0B, 0x00]); // LA    3,X'B00'
    put(&mut m, 0x808, &[0x98, 0x45, 0x0C, 0x00]); // LM    4,5,X'C00'
    put(&mut m, 0x80C, &[0x83, 0x24, 0x00, 0x08]); // DIAG  2,4,X'008'
    put(&mut m, 0x810, &[0x82, 0x00, 0x0C, 0x08]); // LPSW  X'C08'
    put(&mut m, 0xA00, &text);
    put(
        &mut m,
        0xC00,
        &(0x4000_0000 | text.len() as u32).to_be_bytes(),
    );
    put(&mut m, 0xC04, &256u32.to_be_bytes());
    let [_, _, hi, lo] = WAIT.to_be_bytes();
    put(&mut m, 0xC08, &[0x00, 0x02, 0, 0, 0, 0, hi, lo]);
    m
}

impl Ferrite {
    /// A CPC directory with `program`, kept until the bed ends.
    fn directory(&mut self, program: Program) -> CpcDirectory {
        let n = BEDS.fetch_add(1, Ordering::Relaxed);
        let d = directory(&format!("control-{n}"));
        let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
        // DIAGNOSE X'008' is a facility of its own.
        let (cpus, facilities, image) = match program {
            Program::Hello => (2, "", hello()),
            Program::Diagnose => (1, "facilities = [\"diag8\"]\n", diagnose()),
        };
        write(
            "cpc.toml",
            format!(
                "name = \"CONTROL\"\nmodel = \"3033\"\nstorage = 1\ncpus = {cpus}\n{facilities}\n\
                 [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n"
            )
            .as_bytes(),
        );
        write("emio.toml", b"[device.\"009\"]\nbackend = \"integrated\"\n");
        write(
            "iocds/A0.iocp",
            b"         ID    MSG1='CONTROL'\n\
              \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
              \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
              \x20              UNITADD=((0C,1))\n\
              \x20        CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
              \x20              UNITADD=((09,1))\n\
              \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
              \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n",
        );
        write("prog.txt", b"prog.bin 0x0\n");
        write("prog.bin", &image);
        let dir = CpcDirectory::open(&d).unwrap();
        self.dirs.push(d);
        dir
    }
}

impl Bed for Ferrite {
    type Cpc = InProcess;
    type Held = Hold;

    fn cpc(&mut self, program: Program) -> Setup<InProcess> {
        let dir = self.directory(program);
        let (cpc, events) = InProcess::power_on(dir, "default").unwrap();
        Setup {
            cpc,
            events,
            load: LoadFrom::List("prog.txt".into()),
        }
    }

    fn hold(&mut self, cpc: &InProcess, cpu: u16) -> Hold {
        cpc.hold(cpu)
    }
}

/// The bed through the control connection (D229 Q11): the CPC directories
/// of [`Ferrite`], each CPC served on the loopback with its events, and
/// held by the case as a service element holds it.
#[derive(Default)]
struct Connected {
    dirs: Ferrite,
}

/// A CPC served on the loopback, and the service element's end of its
/// connection.
struct Served {
    remote: Remote,
    /// The CPC itself, for [`Bed::hold`].
    cpc: Arc<InProcess>,
    serving: Option<JoinHandle<()>>,
}

impl Cpc for Served {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        self.remote.order(order)
    }
}

impl Drop for Served {
    /// Powers the CPC off if the case has not, so that its server ends.
    fn drop(&mut self) {
        if self.remote.ending().is_none() {
            let _ = self.remote.order(Order::new(u64::MAX, OrderKind::PowerOff));
        }
        if self.remote.ending() == Some(Ending::PoweredOff)
            && let Some(serving) = self.serving.take()
        {
            serving.join().unwrap();
        }
    }
}

impl Bed for Connected {
    type Cpc = Served;
    type Held = Hold;

    fn cpc(&mut self, program: Program) -> Setup<Served> {
        let dir = self.dirs.directory(program);
        let server = Server::bind().unwrap();
        let sink = server.events();
        let (cpc, _) = InProcess::power_on_to(
            dir,
            "default",
            &Default::default(),
            Box::new(move |e| sink.send(e)),
        )
        .unwrap();
        let cpc = Arc::new(cpc);
        let (port, token) = (server.port(), server.token().clone());
        let serving = thread::spawn({
            let cpc = Arc::clone(&cpc);
            move || server.serve(&*cpc)
        });
        let (remote, events) = Remote::connect(port, token.as_str()).unwrap();
        Setup {
            cpc: Served {
                remote,
                cpc,
                serving: Some(serving),
            },
            events,
            load: LoadFrom::List("prog.txt".into()),
        }
    }

    fn hold(&mut self, served: &Served, cpu: u16) -> Hold {
        served.cpc.hold(cpu)
    }
}

/// The bed through the CPC process (D229 step 2): the CPC directories of
/// [`Ferrite`], each CPC served by `ferrite cpc` and held through
/// `Remote`, as its service element holds it. A CPU of another process
/// is not held from here, so [`suite::bound`] stays with the other beds.
#[derive(Default)]
struct Process {
    dirs: Ferrite,
}

/// A CPC process, and the service element's end of its connection.
struct Started {
    remote: Remote,
    child: common::Run,
}

impl Cpc for Started {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        self.remote.order(order)
    }
}

impl Drop for Started {
    /// Powers the CPC off if the case has not, and waits for the process
    /// to end; one that was not powered off is killed.
    fn drop(&mut self) {
        if self.remote.ending().is_none() {
            let _ = self.remote.order(Order::new(u64::MAX, OrderKind::PowerOff));
        }
        if self.remote.ending() != Some(Ending::PoweredOff) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Bed for Process {
    type Cpc = Started;
    type Held = Hold;

    fn cpc(&mut self, program: Program) -> Setup<Started> {
        let dir = self.dirs.directory(program);
        let (mut child, said) = common::start_cpc(&dir.path, &[]);
        let (port, token) = common::serving(&dir.path, &mut child, &said);
        let (remote, events) = Remote::connect(port, &token).unwrap();
        Setup {
            cpc: Started { remote, child },
            events,
            load: LoadFrom::List("prog.txt".into()),
        }
    }

    fn hold(&mut self, _: &Started, _: u16) -> Hold {
        unreachable!("a CPU of the CPC process is not held from the test")
    }
}

#[test]
fn hello_and_status() {
    suite::hello(&mut Ferrite::default());
}

#[test]
fn the_devices() {
    suite::devices(&mut Ferrite::default());
}

#[test]
fn the_orders() {
    suite::orders(&mut Ferrite::default());
}

#[test]
fn a_console_line_before_the_reply() {
    suite::console_before_reply(&mut Ferrite::default());
}

#[test]
fn diagnose_reads_its_own_cpu() {
    suite::diagnose(&mut Ferrite::default());
}

#[test]
fn the_bound() {
    suite::bound(&mut Ferrite::default());
}

#[test]
fn a_reset_while_a_diagnose_waits() {
    suite::reset_while_diagnose(&mut Ferrite::default());
}

#[test]
fn the_compares_and_the_rate() {
    suite::compares(&mut Ferrite::default());
}

#[test]
fn the_alter_of_registers() {
    suite::alter_registers(&mut Ferrite::default());
}

#[test]
fn the_counters() {
    suite::counters(&mut Ferrite::default());
}

#[test]
fn hello_and_status_through_the_connection() {
    suite::hello(&mut Connected::default());
}

#[test]
fn the_devices_through_the_connection() {
    suite::devices(&mut Connected::default());
}

#[test]
fn the_orders_through_the_connection() {
    suite::orders(&mut Connected::default());
}

#[test]
fn a_console_line_before_the_reply_through_the_connection() {
    suite::console_before_reply(&mut Connected::default());
}

#[test]
fn diagnose_reads_its_own_cpu_through_the_connection() {
    suite::diagnose(&mut Connected::default());
}

#[test]
fn the_bound_through_the_connection() {
    suite::bound(&mut Connected::default());
}

#[test]
fn a_reset_while_a_diagnose_waits_through_the_connection() {
    suite::reset_while_diagnose(&mut Connected::default());
}

#[test]
fn the_compares_and_the_rate_through_the_connection() {
    suite::compares(&mut Connected::default());
}

#[test]
fn the_alter_of_registers_through_the_connection() {
    suite::alter_registers(&mut Connected::default());
}

#[test]
fn the_counters_through_the_connection() {
    suite::counters(&mut Connected::default());
}

#[test]
fn hello_and_status_through_the_cpc_process() {
    suite::hello(&mut Process::default());
}

#[test]
fn the_devices_through_the_cpc_process() {
    suite::devices(&mut Process::default());
}

#[test]
fn the_orders_through_the_cpc_process() {
    suite::orders(&mut Process::default());
}

#[test]
fn a_console_line_before_the_reply_through_the_cpc_process() {
    suite::console_before_reply(&mut Process::default());
}

#[test]
fn diagnose_reads_its_own_cpu_through_the_cpc_process() {
    suite::diagnose(&mut Process::default());
}

#[test]
fn a_reset_while_a_diagnose_waits_through_the_cpc_process() {
    suite::reset_while_diagnose(&mut Process::default());
}

#[test]
fn the_compares_and_the_rate_through_the_cpc_process() {
    suite::compares(&mut Process::default());
}

#[test]
fn the_alter_of_registers_through_the_cpc_process() {
    suite::alter_registers(&mut Process::default());
}

#[test]
fn the_counters_through_the_cpc_process() {
    suite::counters(&mut Process::default());
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A CPC of one CPU, not loaded, that serves the host: a socket reader at
/// X'00C' on the port `reader`, four 3278s at X'040' for TN3270 on the
/// port `tn3270`.
fn served(name: &str, reader: u16, tn3270: u16) -> (Scratch, CpcDirectory) {
    let d = directory(name);
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        format!(
            "name = \"SERVED\"\nmodel = \"3033\"\nstorage = 1\n\n\
             [tn3270]\nport = {tn3270}\nbind = \"127.0.0.1\"\n"
        )
        .as_bytes(),
    );
    write(
        "emio.toml",
        format!(
            "[device.\"00C\"]\nbackend = \"socket-reader\"\nport = {reader}\nformat = \"binary\"\n"
        )
        .as_bytes(),
    );
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='SERVED'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,1))\n\
          \x20        CNTLUNIT CUNUMBR=010,PATH=00,SHARED=N,UNIT=3274,              X\n\
          \x20              UNITADD=((40,4))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=(040,4),UNIT=3278,MODEL=2,CUNUMBR=010\n",
    );
    write("profiles/load/default.toml", b"address = \"00C\"\n");
    let dir = CpcDirectory::open(&d).unwrap();
    (d, dir)
}

/// What came before an order's reply is an event before it,
/// deterministically: a deck sent to the socket reader while
/// an order waits for a held CPU is placed, and said, before that order's
/// reply, although a second order keeps the "cpc" thread busy after it.
#[test]
fn a_deck_during_an_order_is_an_event_before_its_reply() {
    let reader = free_port();
    let (_d, dir) = served("control-drain", reader, free_port());
    let (cpc, events) = InProcess::power_on(dir, "default").unwrap();
    let held = cpc.hold(0);
    let stop = |id| cpc.order(Order::new(id, OrderKind::Stop { cpu: Some(0) }));
    thread::scope(|s| {
        let first = s.spawn(|| stop(1));
        thread::sleep(Duration::from_millis(300));
        let mut deck = TcpStream::connect(("127.0.0.1", reader)).unwrap();
        deck.write_all(&[0x40; 80]).unwrap();
        drop(deck);
        thread::sleep(Duration::from_millis(300));
        // Waits behind the first: the "cpc" thread carries it out right
        // after the first's reply, for the bound.
        let second = s.spawn(|| stop(2));
        let reply = first.join().unwrap().unwrap();
        assert!(
            matches!(&reply.kind, ReplyKind::Done { pending, .. } if pending == &[0]),
            "{reply:?}"
        );
        let before: Vec<Event> = events.try_iter().collect();
        assert!(
            before
                .iter()
                .any(|e| matches!(e, Event::Message(m) if m.text.contains("in the hopper of 00C"))),
            "{before:?}"
        );
        second.join().unwrap().unwrap();
    });
    drop(held);
}

/// TN3270 clients that connect and then neither answer nor read hold no
/// order: the sessions are served on threads of their own, and the
/// "cpc" thread only hands their records on.
#[test]
fn clients_that_do_not_read_hold_no_order() {
    let tn3270 = free_port();
    let (_d, dir) = served("control-clients", free_port(), tn3270);
    let (cpc, _events) = InProcess::power_on(dir, "default").unwrap();
    let clients: Vec<TcpStream> = (0..4)
        .map(|_| TcpStream::connect(("127.0.0.1", tn3270)).unwrap())
        .collect();
    thread::sleep(Duration::from_millis(200));
    for id in 1..=5 {
        let asked = Instant::now();
        let reply = cpc.order(Order::new(id, OrderKind::Status)).unwrap();
        assert!(matches!(reply.kind, ReplyKind::Status { .. }), "{reply:?}");
        assert!(
            asked.elapsed() < Duration::from_millis(500),
            "{:?}",
            asked.elapsed()
        );
    }
    drop(clients);
}

/// The devices as they are now (D242 step 3-1): a display is ready, with
/// its LU and its client's address, while a TN3270 client has it, and
/// neither once the client has gone; a device the power-on reset did not
/// attach says why; a tape shows its medium while it is mounted, and none
/// after the unmount.
#[test]
fn the_devices_as_they_are_now() {
    let tn3270 = free_port();
    let d = directory("control-devices-now");
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        format!(
            "name = \"NOW\"\nmodel = \"3033\"\nstorage = 1\n\n\
             [tn3270]\nport = {tn3270}\nbind = \"127.0.0.1\"\n"
        )
        .as_bytes(),
    );
    write(
        "emio.toml",
        b"[device.\"180\"]\nbackend = \"tape\"\npath = \"t1.aws\"\n",
    );
    write("t1.aws", b"");
    write("t2.aws", b"");
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='NOW'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
          \x20        CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
          \x20              UNITADD=((1F,1))\n\
          \x20        CNTLUNIT CUNUMBR=010,PATH=00,SHARED=N,UNIT=3274,              X\n\
          \x20              UNITADD=((40,1))\n\
          \x20        CNTLUNIT CUNUMBR=018,PATH=01,SHARED=N,UNIT=3803,              X\n\
          \x20              UNITADD=((80,1))\n\
          \x20        IODEVICE ADDRESS=01F,UNIT=3215,CUNUMBR=001\n\
          \x20        IODEVICE ADDRESS=040,UNIT=3278,MODEL=2,CUNUMBR=010\n\
          \x20        IODEVICE ADDRESS=180,UNIT=3420,MODEL=8,CUNUMBR=018\n",
    );
    write("profiles/load/default.toml", b"address = \"180\"\n");
    let (cpc, _events) = InProcess::power_on(CpcDirectory::open(&d).unwrap(), "default").unwrap();
    let id = Cell::new(0);
    let order = |kind| {
        id.set(id.get() + 1);
        cpc.order(Order::new(id.get(), kind)).unwrap().kind
    };
    let device = |n| match order(OrderKind::Devices { device: Some(n) }) {
        ReplyKind::Devices(all) if all.len() == 1 => all.into_iter().next().unwrap(),
        kind => panic!("{kind:?}"),
    };
    let until = |n, what: &str, ok: &dyn Fn(&DeviceState) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let d = device(n);
            if ok(&d) {
                return d;
            }
            assert!(Instant::now() < end, "{what}: {d:?}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    // The display: free, a client's, free again.
    let free = |d: &DeviceState| {
        (d.attached, d.ready, d.lu.as_deref(), d.session.as_deref())
            == (true, Some(false), Some("040"), None)
    };
    until(0x040, "free", &free);
    let client = Client::connect(SocketAddr::from(([127, 0, 0, 1], tn3270)), "040");
    let held = until(0x040, "the client's", &|d| d.ready == Some(true));
    assert_eq!(held.lu.as_deref(), Some("040"));
    let session = held.session.as_deref().expect("its client");
    assert!(
        session.starts_with("127.0.0.1:") && !session.ends_with(&format!(":{tn3270}")),
        "{held:?}"
    );
    drop(client);
    until(0x040, "free again", &free);
    // The 3215 without a backend: not attached, and why.
    let console = device(0x01F);
    assert!(!console.attached, "{console:?}");
    assert_eq!(
        console.not_attached.as_deref(),
        Some("no backend in emio.toml (integrated or telnet)")
    );
    assert_eq!(
        (console.ready, console.lu, console.session, console.medium),
        (None, None, None, None)
    );
    // The tape: emio.toml's, none after the unmount, the one mounted.
    let tape = device(0x180);
    assert_eq!((tape.attached, tape.not_attached), (true, None));
    assert_eq!(tape.ready, Some(true));
    let medium = tape.medium.expect("the tape of emio.toml");
    assert!(medium.file.ends_with("t1.aws"), "{medium:?}");
    assert_eq!(medium.read_only, Some(false));
    order(OrderKind::Unmount { device: 0x180 });
    let tape = device(0x180);
    assert_eq!((tape.ready, tape.medium), (Some(false), None));
    order(OrderKind::Mount {
        device: 0x180,
        file: "t2.aws".into(),
        options: vec!["ro".into()],
    });
    let tape = device(0x180);
    assert_eq!(tape.ready, Some(true));
    let medium = tape.medium.expect("the tape mounted");
    assert!(medium.file.ends_with("t2.aws"), "{medium:?}");
    assert_eq!(medium.read_only, Some(true));
}

/// The lines of standard input wait for a CPU that has not done its part
/// of an order (D224 (i')): with CPU 0 held for 5 s in its loop
/// (`FERRITE_TEST_HOLD`, FE0321I), `stop` replies after the bound with
/// CPU 0 pending (FE0319I); the `alter` after it is carried out only once
/// CPU 0 has stopped (FE0320I), not refused for a CPU that does not
/// answer within its own bound. What the late part did, the stop
/// (FE0211I), comes after FE0320I and before the lines that waited; with
/// no line after the `stop`, it comes all the same. A value of another
/// form is an error.
#[test]
fn the_lines_of_standard_input_wait_for_a_late_cpu() {
    let dir = directory("control-hold");
    common::cpc(&dir);
    // The index of the first line that starts with `text`.
    fn at(seen: &mut Vec<String>, received: &Receiver<String>, text: &str) -> usize {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(k) = seen.iter().position(|l| l.starts_with(text)) {
                return k;
            }
            seen.extend(received.try_iter());
            assert!(Instant::now() < end, "no line {text:?}: {seen:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }
    for lines in [
        &["stop", "alter storage absolute 800 C1", "quit"][..],
        &["stop"],
    ] {
        let (mut child, received) =
            common::start_env(&dir, &[], &[("FERRITE_TEST_HOLD", "0:5000")]);
        let mut seen: Vec<String> = Vec::new();
        let held = at(&mut seen, &received, "FE0321I");
        assert!(seen[held].contains("CPU 0 held for 5000 ms"), "{seen:?}");
        let stdin = child.stdin.as_mut().unwrap();
        for line in lines {
            writeln!(stdin, "{line}").unwrap();
        }
        let pending = at(&mut seen, &received, "FE0319I");
        let answered = at(&mut seen, &received, "FE0320I");
        let stopped = at(&mut seen, &received, "FE0211I");
        assert!(pending < answered && answered < stopped, "{seen:?}");
        assert!(
            seen[answered].ends_with("the commands that waited go on"),
            "{seen:?}"
        );
        if lines.len() > 1 {
            let altered = at(&mut seen, &received, "FE0315I");
            assert!(stopped < altered, "{seen:?}");
        } else {
            writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
        }
        let status = common::ended(&mut child, &seen);
        seen.extend(received.iter());
        assert!(status.success(), "{status:?}: {seen:?}");
        assert!(!seen.iter().any(|l| l.starts_with("FE0300E")), "{seen:?}");
    }

    let (mut child, received) =
        common::start_env(&dir, &["--no-load"], &[("FERRITE_TEST_HOLD", "0")]);
    let status = common::ended(&mut child, &[]);
    // Until the run's standard error ends.
    let said: Vec<String> = received.iter().collect();
    assert!(!status.success());
    assert!(
        said.iter()
            .any(|l| l.contains("FERRITE_TEST_HOLD \"0\": CPU:MS")),
        "{said:?}"
    );
}

/// What a command's order did comes after the command's own message, as
/// before D224's second step, whenever the CPU did it: before the order's
/// reply or after it. At the instruction-step position each start stops
/// once, in the step form, in its place: the first takes the external
/// interruption the interrupt key left pending while the CPU was stopped,
/// the others find the CPU in an enabled wait with nothing pending. Back
/// at process, nothing more is told of those stops.
#[test]
fn a_command_s_message_comes_before_what_its_order_did() {
    let dir = directory("control-order");
    common::cpc(&dir);
    // The IPL PSW and the external new PSW: EC mode, enabled for
    // external interruptions, a wait, at X'800' and at X'900'.
    let mut program = vec![0u8; 0x1000];
    put(&mut program, 0, &[0x01, 0x0E, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut program, 0x58, &[0x01, 0x0E, 0, 0, 0, 0, 0x09, 0x00]);
    std::fs::write(dir.join("prog.bin"), program).unwrap();
    let (mut child, received) = common::start_with(&dir, &[]);
    let mut seen: Vec<String> = Vec::new();
    // The index of the first line from `from` on that starts with `text`.
    let at = |seen: &mut Vec<String>, from: usize, text: &str| -> usize {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(k) = seen.iter().skip(from).position(|l| l.starts_with(text)) {
                return from + k;
            }
            seen.extend(received.try_iter());
            assert!(Instant::now() < end, "no line {text:?}: {seen:?}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    // The activation's load says nothing; the commands come after it.
    let loaded = at(&mut seen, 0, "FE0201I");
    let mut say = |line: &str| writeln!(child.stdin.as_mut().unwrap(), "{line}").unwrap();
    say("stop");
    let stop = at(&mut seen, loaded, "FE0301I stop");
    let stopped = at(&mut seen, loaded, "FE0211I the CPU stopped");
    assert!(stop < stopped, "{seen:?}");
    say("interrupt");
    let interrupt = at(&mut seen, stopped, "FE0301I interrupt");
    // No CPU is named, as the CPC has one.
    assert_eq!(seen[interrupt], "FE0301I interrupt key pressed");
    say("rate step");
    let mut from = at(&mut seen, interrupt, "FE0318I");
    for first in [true, false, false] {
        let psw = "010E0000 00000900";
        say("start");
        let start = at(&mut seen, from, "FE0301I start");
        let step = at(&mut seen, from, "FE0211I");
        assert!(start < step, "{seen:?}");
        assert_eq!(
            seen[step],
            format!("FE0211I the CPU stopped, instruction step, PSW {psw}"),
            "{seen:?}"
        );
        // What the step did: no instruction, as the PSW is a wait state's
        // (D263).
        let last = at(&mut seen, step, "        no instruction executed");
        let mut did = Vec::new();
        if first {
            did.push(format!("        external interruption 0040, new PSW {psw}"));
        }
        did.push("        no instruction executed, wait state".to_string());
        assert_eq!(seen[step + 1..=last], did, "{seen:?}");
        from = last + 1;
    }
    say("rate process");
    let process = at(&mut seen, from, "FE0318I");
    say("start");
    say("status");
    let status = at(&mut seen, process, "FE0304I");
    assert!(seen[status].contains("CPU 0 Operating"), "{seen:?}");
    thread::sleep(Duration::from_millis(300));
    say("quit");
    let ended = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(ended.success(), "{ended:?}: {seen:?}");
    let stops: Vec<&String> = seen.iter().filter(|l| l.starts_with("FE0211I")).collect();
    assert_eq!(stops.len(), 4, "{seen:?}");
}

/// The steps of a CPU that a program starts by SIGNAL PROCESSOR, with no
/// command of the operator between them: each is told, also where the
/// second is as the first, in a disabled wait.
#[test]
fn steps_that_a_program_starts_are_each_told() {
    let dir = directory("control-step-sigp");
    common::cpc(&dir);
    let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    let two = cpc.replace("storage = 1\n", "storage = 1\ncpus = 2\n");
    assert_ne!(cpc, two);
    std::fs::write(dir.join("cpc.toml"), two).unwrap();
    let mut program = vec![0u8; 0x1000];
    // The IPL PSW: a disabled wait.
    put(&mut program, 0, &[0, 0x0A, 0, 0, 0, 0, 0, 0x0F]);
    #[rustfmt::skip]
    put(&mut program, 0x800, &[
        0x41, 0x30, 0x00, 0x01, // LA 3,1: CPU 1
        0x41, 0x50, 0x00, 0x02, // LA 5,2: twice
        0xAE, 0x13, 0x00, 0x04, // X'808': SIGP 1,3,4: start
        0x47, 0x70, 0x08, 0x08, // BC 7,X'808': until it is accepted
        0xAE, 0x13, 0x00, 0x01, // X'810': SIGP 1,3,1: sense
        0x47, 0xB0, 0x08, 0x10, // BC 11,X'810': until it is stopped
        0x46, 0x50, 0x08, 0x08, // BCT 5,X'808'
        0x82, 0x00, 0x00, 0x00, // LPSW 0
    ]);
    std::fs::write(dir.join("prog.bin"), program).unwrap();
    let (mut child, received) = common::start_with(&dir, &[]);
    let mut seen: Vec<String> = Vec::new();
    // Reads until `n` lines that begin with `text` have come from `from` on.
    let read = |seen: &mut Vec<String>, from: usize, text: &str, n: usize| {
        let end = Instant::now() + Duration::from_secs(30);
        while seen[from..].iter().filter(|l| l.starts_with(text)).count() < n {
            assert!(Instant::now() < end, "not {n} lines {text:?}: {seen:?}");
            seen.extend(received.recv_timeout(Duration::from_millis(100)));
        }
        seen.len()
    };
    let mut say = |line: &str| writeln!(child.stdin.as_mut().unwrap(), "{line}").unwrap();
    let mut from = read(&mut seen, 0, "FE0210W", 1);
    for (command, answer) in [
        ("stop 0", "FE0211I CPU 0"),
        ("rate step cpu 1", "FE0318I"),
        ("alter psw 000A000000000077 cpu 1", "FE0322I"),
        ("alter psw 0008000000000800 cpu 0", "FE0322I"),
    ] {
        say(command);
        from = read(&mut seen, from, answer, 1);
    }
    say("start 0");
    let step = "FE0211I CPU 1 stopped, instruction step, PSW 000A0000 00000077";
    read(&mut seen, from, step, 2);
    read(&mut seen, from, "FE0210W CPU 0", 1);
    say("quit");
    let ended = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(ended.success(), "{ended:?}: {seen:?}");
    let steps = seen.iter().filter(|l| l.starts_with(step)).count();
    assert_eq!(steps, 2, "{seen:?}");
}

/// The instruction of each step is shown with its registers (D263), of
/// each CPU below its own message, also a load that leaves a register as
/// it was; and a step in a disabled wait, which changes nothing, is told
/// each time.
#[test]
fn a_step_shows_what_it_executed() {
    let dir = directory("control-step");
    common::cpc(&dir);
    let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    let two = cpc.replace("storage = 1\n", "storage = 1\ncpus = 2\n");
    assert_ne!(cpc, two);
    std::fs::write(dir.join("cpc.toml"), two).unwrap();
    let mut program = vec![0u8; 0x1000];
    // The IPL PSW: EC mode, disabled.
    put(&mut program, 0, &[0, 0x08, 0, 0, 0, 0, 0x08, 0x00]);
    #[rustfmt::skip]
    put(&mut program, 0x800, &[
        0x41, 0x20, 0x00, 0x05, // LA 2,5
        0x18, 0x22, // LR 2,2
        0x44, 0x00, 0x08, 0x20, // EX 0,X'820'
        0x82, 0x00, 0x08, 0x28, // LPSW X'828'
    ]);
    put(&mut program, 0x820, &[0x1A, 0x12]); // AR 1,2
    put(&mut program, 0x828, &[0, 0x0A, 0, 0, 0, 0, 0x00, 0x0F]);
    std::fs::write(dir.join("prog.bin"), program).unwrap();
    let (mut child, received) = common::start_with(&dir, &[]);
    let mut seen: Vec<String> = Vec::new();
    let mut read_to = |last: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        let mut read: Vec<String> = Vec::new();
        while !read.last().is_some_and(|l| l.starts_with(last)) {
            assert!(Instant::now() < end, "no line {last:?}: {seen:?} {read:?}");
            read.extend(received.recv_timeout(Duration::from_millis(100)));
        }
        seen.extend(read.iter().cloned());
        read
    };
    let mut say = |line: &str| writeln!(child.stdin.as_mut().unwrap(), "{line}").unwrap();
    // The disabled wait of the program; stopped, the CPU takes the start.
    read_to("FE0210W");
    say("stop");
    read_to("FE0211I CPU 0");
    say("rate step");
    read_to("FE0318I");
    // In the disabled wait, twice the same.
    for _ in 0..2 {
        say("start 0");
        let read = read_to("        no instruction");
        assert_eq!(
            read[read.len() - 2..],
            [
                "FE0211I CPU 0 stopped, instruction step, PSW 000A0000 0000000F",
                "        no instruction executed, wait state",
            ]
        );
    }
    say("alter psw 0008000000000800");
    read_to("FE0322I");
    say("alter gpr 1 00000007");
    read_to("FE0322I");
    for (last, lines) in [
        (
            "        GPR",
            vec![
                "FE0211I CPU 0 stopped, instruction step, PSW 00080000 00000804",
                "        000800  41200005      LA    2,5(0,0)",
                "        GPR 2 00000005",
            ],
        ),
        (
            "        GPR",
            vec![
                "FE0211I CPU 0 stopped, instruction step, PSW 00080000 00000806",
                "        000804  1822          LR    2,2",
                "        GPR 2 00000005",
            ],
        ),
        (
            "        GPR",
            vec![
                "FE0211I CPU 0 stopped, instruction step, PSW 00082000 0000080A",
                "        000806  44000820      EX    0,2080(0,0)",
                "        000820  1A12          AR    1,2",
                "        GPR 1 00000007 -> 0000000C  2 00000005",
            ],
        ),
    ] {
        say("start 0");
        let read = read_to(last);
        assert_eq!(read[read.len() - lines.len()..], lines);
    }
    say("quit");
    let ended = common::ended(&mut child, &seen);
    assert!(ended.success(), "{ended:?}: {seen:?}");
}

/// A power-off by the SE of `ferrite run --api` that comes while the run
/// asks whether a system is still up is an ordered end (D266): the CPC
/// refuses to say its state, and the SE tells of its power-off only then.
#[test]
fn a_power_off_by_the_se_during_the_end_leaves_no_system_up() {
    use ferrite::api::PoweredOff;
    use ferrite::screen::Screen;
    use ferrite::se::Se;

    let d = directory("still-up-se-power-off");
    common::cpc(&d);
    let (cpc, _events) = InProcess::power_on(CpcDirectory::open(&d).unwrap(), "default").unwrap();
    let cpc = Arc::new(cpc);
    let (_inputs, received) = std::sync::mpsc::channel();
    let mut se = Se::new(cpc.clone(), 1, received, Screen::plain());
    se.loaded();
    let off = se.off();
    assert!(cpc.order(Order::new(1, OrderKind::PowerOff)).is_ok());
    // Without a word of the SE's the system counts as up.
    assert!(se.still_up(|| {}).is_some());
    let told = || *off.lock().unwrap() = Some(PoweredOff::default());
    assert_eq!(se.still_up(told), None);
}
