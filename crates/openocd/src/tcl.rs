//! Client for the Tcl-RPC interface of OpenOCD.
//!
//! OpenOCD listens for Tcl-RPC connections on TCP port 6666 by default. A request is a
//! Tcl command and the terminator, the byte `0x1a`. The reply is the result text and the
//! terminator.
//!
//! This module does not open connections and does not start tasks. The caller supplies a
//! connected stream that implements [`AsyncRead`](futures_lite::io::AsyncRead) and
//! [`AsyncWrite`](futures_lite::io::AsyncWrite). Thus the module works with each executor.
//! The features `async-net` and `tokio` add functions that open the connections. See
//! [Connections and timeouts](#connections-and-timeouts).
//!
//! The module has these parts:
//!
//! - [`TclClient`]: a command connection. [`TclClient::execute`] runs a command and
//!   reports a failed command as [`Error::Command`]. [`TclClient::execute_raw`] sends a
//!   raw command.
//! - [`Notifications`]: a notification connection.
//! - [`parse_list`] and [`parse_dict`]: parsers for replies that are a Tcl list or a Tcl
//!   dict.
//!
//! Other modules are built on this one. [`client`](crate::client) has typed commands on a
//! [`TclClient`]. [`control`](crate::control) has target control for hardware tests. The
//! module `process` (feature `process`) starts an OpenOCD session and opens the
//! connections to it.
//!
//! # Two connections
//!
//! OpenOCD has a notification switch for each connection. The switch has no effect on
//! other connections, and more than one connection can have it on. Use one connection for
//! commands ([`TclClient`]) and a second connection for notifications ([`Notifications`]).
//! Then each frame on the command connection is a reply. Do not send commands on the
//! notification connection, and do not enable notifications on the command connection.
//!
//! ```mermaid
//! flowchart LR
//!     A[TclClient] -- "command + 0x1a" --> O[OpenOCD]
//!     O -- "reply + 0x1a" --> A
//!     O -- "notification + 0x1a" --> N[Notifications]
//! ```
//!
//! # Dropped requests and poisoning
//!
//! The protocol has no request identifiers, but OpenOCD replies in request order. The
//! client counts the requests that it wrote and whose reply it did not read. If the caller
//! drops a request after the client wrote it, its reply becomes an orphan reply. The
//! client discards the orphan reply before it reads the reply of the next request. Thus a
//! timeout around a request is safe. OpenOCD still runs the dropped command, and the next
//! request waits until that command is complete.
//!
//! The client becomes poisoned when the position in the stream is unknown:
//!
//! - the caller drops a request during the write;
//! - the stream reports an I/O error;
//! - the stream ends;
//! - a reply is longer than the frame limit.
//!
//! A poisoned client refuses all requests with [`Error::Poisoned`]. Open a new connection
//! then. [`TclClient::is_poisoned`] tells if a client is poisoned. A command error does
//! not poison the client.
//!
//! [`Notifications::next`] is cancel-safe. A dropped call loses no bytes.
//!
//! # Limits
//!
//! - A request, its terminator included, must be shorter than [`MAX_REQUEST`] (4 MiB).
//!   OpenOCD drops a request of this length or more and sends an error text without a
//!   terminator. Thus the client refuses such a request with [`Error::RequestTooLarge`]
//!   and sends nothing.
//! - The client refuses a command that contains the byte `0x1a` or `0x00` with
//!   [`Error::InvalidCommand`] and sends nothing.
//! - A reply or a notification must not be longer than [`DEFAULT_MAX_FRAME`] (16 MiB). A
//!   longer frame gives [`Error::FrameTooLarge`]. [`TclClient::with_max_frame`] sets a
//!   different limit for replies.
//!
//! # Connections and timeouts
//!
//! Two optional features supply TCP connections and a timeout, so that a program does not
//! have to write them. Each module has `connect` for a command connection, `subscribe`
//! and `subscribe_trace` for a notification connection, and `timeout`. `timeout` limits
//! the time of each operation that can fail with [`Error`]. The connections have
//! `TCP_NODELAY` set.
//!
//! - `async-net`: the module `tcl::async_net` works with each executor, the tokio runtime
//!   included.
//! - `tokio`: the module `tcl::tokio` uses the tokio runtime.
//!
//! `timeout` returns [`Error::Timeout`] when the time is over. Then OpenOCD can still run
//! the command. See [Dropped requests and poisoning](#dropped-requests-and-poisoning).
//!
//! # Security
//!
//! Tcl-RPC has no authentication and no encryption. Each program that can connect to the
//! Tcl port controls the OpenOCD instance and, through it, the target: it can halt the
//! target, write memory and erase the flash. OpenOCD 0.12.0 listens on `127.0.0.1` only, unless a config script or the command
//! `bindto` changes the address. Do not make the Tcl port reachable from other computers.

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
