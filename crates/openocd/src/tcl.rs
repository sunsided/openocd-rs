//! Client for the Tcl-RPC interface of OpenOCD.
//!
//! OpenOCD listens for Tcl-RPC connections on TCP port 6666 by default. A request is a
//! Tcl command and the byte `0x1a`. The reply is the result text and the byte `0x1a`.
//!
//! This module does not open connections and does not start tasks. The caller supplies a
//! connected stream that implements [`AsyncRead`](futures_lite::io::AsyncRead) and
//! [`AsyncWrite`](futures_lite::io::AsyncWrite). Thus the module works with each executor.
//!
//! # Two connections
//!
//! OpenOCD has a notification switch for each connection. The switch has no effect on
//! other connections, and more than one connection can have it on. Use one connection for
//! commands ([`TclClient`]) and a second connection for notifications ([`Notifications`]).
//! Then each frame on the command connection is a reply.
//!
//! ```mermaid
//! flowchart LR
//!     A[TclClient] -- "command + 0x1a" --> O[OpenOCD]
//!     O -- "reply + 0x1a" --> A
//!     O -- "notification + 0x1a" --> N[Notifications]
//! ```
//!
//! # Timeouts and poisoning
//!
//! The protocol has no request identifiers, but OpenOCD replies in request order. If the
//! caller drops a request after the client wrote it, [`TclClient`] discards the orphan
//! reply before it reads the subsequent reply. Thus a timeout around a request is safe.
//!
//! If the position in the stream becomes unknown, for example when the caller drops a
//! request during the write, the client refuses all subsequent requests with
//! [`Error::Poisoned`]. Open a new connection then.
//!
//! # Connections and timeouts
//!
//! Two optional features supply TCP connections and a timeout, so that a program does not
//! have to write them:
//!
//! - `async-net`: the module `tcl::async_net` works with each executor.
//! - `tokio`: the module `tcl::tokio` uses the tokio runtime.
//!
//! # Security
//!
//! Tcl-RPC has no authentication and no encryption. Keep the port on localhost.

#[cfg(feature = "async-net")]
pub mod async_net;
mod client;
mod error;
mod frame;
mod list;
mod notification;
#[cfg(test)]
mod props;
#[cfg(test)]
pub(crate) mod script;
#[cfg(all(test, any(feature = "async-net", feature = "tokio")))]
mod test_server;
#[cfg(feature = "tokio")]
pub mod tokio;
mod wrap;

pub use client::TclClient;
pub use error::Error;
pub use frame::{DEFAULT_MAX_FRAME, MAX_REQUEST};
pub use list::{ListError, parse_dict, parse_list};
pub use notification::{Notification, Notifications};
