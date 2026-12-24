//! Recorded answers of the oracle (D120).
//!
//! A test that runs against a live oracle can record the oracle's
//! replies, and a later run can replay them without Hercules: the
//! requests of a test are a function of its seed and of Ferrite, and
//! the oracle's replies a function of the requests (D116 aside), so
//! that a run that sends the requests of the recorded run gets the
//! recorded replies. A run that sends another request than the
//! recording has, or with other settings, does not fit it, and fails
//! as such ([`MISFIT`]): it neither passes nor reports a difference of
//! Ferrite's, and the recording is to be made again against the live
//! oracle.
//!
//! A recording is a gzip stream (RFC 1952) of
//!
//! 1. the line `FERRITE ORACLE RECORDING 1`;
//! 2. the header: lines `key: value`, ended by an empty line. The
//!    harness's facts (the suite, the seed, the cases, the oracle's
//!    configuration, ...) must be the same on replay; its notes (the
//!    commit, the command that records again, ...) only inform. The
//!    key `hello` holds the oracle's reply to HELLO, in hexadecimal;
//! 3. an entry for each request after HELLO, in their order: the low
//!    byte of the chain (below), the reply's type (u16) and length
//!    (u32), all 8 bytes of the chain where the reply is one to RESET or
//!    BYE, and the reply; all big-endian.
//!
//! The chain is FNV-1a with 64 bits (offset basis X'CBF29CE484222325',
//! prime X'100000001B3') over every request of the session after HELLO,
//! each request's whole frame with its length field, in their order: the
//! value after a request is its chain. A request that differs from the
//! recorded one changes the chain for good; its own byte shows it with
//! the probability 255/256, each later request's byte again, and the
//! next RESET or BYE for certain (D120, amendment B).
//!
//! A reply to READ_STORAGE is kept XOR what the recording itself says
//! the storage holds at the time: zero after a RESET that clears it,
//! then the data of each LOAD and of each READ_STORAGE reply before.
//! What a test reads back is mostly what it loaded, so that most of
//! such a reply is zero in the recording, which compresses it. The base
//! follows from the recording and from requests that fit it alone,
//! never from Ferrite's state.
//!
//! An entry of the type X'0000' in place of a reply marks that the
//! harness asked a case again because the oracle's answer differed
//! (D116); on replay the harness asks again where the recording did.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::protocol::{ProtocolError, STATE_SIZE, get_u64, msg};

/// The first line of a recording.
const MAGIC: &str = "FERRITE ORACLE RECORDING 1";

/// The type of the entry that marks a case asked again (D116); no
/// reply has it.
const AGAIN: u16 = 0x0000;

/// How every misfit of a replayed run and its recording begins when it
/// is printed ([`ProtocolError::Misfit`]): no difference of the
/// emulator, and no fault of the oracle.
pub const MISFIT: &str = "RECORDING DOES NOT FIT";

/// What a harness adds to a difference it finds on replay before the
/// chain's next whole check: a request of the run may have differed
/// from the recorded one with a check byte that matched all the same
/// (D120, amendment B).
pub const REPLAYED: &str = "(replayed: a request that differed from the recorded one and \
     matched its check byte shows only at the next RESET or BYE as a recording that does not \
     fit; run the test against the live oracle, or record it again, before taking this for \
     a difference of the emulator)";

/// The size of a page of the [`Shadow`].
const PAGE: usize = 4096;

/// The offset basis of FNV-1a with 64 bits: the chain before the first
/// request.
pub const FNV_BASIS: u64 = 0xCBF2_9CE4_8422_2325;

/// FNV-1a with 64 bits over `bytes`, going on from `h`: the chain of a
/// recording after a request whose frame is `bytes`, from the chain
/// before it.
pub fn fnv1a(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Whether an entry with a reply of this type carries the whole chain:
/// one to RESET, which begins a case, or to BYE, which ends the session.
fn whole(reply_type: u16) -> bool {
    reply_type == msg::RESET | msg::REPLY || reply_type == msg::BYE | msg::REPLY
}

/// What a recording is made of and with, as `key: value` lines of its
/// header.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    /// The test whose requests are recorded; the recording's file is
    /// named after it.
    pub suite: String,
    /// What must be the same on replay: the seed, the number of cases,
    /// the oracle's configuration and binary.
    pub facts: Vec<(String, String)>,
    /// What only informs: the commit, the command that records again,
    /// when to record again.
    pub notes: Vec<(String, String)>,
}

impl Recorded {
    /// What a recording of `suite` is made of and with: the harness's
    /// `facts` (the seed, the cases) with those of `FERRITE_ORACLE_FACTS`
    /// (the oracle's configuration and binary), and the notes of
    /// `FERRITE_ORACLE_NOTES` (the commit, the command that records
    /// again). A gate gives both variables, as `key=value` pairs
    /// separated by `;`.
    pub fn new(suite: &str, facts: &[(&str, String)]) -> Self {
        let pairs = |var: &str| -> Vec<(String, String)> {
            std::env::var(var)
                .unwrap_or_default()
                .split(';')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .collect()
        };
        let mut all: Vec<(String, String)> = facts
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        all.extend(pairs("FERRITE_ORACLE_FACTS"));
        Self {
            suite: suite.to_owned(),
            facts: all,
            notes: pairs("FERRITE_ORACLE_NOTES"),
        }
    }

    /// The file of the recording of this suite in `dir`.
    pub fn file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.oracle", self.suite))
    }
}

/// The oracle's storage and CPU state as a recording's own requests and
/// replies give them: the bases that a READ_STORAGE reply and the state
/// in a STEP reply are kept against.
#[derive(Default)]
struct Shadow {
    pages: HashMap<u64, Box<[u8; PAGE]>>,
    state: Option<Vec<u8>>,
}

impl Shadow {
    /// Each piece of `len` bytes at `address` within one page: the
    /// page, the offset in it, the offset in the data, the length.
    fn pieces(address: u64, len: usize) -> impl Iterator<Item = (u64, usize, usize, usize)> {
        let mut done = 0;
        std::iter::from_fn(move || {
            if done == len {
                return None;
            }
            let a = address + done as u64;
            let off = (a % PAGE as u64) as usize;
            let n = (PAGE - off).min(len - done);
            let piece = (a / PAGE as u64, off, done, n);
            done += n;
            Some(piece)
        })
    }

    fn write(&mut self, address: u64, data: &[u8]) {
        for (page, off, at, n) in Self::pieces(address, data.len()) {
            let p = self
                .pages
                .entry(page)
                .or_insert_with(|| Box::new([0; PAGE]));
            p[off..off + n].copy_from_slice(&data[at..at + n]);
        }
    }

    fn xor(&self, address: u64, data: &mut [u8]) {
        for (page, off, at, n) in Self::pieces(address, data.len()) {
            if let Some(p) = self.pages.get(&page) {
                for (d, s) in data[at..at + n].iter_mut().zip(&p[off..off + n]) {
                    *d ^= s;
                }
            }
        }
    }

    /// What `request`, a whole frame, and its reply (plain) tell of the
    /// storage.
    fn follow(&mut self, request: &[u8], reply_type: u16, reply: &[u8]) {
        let p = &request[8..];
        match kind(request) {
            msg::RESET if p.get(1).is_some_and(|&clear| clear != 0) => self.pages.clear(),
            msg::LOAD if p.len() >= 8 => self.write(get_u64(p, 0), &p[8..]),
            msg::READ_STORAGE if reply_type == msg::READ_STORAGE | msg::REPLY => {
                self.write(get_u64(p, 0), reply);
            }
            msg::SET_STATE if p.len() == STATE_SIZE => self.state = Some(p.to_vec()),
            msg::GET_STATE if reply_type == msg::GET_STATE | msg::REPLY => {
                self.state = Some(reply.to_vec());
            }
            msg::STEP if reply_type == msg::STEP | msg::REPLY && reply.len() == 12 + STATE_SIZE => {
                self.state = Some(reply[12..].to_vec());
            }
            _ => {}
        }
    }

    /// Turns a plain READ_STORAGE reply or STEP reply into the recorded
    /// one, and back: the data XOR the storage, the state XOR the last
    /// state set, read or stepped to.
    fn code(&self, request: &[u8], reply_type: u16, reply: &mut [u8]) {
        match kind(request) {
            msg::READ_STORAGE if reply_type == msg::READ_STORAGE | msg::REPLY => {
                self.xor(get_u64(&request[8..], 0), reply);
            }
            msg::STEP if reply_type == msg::STEP | msg::REPLY && reply.len() == 12 + STATE_SIZE => {
                if let Some(state) = &self.state {
                    for (d, s) in reply[12..].iter_mut().zip(state) {
                        *d ^= s;
                    }
                }
            }
            _ => {}
        }
    }
}

/// The type of a request, a whole frame.
fn kind(request: &[u8]) -> u16 {
    u16::from_be_bytes([request[4], request[5]])
}

/// The name of a request's type, for a message.
fn name(t: u16) -> String {
    match t {
        msg::HELLO => "HELLO".into(),
        msg::BYE => "BYE".into(),
        msg::RESET => "RESET".into(),
        msg::LOAD => "LOAD".into(),
        msg::SET_KEYS => "SET_KEYS".into(),
        msg::READ_KEYS => "READ_KEYS".into(),
        msg::READ_STORAGE => "READ_STORAGE".into(),
        msg::CHANGED_PAGES => "CHANGED_PAGES".into(),
        msg::SET_STATE => "SET_STATE".into(),
        msg::GET_STATE => "GET_STATE".into(),
        msg::STEP => "STEP".into(),
        other => format!("type X'{other:04X}'"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Writes a recording while a test runs against a live oracle. The file
/// takes its name only when the test ends its session ([`Self::finish`]):
/// a run that fails leaves its `.part` alone, and no recording.
pub(crate) struct Recorder {
    out: GzEncoder<BufWriter<File>>,
    part: PathBuf,
    path: PathBuf,
    shadow: Shadow,
    chain: u64,
}

impl Recorder {
    /// Begins the recording of `recorded` in `dir`, after a HELLO that
    /// `hello` replied to.
    pub(crate) fn create(dir: &Path, recorded: &Recorded, hello: &[u8]) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = recorded.file(dir);
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let mut out = GzEncoder::new(BufWriter::new(File::create(&part)?), Compression::default());
        writeln!(out, "{MAGIC}")?;
        writeln!(out, "suite: {}", recorded.suite)?;
        for (k, v) in recorded.facts.iter().chain(&recorded.notes) {
            writeln!(out, "{k}: {v}")?;
        }
        writeln!(out, "hello: {}", hex(hello))?;
        writeln!(out)?;
        Ok(Self {
            out,
            part,
            path,
            shadow: Shadow::default(),
            chain: FNV_BASIS,
        })
    }

    /// Records the reply to `request`, a whole frame.
    pub(crate) fn note(&mut self, request: &[u8], reply_type: u16, reply: &[u8]) -> io::Result<()> {
        self.chain = fnv1a(self.chain, request);
        let mut body = reply.to_vec();
        self.shadow.code(request, reply_type, &mut body);
        self.entry(self.chain, reply_type, &body)?;
        self.shadow.follow(request, reply_type, reply);
        Ok(())
    }

    /// Marks that the harness asks a case again.
    pub(crate) fn again(&mut self) -> io::Result<()> {
        self.entry(0, AGAIN, &[])
    }

    fn entry(&mut self, chain: u64, reply_type: u16, body: &[u8]) -> io::Result<()> {
        let len = u32::try_from(body.len()).map_err(io::Error::other)?;
        self.out.write_all(&[chain as u8])?;
        self.out.write_all(&reply_type.to_be_bytes())?;
        self.out.write_all(&len.to_be_bytes())?;
        if whole(reply_type) {
            self.out.write_all(&chain.to_be_bytes())?;
        }
        self.out.write_all(body)
    }

    /// Ends the recording and gives it its name.
    pub(crate) fn finish(self) -> io::Result<()> {
        let mut file = self.out.finish()?;
        file.flush()?;
        drop(file);
        std::fs::rename(&self.part, &self.path)
    }
}

/// One entry of a recording.
struct Entry {
    /// The low byte of the chain.
    check: u8,
    /// The whole chain, after RESET and BYE.
    chain: Option<u64>,
    reply_type: u16,
    body: Vec<u8>,
}

/// What a misfit with the recording of `header` says to do: record it
/// again, with the command and the rule of its notes `record` and `when`.
fn remedy(header: &HashMap<String, String>) -> String {
    let mut what = match header.get("record") {
        Some(command) => format!("record it again: {command}"),
        None => "record it again against the live oracle".to_owned(),
    };
    if let Some(when) = header.get("when") {
        what += &format!(" (to be recorded again when {when})");
    }
    what
}

/// Answers a test's requests from a recording.
pub(crate) struct Player {
    input: BufReader<GzDecoder<BufReader<File>>>,
    path: PathBuf,
    hello: Vec<u8>,
    record: String,
    next: Option<Entry>,
    shadow: Shadow,
    chain: u64,
    answered: u64,
    case: Option<usize>,
}

impl Player {
    /// Opens the recording of `recorded` in `dir`; its header must have
    /// the suite and the facts of `recorded`.
    pub(crate) fn open(dir: &Path, recorded: &Recorded) -> Result<Self, ProtocolError> {
        let path = recorded.file(dir);
        let misfit = |why: String| {
            ProtocolError::Misfit(format!(
                "{MISFIT}: {}: {why}; record it against the live oracle",
                path.display()
            ))
        };
        let file = File::open(&path).map_err(|e| misfit(format!("{e}")))?;
        let mut input = BufReader::new(GzDecoder::new(BufReader::new(file)));
        let mut header = HashMap::new();
        let mut line = String::new();
        let mut first = true;
        loop {
            line.clear();
            input
                .read_line(&mut line)
                .map_err(|e| misfit(format!("{e}")))?;
            let text = line.trim_end_matches('\n');
            if first {
                if text != MAGIC {
                    return Err(misfit("no recording of the oracle".into()));
                }
                first = false;
                continue;
            }
            if line.is_empty() {
                return Err(misfit("the header has no end".into()));
            }
            if text.is_empty() {
                break;
            }
            let (k, v) = text
                .split_once(": ")
                .ok_or_else(|| misfit(format!("a line of the header without a key: {text}")))?;
            header.insert(k.to_owned(), v.to_owned());
        }
        let record = remedy(&header);
        let expect = std::iter::once(("suite".to_owned(), recorded.suite.clone()))
            .chain(recorded.facts.iter().cloned());
        for (k, v) in expect {
            let why = match header.get(&k) {
                Some(had) if *had == v => continue,
                Some(had) => format!("recorded with {k} {had}, now {v}"),
                None => format!("recorded without {k}, now {v}"),
            };
            return Err(ProtocolError::Misfit(format!(
                "{MISFIT}: {}: {why}; {record}",
                path.display()
            )));
        }
        let hello = header
            .get("hello")
            .and_then(|h| unhex(h))
            .ok_or_else(|| misfit("no reply to HELLO in the header".into()))?;
        let mut player = Self {
            input,
            path,
            hello,
            record,
            next: None,
            shadow: Shadow::default(),
            chain: FNV_BASIS,
            answered: 0,
            case: None,
        };
        player.next = player.read()?;
        Ok(player)
    }

    /// Names the case the next requests belong to, for a misfit's
    /// message.
    pub(crate) fn case(&mut self, n: usize) {
        self.case = Some(n);
    }

    fn read(&mut self) -> Result<Option<Entry>, ProtocolError> {
        let mut head = [0u8; 7];
        match self.input.read(&mut head[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(e) => return Err(self.misfit(None, &format!("{e}"))),
        }
        let reply_type = |head: &[u8; 7]| u16::from_be_bytes([head[1], head[2]]);
        let mut chain = None;
        let mut body = Vec::new();
        let rest = self.input.read_exact(&mut head[1..]).and_then(|()| {
            if whole(reply_type(&head)) {
                let mut whole = [0u8; 8];
                self.input.read_exact(&mut whole)?;
                chain = Some(u64::from_be_bytes(whole));
            }
            body = vec![0; u32::from_be_bytes(head[3..7].try_into().unwrap()) as usize];
            self.input.read_exact(&mut body)
        });
        if let Err(e) = rest {
            return Err(self.misfit(None, &format!("cut short: {e}")));
        }
        Ok(Some(Entry {
            check: head[0],
            chain,
            reply_type: reply_type(&head),
            body,
        }))
    }

    fn misfit(&self, request: Option<&[u8]>, why: &str) -> ProtocolError {
        // A request that has no answer, or the entry after the last one
        // answered that could not be read.
        let at = match request {
            Some(r) => format!("request {} ({})", self.answered + 1, name(kind(r))),
            None => format!("the entry after request {}", self.answered),
        };
        let case = self
            .case
            .map_or_else(String::new, |n| format!(", case {n}"));
        ProtocolError::Misfit(format!(
            "{MISFIT}: {}, {at}{case}: {why}. The run sent other requests than the \
             run it was recorded from, or has other settings; no difference of the emulator \
             and no fault of the oracle: {}",
            self.path.display(),
            self.record
        ))
    }

    /// The recorded reply to `request`, a whole frame.
    pub(crate) fn answer(&mut self, request: &[u8]) -> Result<(u16, Vec<u8>), ProtocolError> {
        if kind(request) == msg::HELLO {
            return Ok((msg::HELLO | msg::REPLY, self.hello.clone()));
        }
        let Some(entry) = self.next.take() else {
            return Err(self.misfit(Some(request), "the recording ends before it"));
        };
        if entry.reply_type == AGAIN {
            return Err(self.misfit(
                Some(request),
                "the recorded run asked the case again here, this one did not",
            ));
        }
        let chain = fnv1a(self.chain, request);
        if entry.check != chain as u8 || entry.chain.is_some_and(|c| c != chain) {
            return Err(self.misfit(Some(request), "the recording has another request here"));
        }
        if entry.reply_type != kind(request) | msg::REPLY && entry.reply_type != msg::ERROR {
            return Err(self.misfit(
                Some(request),
                "the recording has another type of request here",
            ));
        }
        self.chain = chain;
        let mut body = entry.body;
        self.shadow.code(request, entry.reply_type, &mut body);
        self.shadow.follow(request, entry.reply_type, &body);
        self.answered += 1;
        if kind(request) == msg::BYE {
            if self.read()?.is_some() {
                return Err(self.misfit(Some(request), "the recording goes on after it"));
            }
        } else {
            self.next = self.read()?;
        }
        Ok((entry.reply_type, body))
    }

    /// Whether the recorded run asked the case again here.
    pub(crate) fn again(&mut self) -> Result<bool, ProtocolError> {
        if self.next.as_ref().is_some_and(|e| e.reply_type == AGAIN) {
            self.next = self.read()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chain is FNV-1a's: the values of its definition for "",
    /// "a" and "foobar", and "foobar" in two parts.
    #[test]
    fn the_chain_is_fnv1a() {
        assert_eq!(fnv1a(FNV_BASIS, b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a(FNV_BASIS, b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a(FNV_BASIS, b"foobar"), 0x8594_4171_F739_67E8);
        assert_eq!(
            fnv1a(fnv1a(FNV_BASIS, b"foo"), b"bar"),
            0x8594_4171_F739_67E8
        );
    }

    #[test]
    fn hex_round_trip() {
        let b = [0x00, 0x7F, 0xA5, 0xFF];
        assert_eq!(hex(&b), "007FA5FF");
        assert_eq!(unhex("007FA5FF").unwrap(), b);
        assert!(unhex("0").is_none());
        assert!(unhex("0G").is_none());
    }

    /// The shadow across a page boundary: LOAD writes it, READ_STORAGE's
    /// reply is coded against it and then written, a clearing RESET
    /// empties it and one that does not clear leaves it.
    #[test]
    fn the_shadow_follows_the_requests() {
        use crate::protocol::frame;
        let load = |at: u64, data: &[u8]| {
            let mut p = at.to_be_bytes().to_vec();
            p.extend_from_slice(data);
            frame(msg::LOAD, &p)
        };
        let read = |at: u64, len: u32| {
            let mut p = at.to_be_bytes().to_vec();
            p.extend_from_slice(&len.to_be_bytes());
            frame(msg::READ_STORAGE, &p)
        };
        let reset = |clear: u8| frame(msg::RESET, &[0, clear, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let r = msg::READ_STORAGE | msg::REPLY;
        let mut s = Shadow::default();
        s.follow(&load(0x0FFE, &[1, 2, 3, 4]), msg::LOAD | msg::REPLY, &[]);
        let plain = [1, 2, 7, 4, 9];
        let coded = |s: &Shadow| {
            let mut reply = plain;
            s.code(&read(0x0FFE, 5), r, &mut reply);
            reply
        };
        // Against what LOAD wrote, zero beyond it.
        assert_eq!(coded(&s), [0, 0, 4, 0, 9]);
        // Against the reply that was read.
        s.follow(&read(0x0FFE, 5), r, &plain);
        assert_eq!(coded(&s), [0; 5]);
        s.follow(&reset(0), msg::RESET | msg::REPLY, &[]);
        assert_eq!(coded(&s), [0; 5]);
        s.follow(&reset(1), msg::RESET | msg::REPLY, &[]);
        assert_eq!(coded(&s), plain);
    }
}
