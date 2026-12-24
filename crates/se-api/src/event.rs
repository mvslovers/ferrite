//! The event stream's frames (`/events`, a WebSocket of JSON text
//! frames; D220 Q5).

use std::fmt;

use serde::de::{Error as _, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::check::{Check, FieldError, Pointer, check_members};
use crate::model::{
    CompareSpace, ConsoleLine, Cpc, Device, HardwareMessage, Job, Message, ReferenceKind,
};
use crate::problem::Problem;
use crate::wire::{CpuAddress, DeviceNumber, Extra, Hex};

wire_enum! {
    /// What a client subscribes to.
    pub enum Topic {
        /// The CPC's, its images' and CPUs' states.
        Status = "status",
        /// Each CPU's rate, once a second.
        Rate = "rate",
        /// FE messages.
        Messages = "messages",
        /// Hardware messages added and deleted.
        HardwareMessages = "hardware-messages",
        /// Jobs.
        Jobs = "jobs",
        /// The integrated console's lines and its read.
        Console = "console",
        /// Devices.
        Devices = "devices",
        /// Compare hits.
        Compare = "compare",
    }
}

wire_enum! {
    /// An event's type: which of its members it carries.
    pub enum EventType {
        /// `status`.
        Status = "status",
        /// `rates`.
        Rate = "rate",
        /// `message`.
        Message = "message",
        /// `hardware_message`.
        HardwareMessage = "hardware-message",
        /// `job`.
        Job = "job",
        /// `console`.
        Console = "console",
        /// `console_read`.
        ConsoleRead = "console-read",
        /// `device`.
        Device = "device",
        /// `compare_hit`.
        CompareHit = "compare-hit",
        /// `gap`: events lost; the client reads the state again.
        Gap = "gap",
    }
}

/// A frame a client sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ClientFrame {
    /// The first frame, and whenever the topics change.
    #[serde(rename = "subscribe")]
    Subscribe(EventSubscribe),
    /// A line at the integrated console, as `consoleInput`.
    #[serde(rename = "console-input")]
    ConsoleInput(ConsoleInputFrame),
}

impl Check for ClientFrame {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        match self {
            Self::Subscribe(frame) => frame.check_at(at, errors),
            Self::ConsoleInput(frame) => frame.check_at(at, errors),
        }
    }
}

/// The `subscribe` frame (`EventSubscribe`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EventSubscribe {
    /// The topics.
    pub topics: Vec<Topic>,
    /// The last sequence number the client saw: it gets what it missed,
    /// or a `gap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// The SE instance that `since` is of (draft.5): another gives a
    /// `gap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(EventSubscribe { topics => "topics", since => "since", instance => "instance" });

/// The `console-input` frame (`ConsoleInputFrame`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsoleInputFrame {
    /// The console.
    pub device: DeviceNumber,
    /// The line.
    pub text: String,
    /// Members this version does not know.
    #[serde(flatten)]
    pub extra: Extra,
}

check_members!(ConsoleInputFrame { device => "device", text => "text" });

/// A frame the SE sends: the answer to `subscribe`, a client frame
/// refused, or an event.
///
/// Untagged: [`Subscribed`] and [`ErrorFrame`] are known by their `type`
/// alone ([`SubscribedTag`], [`ErrorTag`]), and every other frame is an
/// [`Event`], whose type a client may not know yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerFrame {
    /// The answer to `subscribe`.
    Subscribed(Subscribed),
    /// A client frame the SE did not act on (draft.6).
    Error(ErrorFrame),
    /// An event.
    Event(Box<Event>),
}

/// The SE's answer to `subscribe` (draft.5): the topics now in effect,
/// and the sequence number of the last event, from which a client reads
/// the state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subscribed {
    /// `subscribed`.
    #[serde(rename = "type")]
    pub kind: SubscribedTag,
    /// The last event's sequence number; 0 before the first.
    pub sequence: u64,
    /// The SE's instance, as [`Version::instance`](crate::Version).
    pub instance: String,
    /// The topics now in effect.
    pub topics: Vec<Topic>,
}

/// A `type` member that has one value: the type is the frame's tag in an
/// untagged [`ServerFrame`], which reads a frame as this one only when its
/// `type` is that value.
macro_rules! frame_tag {
    ($(#[$doc:meta])* $tag:ident = $name:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $tag;

        impl $tag {
            /// The value.
            pub const NAME: &'static str = $name;
        }

        impl Serialize for $tag {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(Self::NAME)
            }
        }

        impl<'de> Deserialize<'de> for $tag {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Tag;

                impl Visitor<'_> for Tag {
                    type Value = $tag;

                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        write!(f, "\"{}\"", $tag::NAME)
                    }

                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<$tag, E> {
                        if v == $tag::NAME {
                            Ok($tag)
                        } else {
                            Err(E::custom(format!("not `{}`: `{v}`", $tag::NAME)))
                        }
                    }
                }

                d.deserialize_str(Tag).map_err(D::Error::custom)
            }
        }
    };
}

frame_tag! {
    /// The `type` of [`Subscribed`]: `subscribed`, and nothing else.
    SubscribedTag = "subscribed"
}

frame_tag! {
    /// The `type` of [`ErrorFrame`]: `error`, and nothing else.
    ErrorTag = "error"
}

/// A client frame the SE did not act on (`ErrorFrame`, draft.6): not a
/// JSON object, a `type`, member or value the SE does not know, or one it
/// refuses as the REST operation would. The stream stays open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorFrame {
    /// `error`.
    #[serde(rename = "type")]
    pub kind: ErrorTag,
    /// The refused frame's `type`, if it had one as a string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    /// Why, as the REST operation would answer: 422 `invalid` with its
    /// `errors`, 404 `not-found`, ...
    pub problem: Problem,
}

/// An event; `type` says which of its members it carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Its sequence number.
    pub sequence: u64,
    /// When.
    pub time: String,
    /// Its type.
    #[serde(rename = "type")]
    pub kind: EventType,
    /// The CPC.
    pub cpc: String,
    /// The image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// `status`: the CPC as it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Cpc>,
    /// `rate`: each CPU's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rates: Option<Vec<CpuRate>>,
    /// `rate`: the image's device starts a second (D249 Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_rate: Option<f64>,
    /// `message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    /// `hardware-message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_message: Option<HardwareMessageChange>,
    /// `job`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Job>,
    /// `console`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<ConsoleLine>,
    /// `console-read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_read: Option<ConsoleRead>,
    /// `device`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// `compare-hit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_hit: Option<CompareHit>,
    /// `gap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Gap>,
}

/// A CPU's rate.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuRate {
    /// The CPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// Millions of instructions a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mips: Option<f64>,
    /// Percent of the second the CPU executed, not waiting (D249 Q4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utilization: Option<f64>,
}

/// A hardware message added or deleted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HardwareMessageChange {
    /// Added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<HardwareMessage>,
    /// Deleted, by its number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<u64>,
}

/// A read at the integrated console begins or ends, or the count typed
/// ahead of the reads changed (draft.9).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConsoleRead {
    /// The console.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceNumber>,
    /// A read waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<bool>,
    /// The lines and CANCELs typed ahead of the reads (draft.9); absent
    /// when the CPC process does not tell it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_ahead: Option<u32>,
}

/// A stop by an address compare (D218, D242 Q8): one for each stop the
/// CPC process keeps; a trace compare's matches have none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompareHit {
    /// The compare, 1 to 8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<u8>,
    /// The CPU that made the reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuAddress>,
    /// The device whose channel made the reference, for an io compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceNumber>,
    /// The reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ReferenceKind>,
    /// The compare's space, in which `address` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<CompareSpace>,
    /// The address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<Hex>,
    /// The CPU's PSW at the reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psw: Option<Hex>,
    /// The CPU's PSW at the stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psw_at_stop: Option<Hex>,
    /// The CPUs the stop stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Vec<CpuAddress>>,
}

wire_enum! {
    /// Why a client cannot resume after `subscribed`.
    pub enum GapReason {
        /// The buffer no longer has the events it missed.
        Expired = "expired",
        /// Its `since` was another instance's.
        Instance = "instance",
    }
}

/// Where a client cannot resume: right after `subscribed`, with its
/// number; the client reads the state again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    /// Why.
    pub reason: GapReason,
    /// For `expired`: the first event missed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    /// For `expired`: the last event missed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::problem::ProblemType;

    #[test]
    fn client_frames() {
        let f: ClientFrame =
            toml::from_str("type = \"subscribe\"\ntopics = [\"status\", \"weather\"]\nx = 1\n")
                .unwrap();
        let at: Vec<_> = f
            .check()
            .unwrap_err()
            .into_iter()
            .map(|e| e.pointer.unwrap())
            .collect();
        assert_eq!(at, ["/x", "/topics/1"]);
        let f = ClientFrame::ConsoleInput(ConsoleInputFrame {
            device: DeviceNumber("009".into()),
            text: "d a".into(),
            extra: Extra::default(),
        });
        let s = toml::to_string(&f).unwrap();
        assert_eq!(toml::from_str::<ClientFrame>(&s).unwrap(), f);
        assert!(toml::from_str::<ClientFrame>("type = \"shout\"").is_err());
    }

    #[test]
    fn server_frames() {
        let f: ServerFrame = toml::from_str(
            "type = \"subscribed\"\nsequence = 0\ninstance = \"a1\"\ntopics = [\"status\"]\n",
        )
        .unwrap();
        assert!(matches!(
            f,
            ServerFrame::Subscribed(Subscribed { sequence: 0, .. })
        ));
        let f: ServerFrame = toml::from_str(
            "type = \"gap\"\nsequence = 9\ntime = \"t\"\ncpc = \"C\"\ngap = { reason = \"expired\", from = 1, to = 8 }\n",
        )
        .unwrap();
        let ServerFrame::Event(e) = f else {
            panic!("not an event")
        };
        assert_eq!(e.kind, EventType::Gap);
        let gap = e.gap.unwrap();
        assert_eq!(
            (gap.reason, gap.from, gap.to),
            (GapReason::Expired, Some(1), Some(8))
        );
        for (text, reason) in [
            ("instance", GapReason::Instance),
            ("eclipse", GapReason::Unknown("eclipse".into())),
        ] {
            let gap: Gap = toml::from_str(&format!("reason = \"{text}\"\n")).unwrap();
            assert_eq!((gap.reason, gap.from, gap.to), (reason, None, None));
        }
        assert!(toml::from_str::<Gap>("from = 1\nto = 8\n").is_err());
        let f: ServerFrame = toml::from_str(
            "type = \"error\"\nframe = \"subscribe\"\n\
             problem = { type = \"urn:ferrite:problem:invalid\", status = 422 }\n",
        )
        .unwrap();
        let ServerFrame::Error(e) = f else {
            panic!("not an error")
        };
        assert_eq!(e.frame.as_deref(), Some("subscribe"));
        assert_eq!(e.problem.problem_type(), Some(ProblemType::Invalid));
        let f = ServerFrame::Error(ErrorFrame {
            kind: ErrorTag,
            frame: None,
            problem: Problem::new(ProblemType::NotFound, 404),
        });
        let s = toml::to_string(&f).unwrap();
        assert_eq!(toml::from_str::<ServerFrame>(&s).unwrap(), f);
        assert!(toml::from_str::<ErrorFrame>("type = \"err\"\nproblem = {}\n").is_err());
        let f: ServerFrame = toml::from_str(
            "type = \"aurora\"\nsequence = 9\ntime = \"t\"\ncpc = \"C\"\nglow = 1\n",
        )
        .unwrap();
        let ServerFrame::Event(e) = f else {
            panic!("not an event")
        };
        assert_eq!(e.kind, EventType::Unknown("aurora".into()));
    }
}
