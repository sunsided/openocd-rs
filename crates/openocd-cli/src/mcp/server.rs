//! The protocol side: the `rmcp` server on the standard input and output.
//!
//! `rmcp` needs tokio, and its handler must be `Send` and `Sync`. The OpenOCD instance is
//! neither, and the rest of the tool uses `async-io`. Thus `rmcp` runs in a thread of its
//! own, on a tokio runtime with one thread. Its handler does not run a tool. It sends a
//! [`Job`] through a queue to the thread of the instance, and waits for the outcome.
//!
//! ```mermaid
//! flowchart LR
//!     client[MCP client] -- stdin/stdout --> rmcp[rmcp thread]
//!     rmcp -- Job --> main[main thread: tools::call]
//!     main -- outcome --> rmcp
//!     main -- Tcl-RPC --> openocd[OpenOCD]
//! ```
//!
//! When the input ends, `rmcp` stops, the thread drops the queue and the main thread
//! stops its loop.

use std::future::{self, Future};
use std::io::{self, Write};
use std::thread;

use async_channel::Sender;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool as RmcpTool,
};
use rmcp::service::{MaybeSendFuture, RequestContext};
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Map, Value};

use super::scope::Scopes;
use super::tools::{self, Tool};
use crate::failure::Failure;

/// The number of log lines of a session in the result of a failed tool.
pub const LOG_LINES: usize = 20;

/// One tool call for the thread of the OpenOCD instance.
#[derive(Debug)]
pub struct Job {
    /// The tool. Its scope is on.
    pub tool: &'static Tool,

    /// The `arguments` object of the call, not yet checked.
    pub arguments: Map<String, Value>,

    /// Gets the result object, or the text of the tool error.
    pub reply: Sender<Result<Value, String>>,
}

/// The `rmcp` handler: the tool list and the hand-off of each call.
#[derive(Debug, Clone)]
pub struct Handler {
    /// The scopes that are on.
    scopes: Scopes,

    /// The queue to the thread of the OpenOCD instance.
    jobs: Sender<Job>,
}

impl Handler {
    /// Makes the handler for the scopes `scopes` and the queue `jobs`.
    #[must_use]
    pub const fn new(scopes: Scopes, jobs: Sender<Job>) -> Self {
        Self { scopes, jobs }
    }

    /// Returns the instructions for the client: the scopes that are on.
    fn instructions(&self) -> String {
        format!(
            "Tools to control OpenOCD, an on-chip debugger for microcontrollers. \
             The scopes that are on: {}. A tool of another scope does not exist for this \
             server. The user enables a scope with `ocdctl mcp --allow <SCOPE>`.",
            self.scopes.names().join(", ")
        )
    }

    /// Sends `job` to the thread of the instance and waits for the outcome.
    ///
    /// # Errors
    ///
    /// An internal [`ErrorData`] when the thread of the instance does not run anymore.
    async fn hand_off(
        &self,
        tool: &'static Tool,
        arguments: Map<String, Value>,
    ) -> Result<CallToolResult, ErrorData> {
        let stopped = || ErrorData::internal_error("the server is at its end", None);
        let (reply, outcome) = async_channel::bounded(1);
        let job = Job {
            tool,
            arguments,
            reply,
        };

        self.jobs.send(job).await.map_err(|_| stopped())?;

        Ok(match outcome.recv().await.map_err(|_| stopped())? {
            Ok(value) => CallToolResult::structured(value),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        })
    }
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("ocdctl", env!("CARGO_PKG_VERSION")))
            .with_instructions(self.instructions())
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        let tools = tools::listed(&self.scopes)
            .map(rmcp_tool)
            .collect::<Result<Vec<_>, _>>();

        future::ready(tools.map(ListToolsResult::with_all_items))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.as_ref();
        let tool = tools::find(name, &self.scopes)
            .ok_or_else(|| ErrorData::invalid_params(format!("Unknown tool: {name}"), None))?;

        let result = self
            .hand_off(tool, request.arguments.unwrap_or_default())
            .await?;

        Ok(result.into())
    }
}

/// Converts the definition of `tool` into the tool type of `rmcp`.
///
/// # Errors
///
/// An internal [`ErrorData`] when `rmcp` does not accept the definition. The tests show
/// that it accepts each tool.
fn rmcp_tool(tool: &Tool) -> Result<RmcpTool, ErrorData> {
    serde_json::from_value(tool.definition())
        .map_err(|source| ErrorData::internal_error(source.to_string(), None))
}

/// Returns the text of the tool error for `failure`: its kind, its message and the
/// lines of `log`.
///
/// `log` has the last lines of the OpenOCD log of a session. It is empty for an attached
/// instance.
#[must_use]
pub fn tool_error(failure: &Failure, log: &[String]) -> String {
    let mut text = format!("{}: {}", failure.kind.name(), failure.message);

    if !log.is_empty() {
        text.push_str("\n\nThe last lines of the OpenOCD log:\n");
        text.push_str(&log.join("\n"));
    }

    text
}

/// Starts the thread that runs `handler` on the standard input and output.
///
/// The thread ends when the input ends. Then it drops `handler` and with it the queue.
///
/// # Errors
///
/// A [`Failure`] when the operating system cannot start the thread.
pub fn spawn(handler: Handler) -> Result<(), Failure> {
    thread::Builder::new()
        .name("mcp".to_owned())
        .spawn(move || run(handler))?;

    Ok(())
}

/// Runs `handler` on the standard input and output until the input ends.
fn run(handler: Handler) {
    let runtime = match tokio::runtime::Builder::new_current_thread().build() {
        Ok(runtime) => runtime,
        Err(source) => return report(&format!("cannot start the runtime: {source}")),
    };

    runtime.block_on(async {
        match handler.serve(rmcp::transport::stdio()).await {
            Ok(service) => {
                if let Err(source) = service.waiting().await {
                    report(&format!("the MCP server failed: {source}"));
                }
            }
            Err(source) => report(&format!("the MCP session did not start: {source}")),
        }
    });
}

/// Writes `text` to the standard error. The standard output belongs to the protocol.
fn report(text: &str) {
    // Nothing can report a failure of the standard error.
    drop(writeln!(io::stderr(), "error: {text}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::Kind;
    use crate::mcp::tools::catalogue::TOOLS;

    /// `rmcp` accepts the definition of each tool.
    #[test]
    fn rmcp_accepts_each_tool() {
        for tool in TOOLS {
            let converted = rmcp_tool(tool).unwrap();

            assert_eq!(converted.name, tool.name);
            assert!(converted.description.is_some(), "{}", tool.name);
        }
    }

    /// A tool error has the kind and the message of the failure, then the log lines.
    #[test]
    fn failures_are_tool_errors() {
        let failure = Failure::new(Kind::Command, "invalid command name \"x\"");

        assert_eq!(
            tool_error(&failure, &[]),
            "command: invalid command name \"x\""
        );
        assert!(
            tool_error(&failure, &["Error: no device found".to_owned()])
                .ends_with("OpenOCD log:\nError: no device found"),
            "the log is absent"
        );
    }
}
