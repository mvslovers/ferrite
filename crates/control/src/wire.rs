//! The frames of the control connection between a service element and
//! its CPC process (D229 Q2): a length of 4 bytes, big-endian, then that
//! many bytes of one JSON value in UTF-8, at most [`MAX_FRAME`].
//!
//! The service element sends [`ToCpc::Open`], then [`ToCpc::Order`]s; the
//! CPC sends [`FromCpc::Opened`], then events, replies and refusals in the
//! order it made them, so a reply comes after every event before it on
//! the wire too (D224 note 2). Both enums are externally tagged, serde's
//! default, as the control interface's types are.
//!
//! The enums only grow within a protocol version (D220 A1): a reader
//! tells a frame of a kind it knows but whose content it cannot read (an
//! event or an order of a newer Ferrite) from one that is not a frame of
//! the connection at all ([`decode_from_cpc`], [`decode_to_cpc`]).

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Event, Order, Refused, Reply};

/// The longest frame, without its length: a display of 1 MiB of storage
/// is about 8 MB as JSON.
pub const MAX_FRAME: usize = 64 << 20;

/// The longest frame of the opening ([`ToCpc::Open`], [`FromCpc::Opened`]),
/// so that a peer that has not shown its token yet cannot make the CPC
/// allocate much.
pub const MAX_OPENING: usize = 4096;

/// How long each end waits for the other's opening (D229 Q3, Q6), and the
/// service element for the connection itself.
pub const OPENING: Duration = Duration::from_secs(5);

/// What the service element sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToCpc {
    /// The first frame: the token of the CPC's files (D229 Q3).
    Open {
        /// The token, as the file has it.
        token: String,
    },
    /// An order.
    Order(Order),
}

/// What the CPC sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromCpc {
    /// The answer to a right [`ToCpc::Open`], with the number of events
    /// the CPC dropped while no service element was connected (D229 Q5).
    Opened {
        /// The events dropped.
        lost: u64,
    },
    /// An event.
    Event(Event),
    /// A reply.
    Reply(Reply),
    /// An order refused.
    Refused(Refused),
}

/// Why no frame was read.
#[derive(Debug)]
pub enum ReadError {
    /// The connection ended before a frame began.
    Closed,
    /// The connection ended inside a frame.
    Truncated,
    /// The frame is longer than the reader takes (its length).
    TooLong(usize),
    /// The host's error, a read's timeout among them.
    Io(io::Error),
}

impl ReadError {
    /// Whether a read's timeout ended it: `WouldBlock` on Unix,
    /// `TimedOut` on Windows.
    pub fn timed_out(&self) -> bool {
        matches!(self, Self::Io(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => write!(f, "the connection ended"),
            Self::Truncated => write!(f, "the connection ended inside a frame"),
            Self::TooLong(n) => write!(f, "a frame of {n} bytes, longer than the connection takes"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Reads one frame of at most `limit` bytes from `r`: its JSON. The
/// length is checked before anything is allocated for the frame, and the
/// frame's buffer grows only with what arrives.
pub fn read_frame(r: &mut impl Read, limit: usize) -> Result<Vec<u8>, ReadError> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Err(ReadError::Closed),
            Ok(0) => return Err(ReadError::Truncated),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ReadError::Io(e)),
        }
    }
    let len = u32::from_be_bytes(head) as usize;
    if len > limit {
        return Err(ReadError::TooLong(len));
    }
    let mut body = Vec::with_capacity(len.min(64 << 10));
    r.take(len as u64)
        .read_to_end(&mut body)
        .map_err(ReadError::Io)?;
    if body.len() < len {
        return Err(ReadError::Truncated);
    }
    Ok(body)
}

/// A frame that would be longer than [`MAX_FRAME`].
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

/// A writer that refuses to grow beyond the longest frame, so that a value
/// too long for the connection is not serialized to its end.
struct Capped(Vec<u8>);

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.len() - 4 + buf.len() > MAX_FRAME {
            return Err(io::Error::other(TOO_LONG));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The error text of [`Capped`].
const TOO_LONG: &str = "longer than a frame";

/// `value` as a frame: its length, then its JSON.
pub fn frame(value: &impl Serialize) -> Result<Vec<u8>, TooLong> {
    let mut out = Capped(vec![0; 4]);
    // The control interface's types have no maps and no floats, so
    // serde_json fails only on the cap.
    serde_json::to_writer(&mut out, value).map_err(|_| TooLong)?;
    let mut bytes = out.0;
    let len = u32::try_from(bytes.len() - 4).map_err(|_| TooLong)?;
    bytes[..4].copy_from_slice(&len.to_be_bytes());
    Ok(bytes)
}

/// A frame of the CPC, as the service element reads it.
#[derive(Debug, PartialEq, Eq)]
pub enum FromCpcFrame {
    /// A frame it knows.
    Known(FromCpc),
    /// An event it cannot read (a newer CPC's): skipped.
    UnknownEvent(String),
    /// A reply or refusal it cannot read, with its order's id: that
    /// order's refusal.
    UnreadableReply {
        /// The order's id.
        id: u64,
        /// Why it cannot be read.
        why: String,
    },
    /// Not a frame of the connection: it ends.
    Malformed(String),
}

/// A frame of the service element, as the CPC reads it.
#[derive(Debug, PartialEq, Eq)]
pub enum ToCpcFrame {
    /// A frame it knows.
    Known(ToCpc),
    /// An order it cannot read (a newer service element's), with its id:
    /// refused.
    UnreadableOrder {
        /// The order's id.
        id: u64,
        /// Why it cannot be read.
        why: String,
    },
    /// Not a frame of the connection: it ends.
    Malformed(String),
}

/// The tag of an externally tagged frame, and the `id` of its content if
/// it has one: what can be read of a frame whose content cannot.
fn tag_of(bytes: &[u8]) -> Option<(String, Option<u64>)> {
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
        return None;
    };
    if map.len() != 1 {
        return None;
    }
    let (tag, content) = map.into_iter().next()?;
    let id = content.get("id").and_then(Value::as_u64);
    Some((tag, id))
}

/// Reads a frame of the CPC (D229 Q2).
pub fn decode_from_cpc(bytes: &[u8]) -> FromCpcFrame {
    let why = match serde_json::from_slice::<FromCpc>(bytes) {
        Ok(known) => return FromCpcFrame::Known(known),
        Err(e) => e.to_string(),
    };
    match tag_of(bytes) {
        Some((tag, _)) if tag == "Event" => FromCpcFrame::UnknownEvent(why),
        Some((tag, Some(id))) if tag == "Reply" || tag == "Refused" => {
            FromCpcFrame::UnreadableReply { id, why }
        }
        _ => FromCpcFrame::Malformed(why),
    }
}

/// Reads a frame of the service element.
pub fn decode_to_cpc(bytes: &[u8]) -> ToCpcFrame {
    let why = match serde_json::from_slice::<ToCpc>(bytes) {
        Ok(known) => return ToCpcFrame::Known(known),
        Err(e) => e.to_string(),
    };
    match tag_of(bytes) {
        Some((tag, Some(id))) if tag == "Order" => ToCpcFrame::UnreadableOrder { id, why },
        _ => ToCpcFrame::Malformed(why),
    }
}

/// A stream read until a point in time: each read waits at most until
/// then, so that a peer that sends a byte at a time cannot stretch the
/// opening.
pub struct Until<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl<'a> Until<'a> {
    /// `stream` read until `until`.
    pub fn new(stream: &'a TcpStream, until: Instant) -> Self {
        Self { stream, until }
    }
}

impl Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut s = self.stream;
        s.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Backend, CompareHit, CompareSpace, ConsoleOutput, ConsoleState, CpuStatus, DeviceState,
        Ended, FaultArea, FaultKind, FaultPlace, FaultRecord, FaultState, Highest,
        InterruptionClass, MediumState, Message, OrderKind, Peak, Rate, ReferenceKind,
        RegisterKind, ReplyKind, Report, Source, State, StepInstruction, StepInterruption,
        StepRecord, StepRegister, StoppedBy,
    };

    fn read_all(bytes: &[u8], limit: usize) -> Vec<Result<Vec<u8>, String>> {
        let mut r = bytes;
        let mut out = Vec::new();
        loop {
            match read_frame(&mut r, limit) {
                Err(ReadError::Closed) => return out,
                Ok(f) => out.push(Ok(f)),
                Err(e) => {
                    out.push(Err(e.to_string()));
                    return out;
                }
            }
        }
    }

    #[test]
    fn a_frame_is_its_length_and_its_json() {
        let f = frame(&ToCpc::Open { token: "ab".into() }).unwrap();
        let json = br#"{"Open":{"token":"ab"}}"#;
        assert_eq!(&f[..4], &(json.len() as u32).to_be_bytes());
        assert_eq!(&f[4..], json);
        assert_eq!(read_all(&f, MAX_FRAME), vec![Ok(json.to_vec())]);
    }

    #[test]
    fn the_end_of_the_stream_inside_a_frame_or_its_length() {
        let f = frame(&FromCpc::Opened { lost: 0 }).unwrap();
        for cut in 1..f.len() {
            let got = read_all(&f[..cut], MAX_FRAME);
            assert_eq!(got.len(), 1, "{cut}");
            assert!(got[0].as_ref().unwrap_err().contains("inside"), "{cut}");
        }
    }

    #[test]
    fn a_length_over_the_limit_is_refused_before_its_bytes() {
        let mut bytes = (MAX_OPENING as u32 + 1).to_be_bytes().to_vec();
        bytes.extend_from_slice(b"{}");
        let mut r = &bytes[..];
        assert!(matches!(
            read_frame(&mut r, MAX_OPENING),
            Err(ReadError::TooLong(n)) if n == MAX_OPENING + 1
        ));
        let mut r = &u32::MAX.to_be_bytes()[..];
        assert!(matches!(
            read_frame(&mut r, MAX_FRAME),
            Err(ReadError::TooLong(_))
        ));
    }

    #[test]
    fn a_value_longer_than_a_frame_is_not_framed() {
        let text = "x".repeat(MAX_FRAME);
        let event = FromCpc::Event(Event::Message(Message::info(1, text)));
        assert_eq!(frame(&event), Err(TooLong));
        let fits = Event::Message(Message::info(1, "x".repeat(MAX_FRAME - 100)));
        assert!(frame(&FromCpc::Event(fits)).is_ok());
    }

    #[test]
    fn the_frames_of_each_kind_read_back() {
        let frames = [
            FromCpc::Opened { lost: 3 },
            FromCpc::Event(Event::Console {
                device: 9,
                output: ConsoleOutput::Proceed(true),
            }),
            FromCpc::Event(Event::Console {
                device: 9,
                output: ConsoleOutput::TypedAhead(2),
            }),
            FromCpc::Event(Event::CompareHit(CompareHit {
                compare: 2,
                source: Source::Cpu(1),
                kind: ReferenceKind::Store,
                address: 0x800,
                space: Some(CompareSpace::Real),
                psw: Some([0, 0, 0, 0, 0, 0, 0x10, 0x04]),
                at_stop: Some([0, 0, 0, 0, 0, 0, 0x10, 0x08]),
                stopped: vec![0, 1],
            })),
            FromCpc::Event(Event::CompareHit(CompareHit {
                compare: 3,
                source: Source::Device {
                    set: 1,
                    address: 0x0C0,
                },
                kind: ReferenceKind::IoRead,
                address: 0x3000,
                space: Some(CompareSpace::Absolute),
                psw: None,
                at_stop: None,
                stopped: vec![1],
            })),
            FromCpc::Reply(Reply {
                id: 7,
                kind: ReplyKind::Hello {
                    version: 1,
                    cpus: 2,
                    console: Some(9),
                    tn3270: Some("127.0.0.1:3270".into()),
                },
            }),
            FromCpc::Reply(Reply {
                id: 9,
                kind: ReplyKind::Consoles(vec![ConsoleState {
                    device: 0x01F,
                    device_type: "1052".into(),
                    backend: Backend::Telnet,
                    read_waiting: true,
                    typed_ahead: 1,
                    connected: Some(true),
                }]),
            }),
            FromCpc::Reply(Reply {
                id: 10,
                kind: ReplyKind::Devices(vec![DeviceState {
                    number: 0x180,
                    device_type: "3420".into(),
                    model: Some("8".into()),
                    control_units: vec![0x018],
                    paths: vec![0x01, 0x02],
                    attached: true,
                    not_attached: None,
                    backend: Some("tape".into()),
                    ready: Some(true),
                    lu: None,
                    session: None,
                    medium: Some(MediumState {
                        file: "/cpcs/mvs/tapes/t1.aws".into(),
                        binary: None,
                        eof: None,
                        read_only: Some(true),
                    }),
                    starts: Some(17),
                    channel_set: None,
                }]),
            }),
            FromCpc::Reply(Reply {
                id: 11,
                kind: ReplyKind::Faults(vec![FaultState {
                    place: FaultPlace::Track {
                        cylinder: 5,
                        head: 1,
                        record: Some(FaultRecord::Id(3)),
                    },
                    area: FaultArea::Data,
                    kind: FaultKind::Correctable,
                    times: Some(2),
                    at: 10,
                    pattern: vec![0x80, 0x01],
                }]),
            }),
            FromCpc::Refused(Refused {
                id: 8,
                text: "no".into(),
            }),
        ];
        for f in frames {
            let bytes = frame(&f).unwrap();
            assert_eq!(decode_from_cpc(&bytes[4..]), FromCpcFrame::Known(f));
        }
        let order = ToCpc::Order(Order::new(5, OrderKind::Status));
        let bytes = frame(&order).unwrap();
        assert_eq!(decode_to_cpc(&bytes[4..]), ToCpcFrame::Known(order));
        // The service element's fault names a device number only; the
        // operator's leaves the member out, as a service
        // element of an earlier build does.
        for by_number in [true, false] {
            let order = ToCpc::Order(Order::new(
                6,
                OrderKind::Fault {
                    device: 0x190,
                    operands: vec!["clear".into()],
                    by_number,
                },
            ));
            let bytes = frame(&order).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&bytes[4..]).contains("by_number"),
                by_number
            );
            assert_eq!(decode_to_cpc(&bytes[4..]), ToCpcFrame::Known(order));
        }
    }

    /// The record of a step (D263) reads back; a stop and a status without
    /// one leave the member out, so that a frame of an earlier CPC is read
    /// as one with none.
    #[test]
    fn a_step_or_none() {
        let interruption = StepInterruption {
            class: InterruptionClass::External,
            code: 0x1004,
            psw: [0, 0, 0, 0, 0, 0, 0x10, 0],
        };
        let step = StepRecord {
            before: vec![interruption],
            executed: vec![StepInstruction {
                address: 0x1000,
                bytes: vec![0x2A, 0x02],
                relative: false,
            }],
            none: None,
            registers: vec![StepRegister {
                kind: RegisterKind::FloatingPoint,
                number: 0,
                before: 0,
                after: u64::MAX,
            }],
            after: vec![],
        };
        for step in [None, Some(Box::new(step))] {
            let without = step.is_none();
            let frame = FromCpc::Event(Event::Cpu {
                cpu: 0,
                report: Report::Ended(Ended::Stopped {
                    by: StoppedBy::Step,
                    psw: Some([0; 8]),
                    step,
                }),
            });
            let bytes = super::frame(&frame).unwrap();
            let text = String::from_utf8_lossy(&bytes[4..]);
            assert_eq!(text.contains("\"step\""), !without, "{text}");
            assert_eq!(decode_from_cpc(&bytes[4..]), FromCpcFrame::Known(frame));
        }
    }

    /// The counters of D249 read back, and a CPC that does not keep them
    /// leaves their members out: a reply of an earlier CPC is read as one
    /// with none.
    #[test]
    fn the_counters_or_none() {
        let status = |counted: bool| {
            let n = |v| counted.then_some(v);
            FromCpc::Reply(Reply {
                id: 12,
                kind: ReplyKind::Status {
                    cpus: vec![CpuStatus {
                        cpu: 0,
                        state: State::Operating,
                        psw: [0, 0, 0, 0, 0, 0, 0x08, 0x0C],
                        stopped_by: None,
                        rate: Rate::Process,
                        test: false,
                        pending: false,
                        instructions: n(1_000_000),
                        busy_ns: n(900_000_000),
                        step: None,
                    }],
                    steps: 1_000_000,
                    host_ns: n(1_000_000_000),
                    io_starts: n(5),
                    highest: counted.then_some(Highest {
                        instructions: Some(Peak {
                            count: 1_000_000,
                            interval_ns: 1_000_100_000,
                            at: 1_798_761_600,
                        }),
                        io_starts: None,
                    }),
                },
            })
        };
        let device = |starts| {
            FromCpc::Reply(Reply {
                id: 13,
                kind: ReplyKind::Devices(vec![DeviceState {
                    number: 0x00C,
                    device_type: "2540R".into(),
                    model: None,
                    control_units: vec![0x000],
                    paths: vec![0x00],
                    attached: true,
                    not_attached: None,
                    backend: None,
                    ready: Some(false),
                    lu: None,
                    session: None,
                    medium: None,
                    starts,
                    channel_set: None,
                }]),
            })
        };
        for (f, counted) in [
            (status(true), true),
            (status(false), false),
            (device(Some(5)), true),
            (device(None), false),
        ] {
            let bytes = frame(&f).unwrap();
            let json = String::from_utf8_lossy(&bytes[4..]).into_owned();
            for member in ["busy_ns", "host_ns", "io_starts", "starts", "highest"] {
                if !counted {
                    assert!(!json.contains(member), "{json}");
                }
            }
            assert_eq!(decode_from_cpc(&bytes[4..]), FromCpcFrame::Known(f));
        }
    }

    #[test]
    fn what_a_newer_ferrite_sends_is_told_from_what_is_no_frame() {
        let unknown = |s: &str| decode_from_cpc(s.as_bytes());
        assert!(matches!(
            unknown(r#"{"Event":{"Gauge":{"cpu":0}}}"#),
            FromCpcFrame::UnknownEvent(_)
        ));
        assert!(matches!(
            unknown(r#"{"Event":"Bell"}"#),
            FromCpcFrame::UnknownEvent(_)
        ));
        assert!(matches!(
            unknown(r#"{"Reply":{"id":4,"kind":{"Gauges":[]}}}"#),
            FromCpcFrame::UnreadableReply { id: 4, .. }
        ));
        assert!(matches!(
            unknown(r#"{"Refused":{"id":4}}"#),
            FromCpcFrame::UnreadableReply { id: 4, .. }
        ));
        for no in [
            "",
            "[]",
            "not json",
            r#"{"Reply":{"kind":{"Gauges":[]}}}"#,
            r#"{"Opened":{}}"#,
            r#"{"Bell":1}"#,
            r#"{"Event":"Alarm","Reply":1}"#,
        ] {
            assert!(matches!(unknown(no), FromCpcFrame::Malformed(_)), "{no}");
        }
        assert!(matches!(
            decode_to_cpc(br#"{"Order":{"id":9,"kind":{"Gauge":{}}}}"#),
            ToCpcFrame::UnreadableOrder { id: 9, .. }
        ));
        for no in ["", r#"{"Open":{}}"#, r#"{"Order":{"kind":"Status"}}"#, "7"] {
            assert!(
                matches!(decode_to_cpc(no.as_bytes()), ToCpcFrame::Malformed(_)),
                "{no}"
            );
        }
    }

    /// The frame reader and both decoders on random input, seeded, like
    /// HTTP's (D229 Q11): none may panic, and no frame's
    /// buffer may exceed the limit.
    #[test]
    fn random_input_neither_panics_nor_allocates_beyond_the_limit() {
        let mut seed: u64 = 0x2290_0000_0000_0001;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let samples: Vec<Vec<u8>> = [
            frame(&FromCpc::Opened { lost: 1 }).unwrap(),
            frame(&ToCpc::Order(Order::new(1, OrderKind::Status))).unwrap(),
            frame(&FromCpc::Event(Event::Console {
                device: 9,
                output: ConsoleOutput::Printed {
                    text: "HELLO".into(),
                    typed: false,
                },
            }))
            .unwrap(),
        ]
        .into();
        let limit = 256;
        for _ in 0..100_000 {
            let mut input = Vec::new();
            for _ in 0..(next() % 4) {
                let mut s = samples[(next() % 3) as usize].clone();
                for _ in 0..(next() % 4) {
                    let at = (next() as usize) % s.len();
                    s[at] = next() as u8;
                }
                let cut = (next() as usize) % (s.len() + 1);
                input.extend_from_slice(&s[..cut.max(s.len() / 2)]);
            }
            for _ in 0..(next() % 8) {
                input.push(next() as u8);
            }
            let mut r = &input[..];
            while let Ok(f) = read_frame(&mut r, limit) {
                assert!(f.len() <= limit && f.capacity() <= limit.max(64 << 10));
                let _ = decode_from_cpc(&f);
                let _ = decode_to_cpc(&f);
            }
        }
    }
}
