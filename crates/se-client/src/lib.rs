//! A client of one Support Element (D128 step 2): its requests, its
//! event stream and its TN3270 tunnels, over TCP to the SE's host and
//! port (D227 (3)), through Ferrite's own HTTP/1.1 and WebSocket
//! (`crates/http`, D227 (2)).
//!
//! The media libraries' files go through it streamed (D231, D241): a
//! download is read as it comes ([`Download`]), an upload's body is
//! read from the caller's reader as it goes, after the SE's
//! `100 Continue` ([`Client::upload`]), neither of them held in memory.
//!
//! Blocking, with threads of its own and no async runtime. A [`Client`]
//! is shared between threads: a request waits for its answer on the
//! thread that sent it.
//!
//! What a request's outcome is, is never guessed. A request that the
//! client could not send ([`Error::NotSent`]) did nothing. A request that
//! was sent and got no answer ([`Error::NoAnswer`]) may have been done: a
//! GET is sent again once by itself where a kept connection had been
//! closed under it, and nothing else is ever sent again by the client,
//! since an activate or a load twice is not harmless; a request other than
//! a GET carries `Ferrite-Request-Id`, which a job keeps, so that the
//! caller finds the job of a request whose answer was lost.

mod client;
mod error;
mod events;
mod media;
mod request;
mod socket;
mod stream;
pub mod transport;
mod tunnel;

use std::time::Duration;

use ferrite_http::head::Limits;
pub use ferrite_se_api::ApiToken;

pub use client::Client;
pub use error::Error;
pub use events::{Events, Item, Lost};
pub use media::Precondition;
pub use request::{Request, Response};
pub use stream::Download;
pub use transport::{Connect, Connection, Tcp};
pub use tunnel::{Tunnel, TunnelReader, TunnelWriter};

/// How a client talks to its SE.
#[derive(Clone, Debug)]
pub struct Options {
    /// The SE's token (D248): `Authorization: Bearer`, put on every
    /// request and every WebSocket handshake as it is sent, never kept in
    /// a [`Request`]; its `Debug` never shows it. `None` sends none, and
    /// the SE answers all but `GET /api/version` with 401
    /// `unauthenticated`.
    pub token: Option<ApiToken>,
    /// `Ferrite-Acting-User`, the user the client acts for, on
    /// every request; `None` sends none.
    pub acting_user: Option<String>,
    /// How long the next bytes of an answer may take, and a write: 30 s.
    /// The SE answers an order to a CPU within its 2 s and a long
    /// operation with a job at once (D220 A2), so a peer silent this long
    /// is taken as gone.
    pub read_timeout: Duration,
    /// How long an upload waits for the SE's `100 Continue` before it
    /// sends its body all the same (RFC 9110 section 10.1.1): 1 s. The
    /// SE answers once it has checked what needs no body, so that a
    /// refusal comes before the body is sent.
    pub continue_wait: Duration,
    /// The codec's limits: the SE API document's.
    pub limits: Limits,
    /// How long the event stream or a tunnel may be quiet before the
    /// client pings the SE: 20 s.
    pub ping_after: Duration,
    /// How long the event stream or a tunnel may be silent, a ping
    /// unanswered, before the client takes the SE as gone: the stream
    /// is opened again, a tunnel's read fails. Also how long a frame or
    /// a write may stall: 60 s, within the SE's own 75 s.
    pub dead_after: Duration,
    /// The first wait before a lost stream is opened again: 0.5 s,
    /// doubled after each failure.
    pub retry_first: Duration,
    /// The longest wait: 30 s.
    pub retry_max: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            token: None,
            acting_user: None,
            read_timeout: Duration::from_secs(30),
            continue_wait: Duration::from_secs(1),
            limits: Limits::DEFAULT,
            ping_after: Duration::from_secs(20),
            dead_after: Duration::from_secs(60),
            retry_first: Duration::from_millis(500),
            retry_max: Duration::from_secs(30),
        }
    }
}

/// A new request id for `Ferrite-Request-Id`: 32 hexadecimal digits of
/// 128 random bits.
pub fn new_request_id() -> String {
    ferrite_http::ws::random::<16>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_never_show_the_token() {
        let token = "ab".repeat(32);
        let options = Options {
            token: ApiToken::parse(&token),
            ..Options::default()
        };
        let shown = format!("{options:?}");
        assert!(shown.contains("token: Some(ApiToken(..))"), "{shown}");
        assert!(!shown.contains(&token));
    }

    #[test]
    fn request_ids_are_valid_and_differ() {
        let a = new_request_id();
        assert!(ferrite_se_api::is_request_id(&a), "{a}");
        assert_eq!(a.len(), 32);
        assert_ne!(a, new_request_id());
    }
}
