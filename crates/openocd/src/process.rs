//! Start, supervision and stop of an OpenOCD process.
//!
//! This module is available with the feature `process`. It starts OpenOCD, waits until
//! the session is ready, reads the log, opens connections to the Tcl port and makes sure
//! that no OpenOCD process stays behind. It uses the crates `async-process`, `async-io`
//! and `async-net`, which bring their own threads. Thus it works in each executor, the
//! tokio runtime included.
//!
//! ```no_run
//! # futures_lite::future::block_on(async {
//! use openocd::process::OpenOcd;
//!
//! let session = OpenOcd::builder()
//!     .config("interface/stlink.cfg")
//!     .config("target/stm32f3x.cfg")
//!     .spawn()
//!     .await?;
//!
//! let mut client = session.tcl().await?;
//! let mut events = session.notifications().await?;
//! let version = client.execute("version").await?;
//!
//! let status = session.shutdown().await?;
//! # Ok::<(), openocd::process::Error>(())
//! # });
//! ```
//!
//! # Lifecycle
//!
//! ```mermaid
//! stateDiagram-v2
//!     [*] --> Starting: spawn
//!     Starting --> Ready: Tcl port in the log and a reply on it
//!     Starting --> Failed: process ends or time limit
//!     Ready --> Stopping: shutdown
//!     Ready --> Exited: process ends by itself
//!     Ready --> Killed: drop
//!     Stopping --> Exited: command shutdown
//!     Stopping --> Exited: SIGTERM (Unix)
//!     Stopping --> Killed: kill
//!     Failed --> [*]
//!     Exited --> [*]
//!     Killed --> [*]
//! ```
//!
//! # Ports
//!
//! The session starts OpenOCD with `tcl_port 0`. The operating system then selects a
//! free port, and OpenOCD writes it to its log: `Listening on port N for tcl
//! connections`. The session reads the port from that line. Thus two sessions never
//! want the same port, and no port is probed first. The GDB port and the Telnet port
//! are off unless the [`Builder`] turns them on. See [`Port`].
//!
//! # Ready
//!
//! OpenOCD opens the Tcl port before it initialises the adapter, and it replies to
//! commands only after that. A start that fails at the adapter thus has an open port
//! for a short time. For this reason a connection alone does not make a session ready:
//! the session is ready when OpenOCD replied to an empty command. The reply shows that
//! all config scripts and `init` are complete.
//!
//! If the process ends first, or the time limit is over, [`Builder::spawn`] returns an
//! error with the exit status and the last log lines.
//!
//! # Log
//!
//! OpenOCD writes its log to the standard error. One thread for each session reads both
//! output pipes until they close. The thread does this work for each line:
//!
//! - it keeps the line in a tail of at most [`TAIL_LINES`] lines and [`TAIL_BYTES`]
//!   bytes, for [`Session::log_tail`] and for errors;
//! - it puts the line into a queue of at most [`QUEUE_LINES`] lines for [`LogLines`]. A
//!   full queue loses its oldest line;
//! - it looks for the version and for the ports.
//!
//! A thread was selected, and not a future that the caller must poll, because a full
//! pipe stops OpenOCD. The thread reads when the caller does other work, when the
//! caller is blocked, and when no executor runs at all. Both pipes are read in one
//! thread, because `async-process` gives pipes that do not block. The thread is never
//! joined: it ends when the last process that holds a pipe is gone.
//!
//! Lines are text. Bytes that are not valid UTF-8 become `U+FFFD`. A line of more than
//! [`MAX_LINE_BYTES`] bytes arrives in pieces.
//!
//! # No process stays behind
//!
//! A [`Session`] that is dropped kills OpenOCD and each process that OpenOCD started.
//! [`Session::shutdown`] does the same after a clean stop, for descendants that are
//! still there. The workspace forbids `unsafe`, so safe crates do the work:
//!
//! - **Unix:** the standard library starts OpenOCD as the leader of a new process group
//!   (`CommandExt::process_group`). The crate `rustix` sends `SIGTERM` or `SIGKILL` to
//!   the group. `rustix` is a dependency of `async-process` already.
//! - **Windows:** the crate `win32job` puts OpenOCD into a Job Object with the limit
//!   "kill on job close". The session owns the only handle to the job.
//!
//! The crate `process-wrap` was the alternative. It was not selected for three reasons.
//! Its release 11 needs Rust 1.88, which is newer than this crate permits. Release 8,
//! the last one that fits, adds the crates `nix` and `indexmap`. Its asynchronous
//! interface needs the tokio runtime.
//!
//! These limits remain:
//!
//! - On Unix, nothing kills OpenOCD when the program that owns the session is killed or
//!   aborts, because no destructor runs then. On Windows the operating system closes
//!   the job and kills OpenOCD in that case too.
//! - On Unix, OpenOCD is not in the process group of the terminal. `Ctrl-C` in the
//!   terminal does not reach it. The program must drop the session or call
//!   [`Session::shutdown`].
//! - On Unix, the group is killed once more after OpenOCD ended, to remove
//!   descendants. For an instant the group identifier is not reserved then. The
//!   signal can reach a foreign group only if the operating system gave the identifier
//!   to a new group leader in that instant.
//! - On Windows, OpenOCD joins the job after its start. A process that OpenOCD starts
//!   in the first instant is not in the job. OpenOCD starts no processes by itself.
//! - On Windows, [`Session::shutdown`] has no terminate step.

mod binary;
mod builder;
mod child;
mod error;
mod log;
mod ports;
mod session;
mod version;

pub use binary::OpenOcd;
pub use builder::{Builder, DebugLevel};
pub use error::Error;
pub use log::{LogLine, LogLines, LogStream, MAX_LINE_BYTES, QUEUE_LINES, TAIL_BYTES, TAIL_LINES};
pub use ports::{Port, Service};
pub use session::Session;
pub use version::{Version, VersionNumber};
