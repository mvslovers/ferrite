//! The console printer-keyboards for telnet clients in line mode (D163): a
//! 3215 or a 1052 with the backend `telnet` is reached on the TN3270 port,
//! as Hercules' 1052 and 3215 are on its console port. The TN3270 server
//! hands a client over to [`session`] when its terminal type is no 3270's
//! ([`crate::tn3270::Request::is_3270`]); the client gets the device its
//! terminal type's suffix names (`ansi@00A`: a device number, or the
//! device's name or group), or else the first free one by device number
//! that has no name of its own (D43's rule).
//!
//! The device is the 3215 model and does not know its backend; the
//! session is its keyboard and its printer:
//!
//! - Not ready without a session; a client that connects makes it ready,
//!   so it presents device end alone (GA24-3557-3 p. 18, the ready key).
//!   When the client goes, it is not ready again: a read that waits ends
//!   with unit check, and what was typed ahead is dropped.
//! - The client edits and echoes its line (line mode: the server sends no
//!   WILL ECHO); what the device prints of the operator's typing is not
//!   sent back. CR LF, CR NUL and a lone LF end a line (the NVT's, RFC
//!   854): END. A line typed while no read waits presses REQUEST and is
//!   the input of the next read (D49); a second line while the first
//!   waits is refused with the bell. A line keeps [`MAX_LINE`] bytes, at
//!   the first one beyond them the bell rings, and the rest is not taken. Telnet's INTERRUPT PROCESS and BREAK
//!   are CANCEL.
//! - What the device prints goes to the client with CR LF for each
//!   carrier return; the alarm is the bell. The device's own status (the
//!   device end, attention) enters the subchannel when the channel next
//!   asks the device, under the channel set's lock (D161): the session
//!   only changes the device and signals the channels.

use std::collections::VecDeque;
use std::net::TcpStream;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use ferrite_arch_s370::Io;
use ferrite_devices::console::Ibm3215;

use crate::outbox::{self, Client, outbox};
use crate::telnet::{self, BREAK, DO, DONT, Event, IP, Parser, WILL, WONT};

/// The longest line, in bytes as the client sends them: the largest count of
/// a CCW, and some 500 lines of the platen, far more than an operator types.
pub const MAX_LINE: usize = u16::MAX as usize;

/// The bell.
const BELL: u8 = 0x07;

/// What the device printed, for the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Text: each carrier return a new line; `typed` for what the
    /// operator typed, as the keyboard prints it.
    Printed {
        /// The text.
        text: String,
        /// Typed by the operator.
        typed: bool,
    },
    /// A read waits for the operator (the PROCEED light), or no longer.
    Proceed(bool),
    /// The audible alarm.
    Alarm,
}

/// A 3215 or a 1052 that telnet clients use.
pub struct LineConsole {
    /// The device number.
    pub device: u16,
    /// The device's name, upper case: its own, or the device number.
    pub name: String,
    /// The group, upper case.
    pub group: Option<String>,
    /// The name is the device's own: only a client that asks for it gets
    /// the device.
    pub reserved: bool,
    unit: Arc<Mutex<Ibm3215>>,
    io: Io,
    /// The line a client is sent when it connects.
    greeting: String,
    /// The line sent when a read begins to wait, if any.
    prompt: Option<String>,
    /// The session's writer, while a client is connected.
    client: Mutex<Option<Client>>,
    /// The address of the client connected.
    peer: Mutex<Option<String>>,
    in_use: AtomicBool,
}

impl std::fmt::Debug for LineConsole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LineConsole")
            .field("device", &self.device)
            .field("name", &self.name)
            .field("group", &self.group)
            .field("in_use", &self.in_use())
            .finish()
    }
}

impl LineConsole {
    /// The console of `unit`, which is made not ready: no client is
    /// connected. `io` is signalled when the device has something new;
    /// `greeting` goes to a client that connects, `prompt` when a read
    /// begins to wait.
    pub fn new(
        device: u16,
        name: Option<&str>,
        group: Option<&str>,
        unit: Arc<Mutex<Ibm3215>>,
        io: Io,
        greeting: String,
        prompt: Option<String>,
    ) -> Self {
        unit.lock().unwrap().set_ready(false);
        Self {
            device,
            name: name.map_or_else(|| format!("{device:03X}"), str::to_uppercase),
            group: group.map(str::to_uppercase),
            reserved: name.is_some(),
            unit,
            io,
            greeting,
            prompt,
            client: Mutex::new(None),
            peer: Mutex::new(None),
            in_use: AtomicBool::new(false),
        }
    }

    /// Whether a client has the device.
    pub fn in_use(&self) -> bool {
        self.in_use.load(Ordering::SeqCst)
    }

    /// The address of the client connected, if one is (D242 Q5).
    pub fn peer(&self) -> Option<String> {
        self.peer.lock().unwrap().clone()
    }

    /// The device's PROCEED light, and the lines typed ahead of the reads
    /// (D241 Q3).
    pub fn keyboard(&self) -> (bool, usize) {
        let unit = self.unit.lock().unwrap();
        (unit.proceed(), unit.typed_ahead())
    }

    /// What the device printed, to the client if one is connected; the
    /// device's output without a client is lost, as on paper nobody reads.
    pub fn output(&self, o: Output) {
        let bytes = match o {
            Output::Printed { typed: true, .. } => return,
            Output::Printed { text, .. } => text.replace('\n', "\r\n").into_bytes(),
            Output::Proceed(true) => match &self.prompt {
                Some(p) => format!("{p}\r\n").into_bytes(),
                None => return,
            },
            Output::Proceed(false) => return,
            Output::Alarm => vec![BELL],
        };
        if let Some(c) = self.client.lock().unwrap().as_ref() {
            c.send(telnet::escape(&bytes));
        }
    }

    /// Whether the client's name (a terminal type's suffix) names this
    /// device: its name, its group, or its device number.
    fn named(&self, name: &str) -> bool {
        self.name == name
            || self.group.as_deref() == Some(name)
            || u16::from_str_radix(name, 16).is_ok_and(|n| n == self.device)
    }
}

/// A console that a session has, from its assignment on. Dropped, it is not
/// ready, what was typed ahead is gone, a read that waits ends, and it is
/// free again, whatever way the session ends, a panic of its thread
/// included.
#[derive(Debug)]
pub struct Held(Arc<LineConsole>);

impl Deref for Held {
    type Target = LineConsole;

    fn deref(&self) -> &LineConsole {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let lock = self.unit.lock();
        lock.unwrap_or_else(PoisonError::into_inner).hang_up();
        let lock = self.client.lock();
        *lock.unwrap_or_else(PoisonError::into_inner) = None;
        let lock = self.peer.lock();
        *lock.unwrap_or_else(PoisonError::into_inner) = None;
        self.in_use.store(false, Ordering::SeqCst);
        self.io.signal();
    }
}

/// Assigns a free console: the one the name names, or without a name the
/// first by device number that has no name of its own.
pub fn assign(consoles: &[Arc<LineConsole>], name: Option<&str>) -> Option<Held> {
    let name = name.map(str::to_uppercase);
    let mut sorted: Vec<&Arc<LineConsole>> = consoles.iter().collect();
    sorted.sort_by_key(|c| c.device);
    sorted.into_iter().find_map(|c| {
        let fits = match &name {
            None => !c.reserved,
            Some(n) => c.named(n),
        };
        (fits && !c.in_use.swap(true, Ordering::SeqCst)).then(|| Held(Arc::clone(c)))
    })
}

/// What the keyboard has seen of the current line.
#[derive(Default)]
struct Keyboard {
    /// At most [`MAX_LINE`] bytes.
    line: Vec<u8>,
    /// The bell has rung for this line, which is full.
    full: bool,
    /// The last byte was a carriage return: a line feed or a null after
    /// it belongs to the same end of line.
    after_cr: bool,
}

/// What a key or a command does to the device.
enum Key {
    /// END with the line (ASCII as typed).
    End(Vec<u8>),
    /// CANCEL.
    Cancel,
    /// The first byte that a full line does not take: the bell.
    Full,
}

impl Keyboard {
    fn data(&mut self, bytes: &[u8], keys: &mut Vec<Key>) {
        for &b in bytes {
            let after_cr = std::mem::replace(&mut self.after_cr, false);
            match b {
                b'\n' | 0 if after_cr => {}
                b'\r' | b'\n' => {
                    self.after_cr = b == b'\r';
                    self.full = false;
                    keys.push(Key::End(std::mem::take(&mut self.line)));
                }
                0 => {}
                _ if self.line.len() < MAX_LINE => self.line.push(b),
                _ if !std::mem::replace(&mut self.full, true) => keys.push(Key::Full),
                _ => {}
            }
        }
    }
}

/// The session of a line-mode client on `console`, from where the
/// TN3270 negotiation stopped: the stream, its Telnet receiver and what it
/// had received and not taken, and the client's address. Returns when
/// the client goes: true if its connection was ended, as it does not read.
pub fn session(
    console: Held,
    stream: TcpStream,
    mut parser: Parser,
    mut pending: VecDeque<Event>,
    peer: Option<String>,
) -> bool {
    let (sender, records) = outbox();
    let Ok(ending) = stream.try_clone() else {
        return false;
    };
    let client = Client::new(sender, ending);
    let (ended, unread) = (client.ended(), client.unread());
    // The device's output and the answers to the client, each whole.
    let out = stream.try_clone().map(|s| Arc::new(Mutex::new(s)));
    let writer = out.as_ref().ok().map(Arc::clone).map(|out| {
        let ended = Arc::clone(&ended);
        thread::spawn(move || {
            records.write_all(|bytes| outbox::write(&out.lock().unwrap(), &bytes, &ended));
        })
    });
    // An answer is written here and not queued: of a client that sends and
    // does not read, no more is read then.
    let answer = |bytes: &[u8]| {
        if let Ok(out) = &out {
            let _ = outbox::write(&out.lock().unwrap(), bytes, &ended);
        }
    };
    client.send(telnet::escape(
        format!("{}\r\n", console.greeting).as_bytes(),
    ));
    *console.client.lock().unwrap() = Some(client);
    *console.peer.lock().unwrap() = peer;
    // Connected: the device is ready and presents device end.
    console.unit.lock().unwrap().set_ready(true);
    console.io.signal();
    let mut keyboard = Keyboard::default();
    let input = stream.try_clone().ok();
    loop {
        let event = match pending.pop_front() {
            Some(e) => e,
            None => {
                let Some(s) = input.as_ref() else { break };
                let mut buf = [0u8; 4096];
                match outbox::read(s, &mut buf, &ended) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend(parser.feed(&buf[..n]));
                        continue;
                    }
                }
            }
        };
        let mut keys = Vec::new();
        match event {
            Event::Data(bytes) => keyboard.data(&bytes, &mut keys),
            Event::Command(IP | BREAK) => keys.push(Key::Cancel),
            Event::Option(WILL, opt) => answer(&telnet::option(DONT, opt)),
            Event::Option(DO, opt) => answer(&telnet::option(WONT, opt)),
            _ => {}
        }
        for key in keys {
            let typed = {
                let mut unit = console.unit.lock().unwrap();
                match key {
                    Key::End(line) => unit.type_line(ferrite_media::ebcdic::encode(
                        &String::from_utf8_lossy(&line),
                    )),
                    Key::Cancel => unit.cancel(),
                    Key::Full => Err("the line is full"),
                }
            };
            match typed {
                Ok(_) => console.io.signal(),
                // Sixteen lines typed before have not been read yet (D117),
                // or the line is full.
                Err(_) => answer(&[BELL]),
            }
        }
    }
    // Gone: the console is free, before the writer is waited for, which
    // ends with the last sender.
    drop(console);
    outbox::end(&stream, &ended);
    if let Some(w) = writer {
        let _ = w.join();
    }
    unread.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Event as ServerEvent, Registry, serve};
    use crate::telnet::{IAC, SB, SE, option};
    use ferrite_ccw::{DataTransfer, Device, unit};
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    /// What a read stores.
    struct Buffer(Vec<u8>);

    impl DataTransfer for Buffer {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, data: &[u8]) -> usize {
            self.0.extend_from_slice(data);
            data.len()
        }
    }

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// A console of the test.
    type Console = Arc<Mutex<Ibm3215>>;

    /// The status of the device's own that the channel gets when the
    /// console has long been quiet.
    fn own(unit: &Mutex<Ibm3215>) -> Option<u8> {
        let mut unit = unit.lock().unwrap();
        if let Some(due) = unit.status_due(0) {
            unit.status_due(due);
        }
        unit.status()
    }

    /// A server with two consoles (01F, and 020 named OPS) and a display
    /// (0C0).
    fn server() -> (SocketAddr, Console, Console, Receiver<ServerEvent>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x0C0, None, None);
        let (a, b) = (
            Arc::new(Mutex::new(Ibm3215::default())),
            Arc::new(Mutex::new(Ibm3215::default())),
        );
        for (device, name, u) in [(0x01F, None, &a), (0x020, Some("ops"), &b)] {
            registry.consoles.push(Arc::new(LineConsole::new(
                device,
                name,
                None,
                Arc::clone(u),
                Io::default(),
                format!("FE0219I CPC TEST device {device:03X} (3215)"),
                Some(format!("FE0501I {device:03X}: a read waits for input")),
            )));
        }
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        (addr, a, b, received)
    }

    /// Reads until `want` has come; what came.
    fn expect(client: &mut TcpStream, want: &[u8]) -> Vec<u8> {
        client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let mut got = Vec::new();
        while !got.windows(want.len()).any(|w| w == want) {
            assert!(Instant::now() < end, "{want:02X?} not in {got:02X?}");
            let mut buf = [0u8; 512];
            match client.read(&mut buf) {
                Ok(0) => panic!("closed; got {got:02X?}"),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) => {}
            }
        }
        got
    }

    /// A line-mode client: it refuses TN3270E and gives `terminal_type`;
    /// what it got up to the greeting's end.
    fn line_client(addr: SocketAddr, terminal_type: &str) -> (TcpStream, Vec<u8>) {
        let mut c = TcpStream::connect(addr).unwrap();
        expect(&mut c, &telnet::option(DO, option::TN3270E));
        c.write_all(&telnet::option(WONT, option::TN3270E)).unwrap();
        expect(&mut c, &telnet::option(DO, option::TERMINAL_TYPE));
        c.write_all(&telnet::option(WILL, option::TERMINAL_TYPE))
            .unwrap();
        expect(&mut c, &[IAC, SB, option::TERMINAL_TYPE, 1, IAC, SE]);
        let mut is = vec![0];
        is.extend_from_slice(terminal_type.as_bytes());
        c.write_all(&telnet::sub(option::TERMINAL_TYPE, &is))
            .unwrap();
        let got = expect(&mut c, b")\r\n");
        (c, got)
    }

    /// A client that does not read loses the console once so much output
    /// waits for it: the machine is told, and the console is free and not
    /// ready.
    #[test]
    fn a_client_that_does_not_read_loses_the_console() {
        let unit = Arc::new(Mutex::new(Ibm3215::default()));
        let console = Arc::new(LineConsole::new(
            0x01F,
            None,
            None,
            Arc::clone(&unit),
            Io::default(),
            "TEST (3215)".into(),
            None,
        ));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.consoles.push(Arc::clone(&console));
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let (client, _) = line_client(addr, "ansi");
        let text = "X".repeat(1 << 16);
        for n in 0.. {
            assert!(n < 4096, "{n} times 64 KiB");
            if !console.in_use() {
                break;
            }
            console.output(Output::Printed {
                text: text.clone(),
                typed: false,
            });
            thread::sleep(Duration::from_micros(200));
        }
        let told = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            matches!(
                told,
                ServerEvent::Unread {
                    device: 0x01F,
                    client: Some(_)
                }
            ),
            "{told:?}"
        );
        let not_ready = unit.lock().unwrap().execute(0x01, &mut Buffer(Vec::new()));
        assert_eq!(not_ready, unit::UNIT_CHECK);
        drop(client);
    }

    /// A session's thread that panics leaves its console free, not ready,
    /// and without what was typed ahead.
    #[test]
    fn a_panic_leaves_the_console_free() {
        let unit = Arc::new(Mutex::new(Ibm3215::default()));
        let consoles = [Arc::new(LineConsole::new(
            0x01F,
            None,
            None,
            Arc::clone(&unit),
            Io::default(),
            String::new(),
            None,
        ))];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (outbox, records) = outbox();
        let held = assign(&consoles, None).unwrap();
        assert!(assign(&consoles, None).is_none());
        let session = thread::spawn(move || {
            *held.client.lock().unwrap() = Some(Client::new(outbox, client));
            *held.peer.lock().unwrap() = Some("127.0.0.1:1".into());
            let mut unit = held.unit.lock().unwrap();
            unit.set_ready(true);
            unit.type_line(vec![0xC1]).unwrap();
            // With the unit's lock, which is poisoned then.
            panic!("the test's panic");
        });
        assert!(session.join().is_err());
        // The writer's queue ends with the console's end of it.
        records.write_all(|bytes| panic!("{bytes:02X?}"));
        assert!(!consoles[0].in_use() && consoles[0].peer().is_none());
        let mut device = unit.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(device.typed_ahead(), 0);
        let not_ready = device.execute(0x01, &mut Buffer(Vec::new()));
        assert_eq!(not_ready, unit::UNIT_CHECK);
        drop(device);
        assert!(assign(&consoles, None).is_some());
    }

    /// A line longer than the longest keeps its beginning, the bell rings
    /// once, and its end is END as another's; one without an end takes no
    /// more storage.
    #[test]
    fn a_long_line_keeps_its_beginning() {
        let mut keyboard = Keyboard::default();
        let mut keys = Vec::new();
        for _ in 0..100 {
            keyboard.data(&[b'x'; 4096], &mut keys);
        }
        assert_eq!(keyboard.line.len(), MAX_LINE);
        keyboard.data(b"y\r\nnext\n", &mut keys);
        let line = [b'x'; MAX_LINE];
        assert!(matches!(
            &keys[..],
            [Key::Full, Key::End(a), Key::End(b)] if *a == line && b == b"next"
        ));
        // A line of just that length is whole, and the next can be full too.
        for more in [0, 1] {
            keys.clear();
            keyboard.data(&line, &mut keys);
            keyboard.data(&b"zz\n"[2 * (1 - more)..], &mut keys);
            assert_eq!(keys.len(), 1 + more);
        }
    }

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Of a client that asks and does not read the answers, no more is read
    /// than the host's connection holds; when it goes, its console is free.
    #[test]
    fn a_client_that_does_not_read_is_not_read() {
        let (addr, a, _, _) = server();
        let (mut c, _) = line_client(addr, "XTERM");
        c.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        let ask = telnet::option(WILL, 99).repeat(20_000);
        let mut sent = 0;
        // Until a write waits out its time, also one that sent a part: the
        // connection may take a little more now and then.
        while c.write(&ask).is_ok_and(|n| n == ask.len()) {
            sent += ask.len();
            assert!(sent < 100_000_000, "all that comes is answered");
        }
        drop(c);
        wait("the end of the session", || {
            a.lock().unwrap().execute(0x01, &mut Buffer(Vec::new())) == unit::UNIT_CHECK
        });
    }

    #[test]
    fn a_line_mode_client_is_the_keyboard_and_the_printer() {
        let (addr, a, _, _) = server();
        // Not ready without a client: a write is rejected.
        assert_eq!(
            a.lock().unwrap().execute(0x01, &mut Buffer(Vec::new())),
            unit::UNIT_CHECK
        );
        let (mut c, got) = line_client(addr, "XTERM");
        assert!(
            String::from_utf8_lossy(&got).contains("FE0219I CPC TEST device 01F (3215)\r\n"),
            "{got:?}"
        );
        // No WILL ECHO: the client edits and echoes its line.
        assert!(!got.windows(2).any(|w| w == [WILL, 1]), "{got:02X?}");
        // Connected: ready, device end alone.
        wait("device end", || own(&a) == Some(unit::DEVICE_END));
        // A line typed while no read waits: REQUEST, attention; the next
        // read takes it. A second line meanwhile presses REQUEST again and
        // waits behind it (D117), and so on up to sixteen; the
        // seventeenth is refused with the bell.
        c.write_all(b"d a,l\r\n").unwrap();
        wait("attention", || own(&a) == Some(unit::ATTENTION));
        c.write_all(b"d t\n").unwrap();
        wait("attention again", || own(&a) == Some(unit::ATTENTION));
        for i in 2..17 {
            c.write_all(format!("l{i}\n").as_bytes()).unwrap();
        }
        expect(&mut c, &[BELL]);
        let mut read = Buffer(Vec::new());
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut read), END);
        assert_eq!(read.0, ferrite_media::ebcdic::encode("d a,l"));
        let mut read = Buffer(Vec::new());
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut read), END);
        assert_eq!(read.0, ferrite_media::ebcdic::encode("d t"));
        for i in 2..16 {
            let mut read = Buffer(Vec::new());
            assert_eq!(a.lock().unwrap().execute(0x0A, &mut read), END);
            assert_eq!(read.0, ferrite_media::ebcdic::encode(&format!("l{i}")));
        }
        // The reads took every line: no attention, though it was not
        // presented for the later ones.
        assert_eq!(own(&a), None);
        // A read that waits; CR NUL ends the line.
        let mut read = Buffer(Vec::new());
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut read), 0);
        c.write_all(b"LOGON\r\0").unwrap();
        wait("the line", || !a.lock().unwrap().waiting());
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut read), END);
        assert_eq!(read.0, ferrite_media::ebcdic::encode("LOGON"));
        // CANCEL by Telnet IP.
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut Buffer(Vec::new())), 0);
        c.write_all(&[IAC, IP]).unwrap();
        wait("cancel", || !a.lock().unwrap().waiting());
        assert_eq!(
            a.lock().unwrap().execute(0x0A, &mut Buffer(Vec::new())),
            END | unit::UNIT_EXCEPTION
        );
        // The client goes: a read that waits ends with unit check.
        assert_eq!(a.lock().unwrap().execute(0x0A, &mut Buffer(Vec::new())), 0);
        drop(c);
        wait("not ready", || !a.lock().unwrap().waiting());
        assert_eq!(
            a.lock().unwrap().execute(0x0A, &mut Buffer(Vec::new())),
            END | unit::UNIT_CHECK
        );
    }

    #[test]
    fn the_output_reaches_the_client() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let unit = Arc::new(Mutex::new(Ibm3215::default()));
        let console = Arc::new(LineConsole::new(
            0x009,
            None,
            None,
            Arc::clone(&unit),
            Io::default(),
            "FE0219I CPC TEST device 009 (1052)".into(),
            Some("FE0501I 009: a read waits for input".into()),
        ));
        let mut registry = Registry::default();
        registry.consoles.push(Arc::clone(&console));
        let (events, _received) = channel::<ServerEvent>();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let (mut c, _) = line_client(addr, "ANSI");
        // The program's text with CR LF; the operator's typing not again;
        // the prompt; the alarm.
        console.output(Output::Printed {
            text: "IEA101A SPECIFY\n".into(),
            typed: false,
        });
        console.output(Output::Printed {
            text: "R 00\n".into(),
            typed: true,
        });
        console.output(Output::Proceed(true));
        console.output(Output::Alarm);
        let got = expect(&mut c, &[BELL]);
        assert_eq!(
            String::from_utf8_lossy(&got),
            "IEA101A SPECIFY\r\nFE0501I 009: a read waits for input\r\n\u{7}"
        );
    }

    #[test]
    fn the_suffix_names_the_console_and_a_3270_gets_its_display() {
        let (addr, a, b, received) = server();
        // By name; then by number; the third gets none.
        let (_c1, got) = line_client(addr, "ansi@OPS");
        assert!(String::from_utf8_lossy(&got).contains("device 020"));
        wait("device end", || own(&b) == Some(unit::DEVICE_END));
        let (_c2, got) = line_client(addr, "XTERM@01f");
        assert!(String::from_utf8_lossy(&got).contains("device 01F"));
        wait("device end", || own(&a) == Some(unit::DEVICE_END));
        let mut c3 = TcpStream::connect(addr).unwrap();
        expect(&mut c3, &telnet::option(DO, option::TN3270E));
        c3.write_all(&telnet::option(WONT, option::TN3270E))
            .unwrap();
        expect(&mut c3, &telnet::option(DO, option::TERMINAL_TYPE));
        c3.write_all(&telnet::option(WILL, option::TERMINAL_TYPE))
            .unwrap();
        expect(&mut c3, &[IAC, SB, option::TERMINAL_TYPE, 1, IAC, SE]);
        c3.write_all(&telnet::sub(option::TERMINAL_TYPE, b"\0XTERM"))
            .unwrap();
        expect(&mut c3, b"no free console printer-keyboard\r\n");
        // A TN3270E client beside them gets its display as before.
        let _display = crate::client::Client::connect(addr, "0C0");
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let e = received
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("the display connects");
            if let ServerEvent::Connected { device, .. } = e {
                assert_eq!(device, 0x0C0);
                break;
            }
        }
    }

    #[test]
    fn a_client_without_a_terminal_type_is_told_and_closed() {
        let (addr, _, _, _) = server();
        let mut c = TcpStream::connect(addr).unwrap();
        expect(&mut c, &telnet::option(DO, option::TN3270E));
        c.write_all(&telnet::option(WONT, option::TN3270E)).unwrap();
        expect(&mut c, &telnet::option(DO, option::TERMINAL_TYPE));
        c.write_all(&telnet::option(WONT, option::TERMINAL_TYPE))
            .unwrap();
        expect(&mut c, b"FERRITE: no terminal type");
    }
}
