//! Blocking client for the oracle protocol.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use crate::protocol::{
    Arch, CpuState, MAX_MESSAGE, MAX_READ, ProtocolError, STATE_SIZE, StopReason, VERSION, frame,
    get_u64, msg,
};
use crate::record::{Player, Recorded, Recorder};

/// STEP flag: an enabled wait state does not end the step.
const STEP_THROUGH_ENABLED_WAIT: u32 = 1;

/// The fault of a step that was to go on through an enabled wait and
/// ended in one while an interruption was on its way.
const ENDED_IN_WAIT: &str = "ORACLE FAULT: a STEP with flag bit 0 ended in an enabled wait \
     state before an interruption that the next STEP took; this is the oracle's, \
     no difference of the emulator compared with it";

/// Whether a reply to a STEP is one to look at again: the step was to go
/// on through an enabled wait (flag bit 0), and the reply gives a wait
/// state as its reason with the CPU in an enabled wait. Hercules with
/// the oracle shim replies so in two cases (measured on 2026-11-25):
/// where no interruption can come, as in a wait with all subclass masks
/// off, which is a result like any other; and about once in 200,000
/// steps into a wait for I/O that one of its device threads is about to
/// end, which breaks the protocol and would be compared as a difference
/// where the emulator has none.
fn suspect(result: &StepResult, flags: u32) -> bool {
    flags & STEP_THROUGH_ENABLED_WAIT != 0
        && result.stop_reason == StopReason::WaitState
        && result.state.enabled_wait()
}

/// Whether the reply to the STEP after a suspect one shows that an
/// interruption was on its way: the CPU has left that wait. Where
/// nothing was to come the oracle executes nothing and stays in it.
fn came(after: &StepResult) -> bool {
    after.executed != 0 || !after.state.enabled_wait()
}

/// Information returned by HELLO.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// Protocol version spoken by the server.
    pub version: u16,
    /// Bit mask of supported architectures (bit 0 S/370, 1 ESA/390, 2 z).
    pub architectures: u32,
    /// Size of the oracle's main storage in bytes.
    pub main_size: u64,
    /// Free-form implementation name, e.g. "SDL Hercules 4.9.1 oracle shim".
    pub implementation: String,
}

/// Result of a STEP request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    /// Number of instructions executed.
    pub executed: u64,
    /// Why the run ended.
    pub stop_reason: StopReason,
    /// CPU state after the run.
    pub state: CpuState,
}

/// Where a client's requests go (D120).
enum Link {
    /// To a live oracle.
    Live(TcpStream),
    /// To a live oracle, whose replies are recorded.
    Recording(TcpStream, Box<Recorder>),
    /// To a recording, without an oracle.
    Replaying(Box<Player>),
}

/// A connection to an oracle server, or to a recording of one (D120).
pub struct Client {
    link: Link,
}

impl Client {
    /// Connects and performs the HELLO exchange.
    pub fn connect(addr: impl ToSocketAddrs) -> Result<(Self, ServerInfo), ProtocolError> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            link: Link::Live(stream),
        };
        let info = client.hello()?;
        Ok((client, info))
    }

    /// Connects as `spec` says (D120): `HOST:PORT` to a live oracle;
    /// `record:DIR@HOST:PORT` to a live oracle whose replies are recorded
    /// in the file of `recorded`'s suite in DIR, which the recording
    /// takes when [`Self::bye`] ends the session; `replay:DIR` to that
    /// recording, without an oracle, which must have been made of the
    /// same suite with the same facts.
    pub fn open(spec: &str, recorded: &Recorded) -> Result<(Self, ServerInfo), ProtocolError> {
        if let Some(dir) = spec.strip_prefix("replay:") {
            let player = Player::open(Path::new(dir), recorded)?;
            let mut client = Self {
                link: Link::Replaying(Box::new(player)),
            };
            let info = client.hello()?;
            return Ok((client, info));
        }
        let Some(rest) = spec.strip_prefix("record:") else {
            return Self::connect(spec);
        };
        let (dir, addr) = rest
            .rsplit_once('@')
            .ok_or(ProtocolError::Malformed("record:DIR@HOST:PORT"))?;
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            link: Link::Live(stream),
        };
        let hello = client.call(msg::HELLO, &hello_request())?;
        let info = server_info(&hello)?;
        let Link::Live(stream) = client.link else {
            unreachable!("a live link")
        };
        let recorder = Recorder::create(Path::new(dir), recorded, &hello)?;
        client.link = Link::Recording(stream, Box::new(recorder));
        Ok((client, info))
    }

    /// Sets a read timeout for replies (`None` waits forever).
    pub fn set_reply_timeout(&self, timeout: Option<Duration>) -> Result<(), ProtocolError> {
        match &self.link {
            Link::Live(stream) | Link::Recording(stream, _) => stream.set_read_timeout(timeout)?,
            Link::Replaying(_) => {}
        }
        Ok(())
    }

    /// Whether the replies come from a recording (D120): a difference
    /// that a harness finds then may be the recording's, where a run's
    /// request differed and its check byte matched all the same, until
    /// the next RESET or BYE finds it.
    pub fn replaying(&self) -> bool {
        matches!(self.link, Link::Replaying(_))
    }

    /// Names the case that the next requests belong to, for the message
    /// of a replayed run that does not fit its recording.
    pub fn case(&mut self, n: usize) {
        if let Link::Replaying(player) = &mut self.link {
            player.case(n);
        }
    }

    /// Whether a harness asks a case again whose answer differed (D116):
    /// against a live oracle always, and a recording marks it; on replay
    /// where the recorded run did.
    pub fn again(&mut self) -> Result<bool, ProtocolError> {
        match &mut self.link {
            Link::Live(_) => Ok(true),
            Link::Recording(_, recorder) => {
                recorder.again()?;
                Ok(true)
            }
            Link::Replaying(player) => player.again(),
        }
    }

    fn hello(&mut self) -> Result<ServerInfo, ProtocolError> {
        let r = self.call(msg::HELLO, &hello_request())?;
        server_info(&r)
    }

    /// Resets the oracle CPU into `arch`; `clear` also clears storage and keys.
    pub fn reset(&mut self, arch: Arch, clear: bool) -> Result<(), ProtocolError> {
        let mut p = vec![arch as u8, u8::from(clear), 0, 0];
        p.extend_from_slice(&0u64.to_be_bytes());
        self.call(msg::RESET, &p).map(drop)
    }

    /// Writes `data` to absolute storage at `address`.
    pub fn load(&mut self, address: u64, data: &[u8]) -> Result<(), ProtocolError> {
        let mut p = Vec::with_capacity(8 + data.len());
        p.extend_from_slice(&address.to_be_bytes());
        p.extend_from_slice(data);
        self.call(msg::LOAD, &p).map(drop)
    }

    /// Sets storage keys, one byte per 2K block starting at `address`.
    pub fn set_keys(&mut self, address: u64, keys: &[u8]) -> Result<(), ProtocolError> {
        let mut p = Vec::with_capacity(8 + keys.len());
        p.extend_from_slice(&address.to_be_bytes());
        p.extend_from_slice(keys);
        self.call(msg::SET_KEYS, &p).map(drop)
    }

    /// Reads `count` storage keys (2K blocks) starting at `address`.
    pub fn read_keys(&mut self, address: u64, count: u32) -> Result<Vec<u8>, ProtocolError> {
        let mut p = Vec::with_capacity(12);
        p.extend_from_slice(&address.to_be_bytes());
        p.extend_from_slice(&count.to_be_bytes());
        self.call(msg::READ_KEYS, &p)
    }

    /// Reads `length` bytes of absolute storage starting at `address`.
    pub fn read_storage(&mut self, address: u64, length: u32) -> Result<Vec<u8>, ProtocolError> {
        if length > MAX_READ {
            return Err(ProtocolError::Malformed(
                "READ_STORAGE length exceeds 1 MiB",
            ));
        }
        let mut p = Vec::with_capacity(12);
        p.extend_from_slice(&address.to_be_bytes());
        p.extend_from_slice(&length.to_be_bytes());
        self.call(msg::READ_STORAGE, &p)
    }

    /// Lists the 4K pages whose change bit is set; `reset` clears them afterwards.
    pub fn changed_pages(&mut self, reset: bool) -> Result<Vec<u64>, ProtocolError> {
        let r = self.call(msg::CHANGED_PAGES, &[u8::from(reset), 0, 0, 0])?;
        if r.len() < 4 {
            return Err(ProtocolError::Malformed("short CHANGED_PAGES reply"));
        }
        let n = u32::from_be_bytes(r[0..4].try_into().unwrap()) as usize;
        if r.len() != 4 + 8 * n {
            return Err(ProtocolError::Malformed("CHANGED_PAGES length mismatch"));
        }
        Ok((0..n).map(|i| get_u64(&r, 4 + 8 * i)).collect())
    }

    /// Replaces the CPU state.
    pub fn set_state(&mut self, state: &CpuState) -> Result<(), ProtocolError> {
        self.call(msg::SET_STATE, &state.encode()).map(drop)
    }

    /// Reads the CPU state.
    pub fn get_state(&mut self) -> Result<CpuState, ProtocolError> {
        CpuState::decode(&self.call(msg::GET_STATE, &[])?)
    }

    /// Executes up to `count` instructions.
    pub fn step(&mut self, count: u64, timeout: Duration) -> Result<StepResult, ProtocolError> {
        self.step_with(count, timeout, 0)
    }

    /// Like [`Self::step`], but an enabled wait state does not end the
    /// step: the oracle waits for an interruption (STEP flag 1). Where a
    /// reply ends in an enabled wait all the same, one more STEP is sent
    /// to tell why: if an interruption was on its way, that STEP takes
    /// it, the first one ended too early, and the result is
    /// [`ProtocolError::Fault`] (the oracle has gone on by then, and the
    /// comparison is over); if nothing comes, that STEP executes nothing
    /// and the first reply is the result.
    pub fn step_through_wait(
        &mut self,
        count: u64,
        timeout: Duration,
    ) -> Result<StepResult, ProtocolError> {
        self.step_with(count, timeout, STEP_THROUGH_ENABLED_WAIT)
    }

    fn step_with(
        &mut self,
        count: u64,
        timeout: Duration,
        flags: u32,
    ) -> Result<StepResult, ProtocolError> {
        let result = self.step_once(count, timeout, flags)?;
        if suspect(&result, flags) && came(&self.step_once(1, timeout, flags)?) {
            return Err(ProtocolError::Fault(ENDED_IN_WAIT));
        }
        Ok(result)
    }

    /// One STEP request and its reply.
    fn step_once(
        &mut self,
        count: u64,
        timeout: Duration,
        flags: u32,
    ) -> Result<StepResult, ProtocolError> {
        let mut p = Vec::with_capacity(16);
        p.extend_from_slice(&count.to_be_bytes());
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        p.extend_from_slice(&ms.to_be_bytes());
        if flags != 0 {
            p.extend_from_slice(&flags.to_be_bytes());
        }
        let r = self.call(msg::STEP, &p)?;
        if r.len() != 12 + STATE_SIZE {
            return Err(ProtocolError::Malformed("STEP reply has wrong size"));
        }
        Ok(StepResult {
            executed: get_u64(&r, 0),
            stop_reason: StopReason::from_u8(r[8])
                .ok_or(ProtocolError::Malformed("unknown stop reason"))?,
            state: CpuState::decode(&r[12..])?,
        })
    }

    /// Ends the session; a recording takes its name (D120).
    pub fn bye(mut self) -> Result<(), ProtocolError> {
        self.call(msg::BYE, &[])?;
        if let Link::Recording(_, recorder) = self.link {
            recorder.finish()?;
        }
        Ok(())
    }

    /// Sends one request and returns the reply payload.
    fn call(&mut self, msg_type: u16, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
        let request = frame(msg_type, payload);
        let (reply_type, body) = match &mut self.link {
            Link::Live(stream) => exchange(stream, &request)?,
            Link::Recording(stream, recorder) => {
                let (reply_type, body) = exchange(stream, &request)?;
                recorder.note(&request, reply_type, &body)?;
                (reply_type, body)
            }
            Link::Replaying(player) => player.answer(&request)?,
        };
        if reply_type == msg::ERROR {
            if body.len() < 4 {
                return Err(ProtocolError::Malformed("short ERROR message"));
            }
            let code = u16::from_be_bytes([body[0], body[1]]);
            let n = u16::from_be_bytes([body[2], body[3]]) as usize;
            let text = body.get(4..4 + n).unwrap_or(&[]);
            return Err(ProtocolError::Remote {
                code,
                message: String::from_utf8_lossy(text).into_owned(),
            });
        }
        if reply_type != (msg_type | msg::REPLY) {
            return Err(ProtocolError::Malformed(
                "reply type does not match request",
            ));
        }
        Ok(body)
    }
}

/// Sends `request`, a whole frame, and returns the reply's type and
/// payload.
fn exchange(stream: &mut TcpStream, request: &[u8]) -> Result<(u16, Vec<u8>), ProtocolError> {
    stream.write_all(request)?;
    let mut hdr = [0u8; 8];
    stream.read_exact(&mut hdr)?;
    let len = u32::from_be_bytes(hdr[0..4].try_into().unwrap()) as usize;
    if !(4..=MAX_MESSAGE).contains(&len) {
        return Err(ProtocolError::Malformed("invalid message length"));
    }
    let reply_type = u16::from_be_bytes([hdr[4], hdr[5]]);
    let mut body = vec![0u8; len - 4];
    stream.read_exact(&mut body)?;
    Ok((reply_type, body))
}

/// The payload of HELLO.
fn hello_request() -> Vec<u8> {
    let mut p = VERSION.to_be_bytes().to_vec();
    p.extend_from_slice(&[0, 0]);
    p
}

/// What the reply to HELLO says.
fn server_info(r: &[u8]) -> Result<ServerInfo, ProtocolError> {
    if r.len() < 18 {
        return Err(ProtocolError::Malformed("short HELLO reply"));
    }
    let version = u16::from_be_bytes([r[0], r[1]]);
    if version != VERSION {
        return Err(ProtocolError::Malformed("unsupported protocol version"));
    }
    let architectures = u32::from_be_bytes(r[4..8].try_into().unwrap());
    let main_size = get_u64(r, 8);
    let n = u16::from_be_bytes([r[16], r[17]]) as usize;
    let name = r
        .get(18..18 + n)
        .ok_or(ProtocolError::Malformed("short implementation name"))?;
    Ok(ServerInfo {
        version,
        architectures,
        main_size,
        implementation: String::from_utf8_lossy(name).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::protocol::{Arch, ORACLE_FAULT};
    use crate::record::MISFIT;

    /// A reply after `executed` instructions, with the PSW's first two
    /// bytes.
    fn reply(executed: u64, stop_reason: StopReason, psw: [u8; 2]) -> StepResult {
        let mut state = CpuState::new(Arch::S370);
        state.psw[..2].copy_from_slice(&psw);
        StepResult {
            executed,
            stop_reason,
            state,
        }
    }

    /// An enabled wait for channel 2, a disabled wait, and a PSW that
    /// does not wait (BC mode).
    const ENABLED: [u8; 2] = [0x20, 0x02];
    const DISABLED: [u8; 2] = [0x00, 0x02];
    const RUNNING: [u8; 2] = [0x00, 0x00];

    /// A server that answers HELLO, and the STEPs with `replies` in
    /// their order (the last one again and again); and the count of the
    /// STEPs it got.
    fn serve(replies: Vec<StepResult>) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let (addr, steps, _) = serve_noting(replies);
        (addr, steps)
    }

    /// The count and the flags of each STEP a server got.
    type Requests = Arc<Mutex<Vec<(u64, u32)>>>;

    /// [`serve`], and what each STEP asked for.
    fn serve_noting(
        replies: Vec<StepResult>,
    ) -> (std::net::SocketAddr, Arc<AtomicUsize>, Requests) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&steps);
        let requests = Requests::default();
        let noted = Arc::clone(&requests);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            loop {
                let mut hdr = [0u8; 8];
                if stream.read_exact(&mut hdr).is_err() {
                    return;
                }
                let len = u32::from_be_bytes(hdr[0..4].try_into().unwrap()) as usize;
                let kind = u16::from_be_bytes([hdr[4], hdr[5]]);
                let mut body = vec![0u8; len - 4];
                stream.read_exact(&mut body).unwrap();
                let mut payload = Vec::new();
                match kind {
                    msg::HELLO => {
                        payload.extend_from_slice(&VERSION.to_be_bytes());
                        payload.extend_from_slice(&[0, 0]);
                        payload.extend_from_slice(&1u32.to_be_bytes());
                        payload.extend_from_slice(&0u64.to_be_bytes());
                        payload.extend_from_slice(&4u16.to_be_bytes());
                        payload.extend_from_slice(b"test");
                    }
                    msg::STEP => {
                        let flags = body
                            .get(12..16)
                            .map_or(0, |f| u32::from_be_bytes(f.try_into().unwrap()));
                        noted.lock().unwrap().push((get_u64(&body, 0), flags));
                        let n = counted.fetch_add(1, Ordering::SeqCst);
                        let reply = &replies[n.min(replies.len() - 1)];
                        payload.extend_from_slice(&reply.executed.to_be_bytes());
                        payload.extend_from_slice(&[reply.stop_reason as u8, 0, 0, 0]);
                        payload.extend_from_slice(&reply.state.encode());
                    }
                    _ => {}
                }
                stream
                    .write_all(&frame(kind | msg::REPLY, &payload))
                    .unwrap();
            }
        });
        (addr, steps, requests)
    }

    const TIMEOUT: Duration = Duration::from_secs(5);

    /// What Hercules with the shim does now and then: a step that was to
    /// go on through an enabled wait comes back in it, and the next step
    /// takes the interruption. The first step ended too early: the
    /// oracle's fault, which reads as one.
    #[test]
    fn a_step_that_ends_in_the_wait_before_its_interruption_is_the_oracles_fault() {
        let (addr, steps, requests) = serve_noting(vec![
            reply(1, StopReason::WaitState, ENABLED),
            reply(1, StopReason::CountReached, RUNNING),
        ]);
        let (mut oracle, info) = Client::connect(addr).unwrap();
        assert_eq!(info.implementation, "test");
        let Err(ProtocolError::Fault(what)) = oracle.step_through_wait(7, TIMEOUT) else {
            panic!("no fault");
        };
        assert!(what.starts_with(ORACLE_FAULT), "{what}");
        assert!(what.contains("no difference of the emulator"), "{what}");
        assert_eq!(steps.load(Ordering::SeqCst), 2);
        // The second STEP is of one instruction and goes on through the
        // wait as well: without the flag it would end in the wait where
        // the interruption is not yet pending, and show nothing.
        assert_eq!(*requests.lock().unwrap(), [(7, 1), (1, 1)]);
    }

    /// The interruption can end in a wait again: the CPU has left the
    /// first wait all the same, with an instruction executed or without.
    #[test]
    fn an_interruption_that_leads_to_another_wait_shows_the_fault_too() {
        for after in [
            reply(0, StopReason::WaitState, DISABLED),
            reply(1, StopReason::WaitState, ENABLED),
            reply(0, StopReason::CountReached, RUNNING),
        ] {
            let (addr, _) = serve(vec![reply(1, StopReason::WaitState, ENABLED), after]);
            let (mut oracle, _) = Client::connect(addr).unwrap();
            assert!(matches!(
                oracle.step_through_wait(1, TIMEOUT),
                Err(ProtocolError::Fault(_))
            ));
        }
    }

    /// Where nothing is to come the oracle ends the step in the wait as
    /// well, and the next step executes nothing: the first reply is a
    /// result like any other, to be compared. A hang of the program, or
    /// an interruption that the emulator took and should not have, is
    /// not put down to the oracle.
    #[test]
    fn a_wait_in_which_nothing_comes_is_a_result() {
        for after in [
            reply(0, StopReason::WaitState, ENABLED),
            reply(0, StopReason::Timeout, ENABLED),
        ] {
            let first = reply(1, StopReason::WaitState, ENABLED);
            let (addr, steps) = serve(vec![first.clone(), after]);
            let (mut oracle, _) = Client::connect(addr).unwrap();
            assert_eq!(oracle.step_through_wait(1, TIMEOUT).unwrap(), first);
            assert_eq!(steps.load(Ordering::SeqCst), 2);
        }
    }

    /// Without the flag an enabled wait ends the step, by the same
    /// section: no second STEP is sent, whatever it would say.
    #[test]
    fn without_the_flag_an_enabled_wait_ends_the_step() {
        let first = reply(1, StopReason::WaitState, ENABLED);
        let (addr, steps) = serve(vec![
            first.clone(),
            reply(1, StopReason::CountReached, RUNNING),
        ]);
        let (mut oracle, _) = Client::connect(addr).unwrap();
        assert_eq!(oracle.step(1, TIMEOUT).unwrap(), first);
        assert_eq!(steps.load(Ordering::SeqCst), 1);
    }

    /// A scratch directory of a test, removed when the test ends, also
    /// on a panic.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ferrite-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn recorded(seed: &str) -> Recorded {
        Recorded {
            suite: "suite".into(),
            facts: vec![("seed".into(), seed.into())],
            notes: vec![
                ("record".into(), "the command that records".into()),
                ("when".into(), "the rule".into()),
            ],
        }
    }

    /// The requests of a run against a live oracle, recorded: a LOAD, a
    /// STEP, the case asked again, a LOAD and BYE.
    fn record(scratch: &Scratch) -> (StepResult, Arc<AtomicUsize>) {
        let (addr, steps) = serve(vec![reply(3, StopReason::CountReached, RUNNING)]);
        let spec = format!("record:{}@{addr}", scratch.0.display());
        let (mut oracle, info) = Client::open(&spec, &recorded("1")).unwrap();
        assert_eq!(info.implementation, "test");
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        let result = oracle.step(3, TIMEOUT).unwrap();
        assert!(oracle.again().unwrap());
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        oracle.bye().unwrap();
        (result, steps)
    }

    fn misfit(r: Result<impl Sized, ProtocolError>) -> String {
        match r {
            Err(ProtocolError::Misfit(what)) => {
                assert!(what.starts_with(MISFIT), "{what}");
                what
            }
            Err(e) => panic!("not a misfit: {e}"),
            Ok(_) => panic!("no misfit"),
        }
    }

    /// A recording answers the requests of the recorded run without the
    /// oracle, HELLO and the case asked again included (D120).
    #[test]
    fn a_recording_answers_the_recorded_requests() {
        let scratch = Scratch::new("oracle-replay");
        let (result, steps) = record(&scratch);
        assert!(recorded("1").file(&scratch.0).exists());
        let replay = format!("replay:{}", scratch.0.display());
        let (mut oracle, info) = Client::open(&replay, &recorded("1")).unwrap();
        assert_eq!(info.implementation, "test");
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        assert_eq!(oracle.step(3, TIMEOUT).unwrap(), result);
        assert!(oracle.again().unwrap());
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        oracle.bye().unwrap();
        assert_eq!(steps.load(Ordering::SeqCst), 1);
    }

    /// Another request than the recorded one, a case the recorded run
    /// asked again and this one does not, other facts and no recording:
    /// misfits, which name the request, the case and how to record again.
    #[test]
    fn what_does_not_fit_a_recording_is_a_misfit() {
        let scratch = Scratch::new("oracle-misfit");
        record(&scratch);
        let replay = format!("replay:{}", scratch.0.display());
        let (mut oracle, _) = Client::open(&replay, &recorded("1")).unwrap();
        oracle.case(7);
        let what = misfit(oracle.load(0x1000, &[1, 2, 4]));
        assert!(what.contains("request 1 (LOAD), case 7"), "{what}");
        assert!(
            what.contains(
                "record it again: the command that records (to be recorded again when the rule)"
            ),
            "{what}"
        );
        let (mut oracle, _) = Client::open(&replay, &recorded("1")).unwrap();
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        oracle.step(3, TIMEOUT).unwrap();
        let what = misfit(oracle.load(0x1000, &[1, 2, 3]));
        assert!(what.contains("asked the case again here"), "{what}");
        let what = misfit(Client::open(&replay, &recorded("2")));
        assert!(what.contains("recorded with seed 1, now 2"), "{what}");
        assert!(what.contains("the command that records"), "{what}");
        let elsewhere = format!("replay:{}", scratch.0.join("none").display());
        misfit(Client::open(&elsewhere, &recorded("1")));
    }

    /// A request whose check byte matches the recorded one by chance is
    /// answered, and BYE finds it, with the whole chain (amendment B).
    #[test]
    fn the_whole_chain_finds_what_the_byte_let_pass() {
        use crate::record::{FNV_BASIS, fnv1a};
        let scratch = Scratch::new("oracle-chain");
        let (addr, _) = serve(vec![reply(3, StopReason::CountReached, RUNNING)]);
        let spec = format!("record:{}@{addr}", scratch.0.display());
        let (mut oracle, _) = Client::open(&spec, &recorded("1")).unwrap();
        oracle.load(0x1000, &[0, 0]).unwrap();
        oracle.bye().unwrap();
        let load = |data: [u8; 2]| {
            let mut p = 0x1000u64.to_be_bytes().to_vec();
            p.extend_from_slice(&data);
            fnv1a(FNV_BASIS, &frame(msg::LOAD, &p))
        };
        let other = (1..=u16::MAX)
            .map(u16::to_be_bytes)
            .find(|d| load(*d) as u8 == load([0, 0]) as u8)
            .unwrap();
        let replay = format!("replay:{}", scratch.0.display());
        let (mut oracle, _) = Client::open(&replay, &recorded("1")).unwrap();
        assert!(oracle.replaying());
        oracle.load(0x1000, &other).unwrap();
        let what = misfit(oracle.bye());
        assert!(what.contains("(BYE)"), "{what}");
    }

    /// A run that does not end its session leaves no recording.
    #[test]
    fn a_run_without_bye_leaves_no_recording() {
        let scratch = Scratch::new("oracle-unfinished");
        let (addr, _) = serve(vec![reply(3, StopReason::CountReached, RUNNING)]);
        let spec = format!("record:{}@{addr}", scratch.0.display());
        let (mut oracle, _) = Client::open(&spec, &recorded("1")).unwrap();
        oracle.load(0x1000, &[1, 2, 3]).unwrap();
        drop(oracle);
        assert!(!recorded("1").file(&scratch.0).exists());
    }

    /// With the flag a disabled wait still ends the step, an
    /// interruption taken in the wait ends it with the count, the time
    /// may run out in the wait, the CPU may be stopped, and a step of no
    /// instructions comes back at once in the wait it found: results,
    /// each with its one STEP.
    #[test]
    fn what_ends_a_step_through_a_wait_as_it_should() {
        for first in [
            reply(1, StopReason::WaitState, DISABLED),
            reply(1, StopReason::CountReached, RUNNING),
            reply(1, StopReason::Timeout, ENABLED),
            reply(1, StopReason::Stopped, ENABLED),
            reply(0, StopReason::CountReached, ENABLED),
        ] {
            let (addr, steps) = serve(vec![
                first.clone(),
                reply(1, StopReason::CountReached, RUNNING),
            ]);
            let (mut oracle, _) = Client::connect(addr).unwrap();
            assert_eq!(oracle.step_through_wait(1, TIMEOUT).unwrap(), first);
            assert_eq!(steps.load(Ordering::SeqCst), 1);
        }
    }
}
