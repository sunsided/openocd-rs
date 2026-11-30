//! `ocdctl dap`: a debug adapter that drives GDB through GDB/MI.
//!
//! A DAP client, for example an editor, starts `ocdctl dap` and speaks the Debug Adapter
//! Protocol (DAP) on its standard input and output. The debug adapter starts GDB, connects
//! it to the GDB port of an OpenOCD instance and translates the DAP requests into GDB/MI
//! commands. GDB does the source-level work. The decision record
//! `docs/adr/0001-dap-adapter.md` gives the reasons.
//!
//! - [`protocol`] has the framing and the message types of DAP.
//! - [`base64`] encodes and decodes the memory contents of DAP.
//! - [`mi`] parses the output of GDB/MI.
//! - [`gdb`] starts GDB and reads its output.
//! - [`config`] reads the arguments of `launch` and `attach`.
//! - [`debug_adapter`] answers the DAP requests and keeps the state.
//!
//! ```mermaid
//! flowchart LR
//!     client[DAP client] -- stdin --> input[dap-input thread]
//!     input -- Input --> main[main thread: DebugAdapter]
//!     gdbout[gdb-output thread] -- Input --> main
//!     main -- stdout --> client
//!     main -- GDB/MI commands --> gdb[GDB]
//!     gdb -- GDB/MI output --> gdbout
//!     gdb -- GDB remote protocol --> openocd[OpenOCD]
//!     main -- Tcl-RPC --> openocd
//!     openocd -- RTT TCP stream --> rtt[rtt threads]
//!     rtt -- Input --> main
//!     openocd -- trace notifications --> swo[swo thread]
//!     swo -- Input --> main
//! ```
//!
//! Two threads read the blocking pipes: the standard input of `ocdctl` and the standard
//! output of GDB. They send each message to one queue. The main thread takes the messages
//! in sequence, so that one DAP request is complete before the next one starts. With
//! RTT, one thread for each channel reads the RTT server of OpenOCD and sends the text to
//! the same queue. With SWO, one thread reads the trace notifications of OpenOCD, decodes
//! the ITM packets and sends the text to the same queue.
//!
//! # Output
//!
//! The standard output has only DAP messages. The log of a session (with `-v`), the GDB
//! log stream and the messages that the debug adapter cannot read go to the standard
//! error.
//!
//! # End
//!
//! The debug adapter ends after `disconnect`, at the end of its standard input and after a
//! signal. In each case it detaches GDB, stops GDB and stops the session that it started.
//! A second signal kills them.

pub mod base64;
pub mod config;
pub mod debug_adapter;
pub mod gdb;
pub mod mi;
pub mod protocol;

use std::path::PathBuf;

use clap::Args;

use crate::cli::Options;
use crate::failure::Failure;
use crate::interrupt::Interrupt;

use self::debug_adapter::DebugAdapter;

/// The number of messages that the queue of the main thread holds.
const QUEUE_SIZE: usize = 64;

/// The arguments of `dap`.
#[derive(Debug, Args)]
pub struct DapArgs {
    /// The GDB program to start
    ///
    /// The default is the first of gdb-multiarch, arm-none-eabi-gdb and gdb on PATH. GDB
    /// must be version 9 or later.
    #[arg(long, value_name = "PATH")]
    pub gdb: Option<PathBuf>,
}

/// One message for the main thread.
#[derive(Debug)]
pub enum Input {
    /// A DAP request from the DAP client.
    Request(protocol::Request),

    /// A DAP message that the debug adapter cannot use, as a text for the log.
    Unreadable(String),

    /// The standard input ended.
    ClientEnd,

    /// One record of GDB/MI output.
    Gdb(mi::Record),

    /// A line of GDB output that is not GDB/MI.
    GdbText(String),

    /// The output of GDB ended: GDB ended.
    GdbEnd,

    /// Text for a DAP `output` event, for example RTT data.
    Output {
        /// The category of the event, for example `stdout`.
        category: String,
        /// The text.
        text: String,
    },
}

/// Runs the debug adapter until `disconnect`, the end of the input or a signal. Then it
/// stops GDB and the session.
///
/// # Errors
///
/// A [`Failure`] when the threads do not start, when the standard output fails, or when
/// a signal arrives. Else the failure of the stop.
pub async fn serve(options: &Options, arguments: &DapArgs) -> Result<(), Failure> {
    let mut interrupt = Interrupt::install()?;
    let (queue, inputs) = async_channel::bounded(QUEUE_SIZE);
    protocol::spawn_reader(queue.clone())?;

    let mut adapter = DebugAdapter::new(options, arguments.gdb.as_deref(), queue, inputs);
    let result = interrupt.guard(Box::pin(adapter.run())).await;

    // A second signal drops this future, and the dropped values kill GDB and OpenOCD.
    let closed = interrupt.guard(Box::pin(adapter.close())).await;

    result.and(closed)
}
