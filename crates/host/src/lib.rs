//! Host interfaces of Ferrite: the TN3270 server, the links of channel-to-channel
//! adapters, X'75''s sockets, the terminals of 2703 start/stop lines and the other ends
//! of its BSC lines (also NJE over TCP), on threads of the standard library. TN3270
//! sessions reach the machine through a channel of [`server::Event`]s; the
//! machine answers with outbound records on a channel per session.

pub mod bsc;
pub mod client;
pub mod connect;
pub mod ctca;
pub mod ctce;
pub mod ctct;
#[cfg(test)]
mod free_port;
pub mod ibm2741;
pub mod linecon;
pub mod listen;
pub mod menu;
pub mod nat;
pub mod outbound;
pub mod outbox;
pub mod room;
pub mod seldom;
pub mod server;
pub mod tcpip;
pub mod tcpnje;
pub mod teletype;
pub use ferrite_tn3270::telnet;
pub mod tn3270;
pub mod waiting;
