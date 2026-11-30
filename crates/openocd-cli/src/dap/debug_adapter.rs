//! The state of the debug adapter and its loop over the messages of the queue.
//!
//! The loop takes one [`Input`] at a time. A DAP request runs to its end before the next
//! one starts. A request that waits for GDB keeps the DAP requests that arrive in that
//! time and answers them later, in their sequence. GDB records that arrive in that time
//! are handled at once, so that events keep their sequence.
//!
//! - [`start`] has the requests that start and configure the debug run.
//! - [`run_control`] has the run-control requests and the events of the execution
//!   records.
//! - [`stop`] has `disconnect` and the end of GDB and of the session.
//! - [`memory`] has `readMemory`, `writeMemory` and `disassemble`.
//! - [`breakpoints`] has the requests that set breakpoints.
//! - [`variables`] has `scopes`, `variables`, `setVariable` and `evaluate`.
//! - [`rtt`] sends the data of RTT channels as `output` events.
//! - [`swo`] sends the writes to ITM stimulus ports, through SWO, as `output` events.

mod breakpoints;
mod memory;
mod rtt;
mod run_control;
mod start;
mod stop;
mod swo;
mod variables;

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use serde_json::{Value, json};

use super::Input;
use super::gdb::Gdb;
use super::mi::{Record, ResultClass, StreamKind, Tuple};
use super::protocol::{self, Outgoing, Request, Response};
use crate::cli::Options;
use crate::commands;
use crate::failure::{Failure, Kind};
use crate::instance::{Instance, LogForward, limited};

/// What the loop does after a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// Take the next message.
    Next,
    /// End the loop: the DAP client sent `disconnect`.
    End,
}

/// The connection of GDB to the target and the execution state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Link {
    /// GDB is not connected to a GDB port.
    #[default]
    Disconnected,
    /// GDB is connected, and the target is halted.
    Halted,
    /// GDB is connected, and the target runs: GDB sent `^running` or `*running` after
    /// the last `*stopped`.
    Running,
}

/// What the debug adapter knows about the target behind GDB.
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one independent fact about the target"
)]
struct Target {
    /// The connection and the execution state.
    link: Link,

    /// The DAP client sent `configurationDone`.
    configured: bool,

    /// A DAP request let the target run. The next `*running` is not a `continued`
    /// event.
    expect_running: bool,

    /// The thread of the last stop. `None` before the first stop.
    thread: Option<i64>,

    /// The debug adapter halts the target for itself: a `SIGINT` stop is not a stop for
    /// the DAP client.
    quiet: bool,

    /// A `SIGINT` stop arrived while [`Target::quiet`] was set.
    own_stop: bool,

    /// The token of the last command that let the target run, until the next stop.
    run_token: Option<u64>,
}

/// The first line and column number of the DAP client, from `initialize`.
///
/// GDB counts lines from 1. A DAP client counts from 1 unless it sends
/// `linesStartAt1: false` or `columnsStartAt1: false`, and then from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineBase {
    /// The DAP client counts lines from 1.
    lines_from_one: bool,
    /// The DAP client counts columns from 1.
    columns_from_one: bool,
}

impl Default for LineBase {
    /// The DAP default: lines and columns from 1.
    fn default() -> Self {
        Self::new(true, true)
    }
}

impl LineBase {
    /// Makes the base from the values of `initialize`.
    #[must_use]
    pub const fn new(lines_from_one: bool, columns_from_one: bool) -> Self {
        Self {
            lines_from_one,
            columns_from_one,
        }
    }

    /// Converts a line of GDB into a line of the DAP client.
    #[must_use]
    pub const fn line_out(self, line: i64) -> i64 {
        if self.lines_from_one {
            line
        } else {
            line.saturating_sub(1)
        }
    }

    /// Converts a line of the DAP client into a line of GDB.
    #[must_use]
    pub const fn line_in(self, line: i64) -> i64 {
        if self.lines_from_one {
            line
        } else {
            line.saturating_add(1)
        }
    }

    /// Converts a column that counts from 1 into a column of the DAP client.
    #[must_use]
    pub const fn column_out(self, column: i64) -> i64 {
        if self.columns_from_one {
            column
        } else {
            column.saturating_sub(1)
        }
    }
}

/// The debug adapter: the DAP side, the GDB process and the session.
#[derive(Debug)]
pub struct DebugAdapter<'a> {
    /// The global options of the command line.
    options: &'a Options,

    /// The value of `--gdb`.
    gdb_program: Option<&'a Path>,

    /// The sender side of the queue, for the reader thread of GDB.
    queue: Sender<Input>,

    /// The queue of the main thread.
    inputs: Receiver<Input>,

    /// The DAP requests that arrived while a request waited for GDB.
    pending: VecDeque<Request>,

    /// The standard input ended.
    client_ended: bool,

    /// The sequence number of the last message to the DAP client.
    seq: u64,

    /// The events that go out after the next response.
    deferred: Vec<Outgoing>,

    /// The DAP client got the response to `initialize`.
    initialized: bool,

    /// The GDB process. `None` before `initialize` and after the stop.
    gdb: Option<Gdb>,

    /// The output of GDB ended.
    gdb_ended: bool,

    /// The console text of GDB while a command collects it. `None` when the text goes
    /// to the DAP client.
    capture: Option<String>,

    /// The session that `launch` started.
    instance: Option<Instance>,

    /// The forwarder of the log of the session.
    log: Option<LogForward>,

    /// The state of the target.
    target: Target,

    /// The token of the last GDB command.
    last_token: u64,

    /// The line base of the DAP client.
    lines: LineBase,

    /// The breakpoints of each group.
    breakpoints: breakpoints::Table,

    /// The variables references and variable objects of the current stop.
    variables: variables::Handles,

    /// The body of the last successful `threads` response. GDB refuses `-thread-info`
    /// while the target runs (observed with GDB 17.1), and the DAP client then gets this
    /// list.
    threads: Value,
}

impl<'a> DebugAdapter<'a> {
    /// Makes the debug adapter. Nothing starts before the first DAP request.
    #[must_use]
    pub fn new(
        options: &'a Options,
        gdb_program: Option<&'a Path>,
        queue: Sender<Input>,
        inputs: Receiver<Input>,
    ) -> Self {
        Self {
            options,
            gdb_program,
            queue,
            inputs,
            pending: VecDeque::new(),
            client_ended: false,
            seq: 0,
            deferred: Vec::new(),
            initialized: false,
            gdb: None,
            gdb_ended: false,
            capture: None,
            instance: None,
            log: None,
            target: Target {
                link: Link::Disconnected,
                configured: false,
                expect_running: false,
                thread: None,
                quiet: false,
                own_stop: false,
                run_token: None,
            },
            last_token: 0,
            lines: LineBase::new(true, true),
            breakpoints: breakpoints::Table::default(),
            variables: variables::Handles::default(),
            threads: Value::Null,
        }
    }

    /// Takes the messages of the queue until `disconnect` or the end of the input.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    pub async fn run(&mut self) -> Result<(), Failure> {
        while let Some(input) = self.next().await {
            if self.dispatch(input).await? == Flow::End {
                break;
            }
        }

        Ok(())
    }

    /// Returns the next message: a kept request first. `None` when the input ended and no
    /// request is kept.
    async fn next(&mut self) -> Option<Input> {
        if let Some(request) = self.pending.pop_front() {
            return Some(Input::Request(request));
        }

        if self.client_ended {
            return None;
        }

        Some(self.receive().await)
    }

    /// Waits for the next message of the queue. Forwards the log of the session in that
    /// time.
    async fn receive(&mut self) -> Input {
        let receive = self.inputs.recv();
        let received = match &mut self.log {
            Some(log) => log.during(receive).await,
            None => receive.await,
        };

        // The debug adapter holds a sender, thus the queue does not close.
        received.unwrap_or(Input::ClientEnd)
    }

    /// Handles one message of the queue.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    async fn dispatch(&mut self, input: Input) -> Result<Flow, Failure> {
        match input {
            Input::Request(request) => return self.request(request).await,
            Input::ClientEnd => self.client_ended = true,
            Input::GdbEnd => self.gdb_end()?,
            other => self.observe(other)?,
        }

        Ok(Flow::Next)
    }

    /// Handles a message while a request waits: keeps DAP requests for later.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB ended or the standard output fails.
    fn absorb(&mut self, input: Input) -> Result<(), Failure> {
        match input {
            Input::Request(request) => self.pending.push_back(request),
            Input::ClientEnd => self.client_ended = true,
            Input::GdbEnd => {
                self.gdb_end()?;
                return Err(Failure::new(Kind::Other, "GDB ended"));
            }
            other => self.observe(other)?,
        }

        Ok(())
    }

    /// Handles a message that is not a request and not an end.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn observe(&mut self, input: Input) -> Result<(), Failure> {
        match input {
            Input::Gdb(record) => self.record(record)?,
            Input::GdbText(text) => report(&format!("gdb: {text}")),
            Input::Unreadable(text) => report(&text),
            Input::Output { category, text } => self.output(&category, &text)?,
            Input::Request(_) | Input::ClientEnd | Input::GdbEnd => {}
        }

        Ok(())
    }

    /// Handles one record of GDB that is not the result of the current command.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn record(&mut self, record: Record) -> Result<(), Failure> {
        match record {
            Record::Stream { kind, text } => self.stream(kind, &text),
            Record::Async { class, results, .. } => self.execution(&class, &results),
            Record::Result {
                token: Some(token),
                class: ResultClass::Error,
                results,
            } if self.target.run_token == Some(token) => self.run_refused(&results),
            Record::Result { .. } | Record::Prompt => Ok(()),
        }
    }

    /// Handles a stream record: console and target text go to the DAP client, the log
    /// goes to the standard error.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn stream(&mut self, kind: StreamKind, text: &str) -> Result<(), Failure> {
        let category = match kind {
            StreamKind::Console => "console",
            StreamKind::Target => "stdout",
            StreamKind::Log => {
                report(&format!("gdb: {}", text.trim_end()));
                return Ok(());
            }
        };

        if let (StreamKind::Console, Some(capture)) = (kind, &mut self.capture) {
            capture.push_str(text);
            return Ok(());
        }

        if !self.initialized {
            report(&format!("gdb: {}", text.trim_end()));
            return Ok(());
        }

        self.event("output", json!({ "category": category, "output": text }))
    }

    /// Sends `text` as a DAP `output` event with `category`. Before `initialize`, the text
    /// goes to the standard error.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn output(&mut self, category: &str, text: &str) -> Result<(), Failure> {
        if !self.initialized {
            report(text.trim_end());
            return Ok(());
        }

        self.event("output", json!({ "category": category, "output": text }))
    }

    /// Handles an async record. Only `*running` and `*stopped` change the state.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn execution(&mut self, class: &str, results: &Tuple) -> Result<(), Failure> {
        match class {
            "running" => self.on_running(),
            "stopped" => self.on_stopped(results),
            _ => Ok(()),
        }
    }

    /// Handles the end of GDB: the target is gone for the DAP client.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn gdb_end(&mut self) -> Result<(), Failure> {
        let was_running = !self.gdb_ended && self.gdb.is_some();
        self.gdb_ended = true;
        self.target.link = Link::Disconnected;

        if was_running && self.initialized {
            report("GDB ended");
            self.event("terminated", Value::Null)?;
        }

        Ok(())
    }

    /// Sends the GDB/MI command `command` and waits for its result, at most the time
    /// limit of `--timeout` (default 10 seconds).
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB does not run, GDB ends, the result is `^error`, or the time
    /// is over. The text of `^error` is the message.
    async fn execute(&mut self, command: &str) -> Result<Tuple, Failure> {
        let gdb = self
            .gdb
            .as_mut()
            .filter(|_| !self.gdb_ended)
            .ok_or_else(|| Failure::new(Kind::Other, "GDB does not run"))?;
        let token = gdb.send(command)?;
        self.last_token = token;

        limited(Some(self.limit()), self.wait_result(token)).await
    }

    /// Waits for the result record with `token`.
    ///
    /// # Errors
    ///
    /// See [`DebugAdapter::execute`].
    async fn wait_result(&mut self, token: u64) -> Result<Tuple, Failure> {
        loop {
            match self.receive().await {
                Input::Gdb(Record::Result {
                    token: Some(received),
                    class,
                    results,
                }) if received == token => return result_of(class, results),
                other => self.absorb(other)?,
            }
        }
    }

    /// Returns the time limit for one GDB command.
    fn limit(&self) -> Duration {
        self.options.timeout.unwrap_or(commands::DEFAULT_LIMIT)
    }

    /// Answers `request` and sends the response, then the deferred events.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    async fn request(&mut self, request: Request) -> Result<Flow, Failure> {
        let flow = if request.command == "disconnect" {
            Flow::End
        } else {
            Flow::Next
        };

        let outcome = self.answer(&request).await;
        self.respond(&request, outcome)?;

        for event in std::mem::take(&mut self.deferred) {
            self.send(&event)?;
        }

        Ok(flow)
    }

    /// Runs the request and returns the body of the response.
    ///
    /// # Errors
    ///
    /// The [`Failure`] that the response reports to the DAP client.
    async fn answer(&mut self, request: &Request) -> Result<Value, Failure> {
        let arguments = &request.arguments;

        match request.command.as_str() {
            "initialize" => self.initialize(arguments).await,
            "launch" => self.launch(arguments).await,
            "attach" => self.attach(arguments).await,
            "configurationDone" => Ok(self.configuration_done()),
            "threads" => self.threads().await,
            "disconnect" => self.disconnect().await,
            other => match self.run_control(other, arguments).await {
                Some(result) => result,
                None => self.views(other, arguments).await.unwrap_or_else(|| {
                    Err(Failure::new(
                        Kind::Unsupported,
                        format!("ocdctl dap does not support the request `{other}`"),
                    ))
                }),
            },
        }
    }

    /// Answers the requests for memory, disassembly, breakpoints and variables. Returns
    /// `None` for each other request.
    async fn views(&mut self, command: &str, arguments: &Value) -> Option<Result<Value, Failure>> {
        let result = match command {
            "readMemory" => self.read_memory(arguments).await,
            "writeMemory" => self.write_memory(arguments).await,
            "disassemble" => self.disassemble(arguments).await,
            "setBreakpoints" => self.set_breakpoints(arguments).await,
            "setFunctionBreakpoints" => self.set_function_breakpoints(arguments).await,
            "setInstructionBreakpoints" => self.set_instruction_breakpoints(arguments).await,
            "scopes" => self.scopes(arguments),
            "variables" => self.variables(arguments).await,
            "setVariable" => self.set_variable(arguments).await,
            "evaluate" => self.evaluate(arguments).await,
            _ => return None,
        };

        Some(result)
    }

    /// Sends the response to `request` with `outcome`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn respond(
        &mut self,
        request: &Request,
        outcome: Result<Value, Failure>,
    ) -> Result<(), Failure> {
        let response = Response {
            request_seq: request.seq,
            command: request.command.clone(),
            outcome: outcome.map_err(|failure| failure_text(&failure)),
        };

        self.send(&Outgoing::Response(response))
    }

    /// Sends the event `name` with `body` now.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn event(&mut self, name: &'static str, body: Value) -> Result<(), Failure> {
        self.send(&Outgoing::Event { event: name, body })
    }

    /// Keeps the event `name` with `body` until the current response is sent.
    fn defer(&mut self, name: &'static str, body: Value) {
        self.deferred.push(Outgoing::Event { event: name, body });
    }

    /// Writes `message` with the next sequence number to the standard output.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn send(&mut self, message: &Outgoing) -> Result<(), Failure> {
        self.seq = self.seq.wrapping_add(1);

        let json = message
            .to_json(self.seq)
            .map_err(|source| Failure::new(Kind::Other, source.to_string()))?;

        protocol::write_message(&mut io::stdout().lock(), &json)?;

        Ok(())
    }
}

impl Target {
    /// Reports if GDB is connected to a GDB port.
    const fn connected(&self) -> bool {
        !matches!(self.link, Link::Disconnected)
    }

    /// Reports if the target runs.
    const fn running(&self) -> bool {
        matches!(self.link, Link::Running)
    }

    /// Records that the target halted, when GDB is connected.
    fn halted(&mut self) {
        if self.connected() {
            self.link = Link::Halted;
        }
    }
}

/// Converts a result record of class `class` into the result of a command.
///
/// # Errors
///
/// A command [`Failure`] with the text of `msg` for `^error`.
fn result_of(class: ResultClass, results: Tuple) -> Result<Tuple, Failure> {
    if class == ResultClass::Error {
        let text = results.text("msg").unwrap_or("GDB reported an error");

        return Err(Failure::new(Kind::Command, text));
    }

    Ok(results)
}

/// Returns the text for a failed response: the message, then the log lines of an
/// OpenOCD that did not start.
fn failure_text(failure: &Failure) -> String {
    if failure.log.is_empty() {
        return failure.message.clone();
    }

    format!(
        "{}\nThe last lines of the OpenOCD log:\n{}",
        failure.message,
        failure.log.join("\n")
    )
}

/// Writes `text` as one line to the standard error. The standard output belongs to DAP.
fn report(text: &str) {
    // Nothing can report a failure of the standard error.
    drop(writeln!(io::stderr(), "{text}"));
}
