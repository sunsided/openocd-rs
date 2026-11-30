//! `ocdctl mcp`: a Model Context Protocol (MCP) server on the standard input and output.
//!
//! The server gives an AI agent the tools of `ocdctl` for one OpenOCD instance. It gets
//! the instance as each other command does: it attaches with `--attach`, or it starts a
//! session with `-f`, `-c` and `-s`. The instance stays for the life of the server. Each
//! tool call opens its own Tcl-RPC connection, and the server runs one call at a time.
//!
//! - [`scope`] has the scopes. Only `inspect` is on by default.
//! - [`params`] has the input schemas and the checks of the arguments.
//! - [`tools`] has the tools and their calls.
//! - [`server`] runs the SDK `rmcp` on the standard input and output.
//!
//! # The SDK
//!
//! The server uses `rmcp` 3.12, the official Rust SDK
//! (<https://github.com/modelcontextprotocol/rust-sdk>), without its default features:
//! only `server` and `transport-io`. It speaks the revisions 2024-11-05 to 2025-11-25 of
//! the specification (<https://modelcontextprotocol.io/specification/2025-11-25>) with the
//! `initialize` handshake, and 2026-07-28. The server has tools only: no resources,
//! prompts, logging or tasks. The tool list does not change while the server runs.
//!
//! The choice, as checked in November 2026:
//!
//! - `rmcp` 3.12 declares Rust 1.88. Releases from 0.12 to 2.2 also need Rust 1.88:
//!   0.12 to 0.14 through `darling` 0.23, the later ones through let chains. 0.11.0 is the
//!   newest release for Rust 1.85, but `cargo deny` refuses it: RUSTSEC-2026-0189 and
//!   RUSTSEC-2026-0462 have their fix in 1.4, and it always pulls in the unmaintained
//!   `chrono` (RUSTSEC-2026-0543). 3.12 without its default features has no `chrono`,
//!   and `cargo deny --all-features check` passes. The licence is Apache-2.0.
//! - `rmcp` needs tokio. tokio is part of the feature `mcp` only. The library `openocd`
//!   and the default build of the tool do not have it.
//! - The handler of `rmcp` must be `Send` and `Sync`. [`Instance`] is not. Thus `rmcp`
//!   runs in a thread of its own, see [`server`].
//!
//! # Output
//!
//! The standard output has only protocol messages. The log of a session goes to the
//! standard error, with `-v`. A failure to get the OpenOCD instance, for example an
//! OpenOCD that does not start, goes to the standard error and ends the server with the
//! exit code of the command line.
//!
//! # End
//!
//! The server ends at the end of its standard input, with the exit code 0. A signal ends
//! it with the exit code 130. In both cases, the server stops its session in a clean way.
//!
//! # Security
//!
//! Tcl-RPC has no authentication and no encryption. Each process that can connect to the
//! Tcl port controls the debugger, flash erase included, and the MCP server inherits
//! this. The server has no network listener. Keep the Tcl port on localhost.

pub mod params;
pub mod scope;
pub mod server;
pub mod tools;

use async_channel::Receiver;
use clap::Args;

use crate::cli::{Options, Plan};
use crate::failure::Failure;
use crate::instance::{Instance, Setup};
use crate::interrupt::Interrupt;

use self::scope::{Scope, Scopes};
use self::server::{Handler, Job, LOG_LINES};
use self::tools::Context;

/// The arguments of `mcp`.
#[derive(Debug, Args)]
pub struct McpArgs {
    /// Enable the tools of a scope in addition to `inspect` (can be used more than once)
    ///
    /// The server does not list the tools of a scope that is off, and refuses a call to
    /// them. `raw-command` can run each Tcl command, thus it includes all other scopes.
    #[arg(long = "allow", value_name = "SCOPE", value_enum)]
    pub allow: Vec<Scope>,
}

/// Starts the server, gets the OpenOCD instance, runs the tool calls until the input
/// ends and stops the session.
///
/// The session is stopped also after a signal.
///
/// # Errors
///
/// A [`Failure`] when OpenOCD does not start or when a signal arrives. When the server
/// ends at the end of its input, the failure of the stop.
pub async fn serve(
    plan: &Plan,
    setup: &Setup<'_>,
    options: &Options,
    arguments: &McpArgs,
) -> Result<(), Failure> {
    let mut interrupt = Interrupt::install()?;
    let (sender, jobs) = async_channel::bounded(1);
    server::spawn(Handler::new(Scopes::new(&arguments.allow), sender))?;

    let instance = interrupt.guard(Instance::open(plan, setup)).await?;
    let mut log = instance.log(options.verbose);
    let context = Context {
        instance: &instance,
        options,
    };
    let result = interrupt
        .guard(log.during(Box::pin(work(context, &jobs))))
        .await;

    // A second signal drops this future, and the dropped session kills OpenOCD.
    let closed = interrupt.guard(Box::pin(instance.close())).await;
    log.finish().await;

    result.and(closed)
}

/// Runs each job of `jobs`, one at a time, until the server thread drops the queue.
///
/// # Errors
///
/// None. The signature fits [`Interrupt::guard`].
async fn work(context: Context<'_>, jobs: &Receiver<Job>) -> Result<(), Failure> {
    while let Ok(job) = jobs.recv().await {
        let outcome = tools::call(job.tool, &job.arguments, context)
            .await
            .map_err(|failure| server::tool_error(&failure, &context.instance.log_tail(LOG_LINES)));

        // The client can cancel the call. The outcome is then of no use.
        drop(job.reply.send(outcome).await);
    }

    Ok(())
}
