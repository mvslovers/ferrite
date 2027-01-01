//! HTTP/1.1 and WebSocket, both ends (D227; D128 step 2, D220 Q13): the
//! SE's server, `se-client` and `se-fake` read and write through this one
//! codec, so that their strictness cannot drift.
//!
//! Blocking, on the standard library's streams, with threads; no async
//! runtime, and two dependencies: getrandom, for the WebSocket's masks and
//! keys ([`ws::random`]), and rustix, for the poll of [`endable`]. A connection is a reader and a writer apart (a
//! `TcpStream` and its clone), and the codec owns neither: the transport
//! ends a blocked reader from another thread (`shutdown`; [`endable`] where
//! the other end may hang), and sets the read timeouts. Both ends set `TCP_NODELAY`: a request's head and its
//! body are often two writes, and Nagle's algorithm with the peer's
//! delayed acknowledgement holds the second for up to 40 ms on Linux and
//! 200 ms on Windows.
//!
//! SHA-1 and base64 are here for the WebSocket handshake alone.

pub mod base64;
pub mod body;
pub mod duplex;
pub mod endable;
pub mod head;
pub mod host;
pub mod sha1;
pub mod ws;
