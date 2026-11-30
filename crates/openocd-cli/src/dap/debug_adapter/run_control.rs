//! Run control: `continue`, `pause`, `next`, `stepIn`, `stepOut`, `restart` and a
//! minimal `stackTrace`, and the DAP events from the execution records of GDB.
//!
//! GDB reports each change of the execution state with an async record
//! (<https://sourceware.org/gdb/current/onlinedocs/gdb.html/GDB_002fMI-Async-Records.html>):
//!
//! - `*running` becomes the DAP event `continued`, except after a DAP request that lets
//!   the target run. DAP expects no `continued` event then.
//! - `*stopped` becomes the DAP event `stopped`, with the reason from [`stop_reason`].
//!   Before `configurationDone`, the debug adapter keeps the stop, and
//!   `configurationDone` reports it with the reason `entry`.
//! - `*stopped` with an exit reason becomes the DAP events `exited` and `terminated`.
//!
//! `restart` is the reset of the target: `monitor reset halt` through GDB. GDB does not
//! know that the target changed, thus the debug adapter then flushes the register cache
//! of GDB and reports a stop with the reason `entry`.
//!
//! `stackTrace` gives the frames of `-stack-list-frames`. A stop at a breakpoint gives
//! `hitBreakpointIds` with the GDB breakpoint number, which is the DAP breakpoint id.

use serde::Serialize;
use serde_json::{Value, json};

use super::{DebugAdapter, LineBase, Link, report};
use crate::dap::config;
use crate::dap::mi::{self, Tuple};
use crate::failure::{Failure, Kind};

/// The commands that flush the register cache of GDB, the newest name first. GDB 12
/// renamed `flushregs` (observed with GDB 17.1: the old name gives a warning).
const FLUSH_COMMANDS: [&str; 2] = ["maintenance flush register-cache", "flushregs"];

/// The text of the error of `-stack-list-frames` for a first frame after the last
/// frame (observed with GDB 17.1). A DAP client asks for more frames until it gets
/// fewer than it asked for, thus this is an empty page and not an error.
const NO_MORE_FRAMES: &str = "Not enough frames in stack";

/// The thread that the debug adapter reports when GDB gives no thread number.
const DEFAULT_THREAD: i64 = 1;

/// The frame numbers for one thread: a DAP frame id is `thread * FRAMES_PER_THREAD +
/// level`.
const FRAMES_PER_THREAD: i64 = 1_000_000;

/// What a `*stopped` record means for the DAP client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The target halted. The text is the DAP reason.
    Halted(String),
    /// The program ended, with the exit code when GDB gives one.
    Exited(Option<i64>),
}

/// The arguments of the requests that act on one thread.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadArguments {
    /// The DAP thread id, which is the GDB thread number.
    #[serde(default)]
    thread_id: Option<i64>,

    /// `statement`, `line` or `instruction`. Only `instruction` changes the command.
    #[serde(default)]
    granularity: Option<String>,
}

/// The arguments of `stackTrace`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StackTraceArguments {
    /// The DAP thread id.
    #[serde(default)]
    thread_id: Option<i64>,

    /// The first frame to return. 0 is the innermost frame.
    #[serde(default)]
    start_frame: Option<u32>,

    /// The maximum number of frames. 0 or absent is all frames.
    #[serde(default)]
    levels: Option<u32>,
}

/// One frame in the response to `stackTrace`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    /// The DAP frame id: see [`FRAMES_PER_THREAD`].
    id: i64,
    /// The function name, or `??` when GDB does not know it.
    name: String,
    /// The source file, when GDB knows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
    /// The line in the base of the DAP client. 0 when the frame has no source.
    line: i64,
    /// The column. GDB gives none: the first column with a source, else 0.
    column: i64,
    /// The address of the program counter, as GDB writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    instruction_pointer_reference: Option<String>,
}

/// The source file of a frame.
#[derive(Debug, Serialize)]
struct Source {
    /// The file name as the debug information has it.
    name: String,
    /// The full path that GDB found.
    path: String,
}

impl DebugAdapter<'_> {
    /// Answers the run-control requests and `stackTrace`. Returns `None` for each other
    /// request.
    pub(super) async fn run_control(
        &mut self,
        command: &str,
        arguments: &Value,
    ) -> Option<Result<Value, Failure>> {
        let result = match command {
            "continue" => self.resume().await,
            "pause" => self.pause().await,
            "next" => self.step(arguments, "-exec-next").await,
            "stepIn" => self.step(arguments, "-exec-step").await,
            "stepOut" => self.step(arguments, "-exec-finish").await,
            "restart" => self.reset().await,
            "stackTrace" => self.stack_trace(arguments).await,
            _ => return None,
        };

        Some(result)
    }

    /// Answers `continue`: lets all threads run.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB is not connected or refuses the command.
    async fn resume(&mut self) -> Result<Value, Failure> {
        self.require_connection()?;
        self.run_command("-exec-continue").await?;

        Ok(json!({ "allThreadsContinued": true }))
    }

    /// Answers `pause`: halts the target. The DAP event `stopped` follows with the
    /// reason `pause`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB is not connected or refuses the command.
    async fn pause(&mut self) -> Result<Value, Failure> {
        self.require_connection()?;
        self.execute("-exec-interrupt").await?;

        Ok(Value::Null)
    }

    /// Answers `next`, `stepIn` and `stepOut` with `command` on the thread of the request.
    /// The granularity `instruction` selects the instruction form of `-exec-next` and
    /// `-exec-step`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, GDB is not connected, or GDB refuses
    /// the command, for example `-exec-finish` in the outermost frame.
    async fn step(&mut self, arguments: &Value, command: &str) -> Result<Value, Failure> {
        let arguments: ThreadArguments = config::read(arguments)?;
        self.require_connection()?;

        let by_instruction = arguments.granularity.as_deref() == Some("instruction");
        let command = match (command, by_instruction) {
            ("-exec-next" | "-exec-step", true) => format!("{command}-instruction"),
            _ => command.to_owned(),
        };
        let thread = arguments.thread_id.unwrap_or(DEFAULT_THREAD);

        self.run_command(&format!("{command} --thread {thread}"))
            .await?;

        Ok(Value::Null)
    }

    /// Sends a command that lets the target run. The `*running` record that follows is
    /// not a `continued` event.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the command.
    pub(super) async fn run_command(&mut self, command: &str) -> Result<(), Failure> {
        self.target.expect_running = true;
        let result = self.execute(command).await;

        // `^running` arrives before `*running`. A request in the queue between them must
        // see the target as running.
        match result {
            Ok(_) => {
                self.target.link = Link::Running;
                self.target.run_token = Some(self.last_token);
                self.variables.invalidate();
                Ok(())
            }
            Err(failure) => {
                self.target.expect_running = false;
                Err(failure)
            }
        }
    }

    /// Answers `restart`: resets and halts the target through OpenOCD. The DAP event
    /// `stopped` with the reason `entry` follows.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB is not connected or a command fails.
    async fn reset(&mut self) -> Result<Value, Failure> {
        self.require_connection()?;

        if self.target.running() {
            self.execute("-exec-interrupt").await?;
            self.wait_stop().await?;
        }

        self.console("monitor reset halt").await?;
        self.flush_registers().await?;
        self.variables.invalidate();

        let thread = self.target.thread.unwrap_or(DEFAULT_THREAD);
        self.defer("stopped", stopped_body("entry", thread, true));

        Ok(Value::Null)
    }

    /// Flushes the register cache of GDB with the first command of [`FLUSH_COMMANDS`]
    /// that GDB knows.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the last command when GDB knows none of them.
    async fn flush_registers(&mut self) -> Result<(), Failure> {
        let mut result = Ok(());

        for command in FLUSH_COMMANDS {
            result = self.console(command).await;

            if result.is_ok() {
                break;
            }
        }

        result
    }

    /// Runs the CLI command `command` through `-interpreter-exec console`.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the command.
    pub(super) async fn console(&mut self, command: &str) -> Result<(), Failure> {
        let command = format!("-interpreter-exec console {}", mi::quote(command));

        self.execute(&command).await.map(drop)
    }

    /// Answers `stackTrace` with the frames of `-stack-list-frames`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, GDB is not connected, or GDB refuses
    /// the command, for example while the target runs.
    async fn stack_trace(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: StackTraceArguments = config::read(arguments)?;
        self.require_connection()?;

        let thread = arguments.thread_id.unwrap_or(DEFAULT_THREAD);
        let start = arguments.start_frame.unwrap_or(0);
        let range = match arguments.levels.filter(|levels| *levels > 0) {
            Some(levels) => format!(
                " {start} {}",
                start.saturating_add(levels.saturating_sub(1))
            ),
            None if start > 0 => format!(" {start} {}", u32::MAX),
            None => String::new(),
        };

        let results = self
            .execute(&format!("-stack-list-frames --thread {thread}{range}"))
            .await;

        match results {
            Ok(results) => Ok(json!({ "stackFrames": frames(&results, thread, self.lines) })),
            Err(failure) if failure.message.contains(NO_MORE_FRAMES) => {
                Ok(json!({ "stackFrames": [] }))
            }
            Err(failure) => Err(failure),
        }
    }

    /// Checks that GDB is connected to a target.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] before `launch` or `attach`.
    pub(super) fn require_connection(&self) -> Result<(), Failure> {
        if self.target.connected() {
            Ok(())
        } else {
            Err(Failure::new(
                Kind::Usage,
                "no target: send launch or attach first",
            ))
        }
    }

    /// Checks that GDB is connected to a halted target. GDB refuses the commands of
    /// memory, registers and variables while the target runs (observed with GDB 17.1).
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] before `launch` or `attach`, or while the target runs.
    pub(super) fn require_halted(&self) -> Result<(), Failure> {
        self.require_connection()?;

        if self.target.running() {
            return Err(Failure::new(
                Kind::Usage,
                "the target runs: send pause first",
            ));
        }

        Ok(())
    }

    /// Handles `*running`: the target runs. Sends `continued` when no request caused it.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    pub(super) fn on_running(&mut self) -> Result<(), Failure> {
        self.target.link = Link::Running;
        self.variables.invalidate();

        if std::mem::take(&mut self.target.expect_running) || !self.target.configured {
            return Ok(());
        }

        let thread = self.target.thread.unwrap_or(DEFAULT_THREAD);

        self.event(
            "continued",
            json!({ "threadId": thread, "allThreadsContinued": true }),
        )
    }

    /// Handles `*stopped`: sends `stopped`, or `exited` and `terminated`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    pub(super) fn on_stopped(&mut self, results: &Tuple) -> Result<(), Failure> {
        let after_run = self.target.run_token.take().is_some();
        self.target.halted();

        if let Some(thread) = results.text("thread-id").and_then(|id| id.parse().ok()) {
            self.target.thread = Some(thread);
        }

        if !self.target.configured {
            return Ok(());
        }

        if self.target.quiet && results.text("signal-name") == Some("SIGINT") {
            self.target.own_stop = true;
            return Ok(());
        }

        match stop_reason(results) {
            // GDB stops without a reason when it cannot insert a breakpoint after it
            // stepped over the breakpoint at the program counter (observed with GDB 17.1
            // on a SAMD21). Only the connection gives a stop without reason otherwise.
            Stop::Halted(_) if after_run && results.text("reason").is_none() => {
                self.refused_stop("GDB stopped the target without a reason.")
            }
            Stop::Halted(reason) => {
                let thread = self.target.thread.unwrap_or(DEFAULT_THREAD);
                let all = results.text("stopped-threads") == Some("all");
                let mut body = stopped_body(&reason, thread, all);

                if let (Some(number), Some(fields)) =
                    (breakpoint_number(results), body.as_object_mut())
                {
                    fields.insert("hitBreakpointIds".to_owned(), json!([number]));
                }

                self.event("stopped", body)
            }
            Stop::Exited(code) => {
                self.target.link = Link::Disconnected;
                self.event("exited", json!({ "exitCode": code.unwrap_or(0) }))?;
                self.event("terminated", Value::Null)
            }
        }
    }

    /// Handles a second result record `^error` of a command that let the target run.
    ///
    /// GDB first reports `^running`, then inserts the breakpoints. When an insert fails,
    /// for example with more breakpoints than the target has hardware breakpoints, GDB
    /// reports `^error` with the same token and the target stays halted (observed with
    /// GDB 17.1 on a SAMD21). The DAP client then gets a `stopped` event.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    pub(super) fn run_refused(&mut self, results: &Tuple) -> Result<(), Failure> {
        let message = results.text("msg").unwrap_or("GDB reported an error");
        self.target.run_token = None;
        self.target.halted();
        report(&format!("the target did not run: {message}"));

        if !self.target.configured {
            return Ok(());
        }

        self.refused_stop(message)
    }

    /// Sends the `output` and the `stopped` event for a command that did not let the
    /// target run as asked. `message` is the reason of GDB.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output fails.
    fn refused_stop(&mut self, message: &str) -> Result<(), Failure> {
        let text = format!(
            "The target did not run: {message} The GDB log on the standard error has the reason, for example a failed insert of a hardware breakpoint.\n"
        );
        self.event("output", json!({ "category": "important", "output": text }))?;

        let thread = self.target.thread.unwrap_or(DEFAULT_THREAD);
        let mut body = stopped_body("exception", thread, true);

        if let Some(fields) = body.as_object_mut() {
            fields.insert("description".to_owned(), json!("The target did not run"));
            fields.insert("text".to_owned(), json!(message));
        }

        self.event("stopped", body)
    }

    /// Returns the `stopped` event for `configurationDone` when the target is halted.
    pub(super) fn entry_stop(&self) -> Option<Value> {
        if self.target.link != Link::Halted {
            return None;
        }

        let thread = self.target.thread.unwrap_or(DEFAULT_THREAD);

        Some(stopped_body("entry", thread, true))
    }
}

/// Returns the body of a `stopped` event.
fn stopped_body(reason: &str, thread: i64, all: bool) -> Value {
    json!({ "reason": reason, "threadId": thread, "allThreadsStopped": all })
}

/// Maps the `reason` of a `*stopped` record to a DAP stop.
///
/// The GDB reasons are in the GDB manual, "GDB/MI Async Records". A stop without reason
/// occurs when GDB connects to a halted target: it is `entry`. A reason that the table
/// does not have is given to the DAP client as it is, because DAP permits other reasons.
#[must_use]
pub fn stop_reason(results: &Tuple) -> Stop {
    let reason = match results.text("reason") {
        None => "entry",
        Some("breakpoint-hit") => "breakpoint",
        Some("watchpoint-trigger" | "read-watchpoint-trigger" | "access-watchpoint-trigger") => {
            "data breakpoint"
        }
        Some("end-stepping-range" | "function-finished" | "location-reached") => "step",
        Some("signal-received") if results.text("signal-name") == Some("SIGINT") => "pause",
        Some("signal-received") => "exception",
        Some("exited-normally") => return Stop::Exited(Some(0)),
        Some("exited") => return Stop::Exited(results.text("exit-code").and_then(octal)),
        Some("exited-signalled") => return Stop::Exited(None),
        Some(other) => other,
    };

    Stop::Halted(reason.to_owned())
}

/// Returns the GDB number of the breakpoint of a `breakpoint-hit` stop.
fn breakpoint_number(results: &Tuple) -> Option<u64> {
    if results.text("reason") != Some("breakpoint-hit") {
        return None;
    }

    results.text("bkptno")?.parse().ok()
}

/// Returns the thread and the frame level of the DAP frame id `id`: the inverse of the
/// id in [`frame`]. Returns `None` for a negative id.
#[must_use]
pub fn frame_location(id: i64) -> Option<(i64, i64)> {
    if id < 0 {
        return None;
    }

    Some((
        id.checked_div(FRAMES_PER_THREAD)?,
        id.checked_rem(FRAMES_PER_THREAD)?,
    ))
}

/// Reads an exit code. GDB writes it in octal.
fn octal(text: &str) -> Option<i64> {
    i64::from_str_radix(text, 8).ok()
}

/// Converts the result of `-stack-list-frames` into DAP frames of `thread`, with the
/// lines and columns in the base `lines`.
fn frames(results: &Tuple, thread: i64, lines: LineBase) -> Vec<Frame> {
    let stack = results
        .get("stack")
        .and_then(mi::Value::as_list)
        .unwrap_or_default();

    stack
        .iter()
        .filter_map(mi::Value::as_tuple)
        .filter_map(|frame| self::frame(frame, thread, lines))
        .collect()
}

/// Converts one GDB frame. Returns `None` when its level is not a number or its id does
/// not fit.
fn frame(frame: &Tuple, thread: i64, lines: LineBase) -> Option<Frame> {
    let level: i64 = frame.text("level")?.parse().ok()?;
    let id = thread.checked_mul(FRAMES_PER_THREAD)?.checked_add(level)?;
    let source = frame.text("fullname").map(|path| Source {
        name: frame.text("file").unwrap_or(path).to_owned(),
        path: path.to_owned(),
    });
    let line = frame
        .text("line")
        .and_then(|line| line.parse().ok())
        .filter(|_| source.is_some())
        .map_or(0, |line| lines.line_out(line));
    let column = if source.is_some() {
        lines.column_out(1)
    } else {
        0
    };

    Some(Frame {
        id,
        name: frame.text("func").unwrap_or("??").to_owned(),
        column,
        source,
        line,
        instruction_pointer_reference: frame.text("addr").map(ToOwned::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the results of the record `line`.
    fn results(line: &str) -> Tuple {
        match mi::parse(line).unwrap() {
            mi::Record::Result { results, .. } | mi::Record::Async { results, .. } => results,
            other => panic!("no results in {other:?}"),
        }
    }

    /// Each GDB reason has its DAP reason.
    #[test]
    fn stop_reasons() {
        let halted = |line: &str| Stop::Halted(line.to_owned());

        for (record, expected) in [
            (r#"*stopped,frame={},thread-id="1""#, halted("entry")),
            (
                r#"*stopped,reason="breakpoint-hit",bkptno="1""#,
                halted("breakpoint"),
            ),
            (
                r#"*stopped,reason="read-watchpoint-trigger""#,
                halted("data breakpoint"),
            ),
            (r#"*stopped,reason="end-stepping-range""#, halted("step")),
            (r#"*stopped,reason="function-finished""#, halted("step")),
            (
                r#"*stopped,reason="signal-received",signal-name="SIGINT""#,
                halted("pause"),
            ),
            (
                r#"*stopped,reason="signal-received",signal-name="SIGSEGV""#,
                halted("exception"),
            ),
            (r#"*stopped,reason="solib-event""#, halted("solib-event")),
            (
                r#"*stopped,reason="exited-normally""#,
                Stop::Exited(Some(0)),
            ),
            (
                r#"*stopped,reason="exited",exit-code="012""#,
                Stop::Exited(Some(10)),
            ),
            (r#"*stopped,reason="exited-signalled""#, Stop::Exited(None)),
        ] {
            assert_eq!(stop_reason(&results(record)), expected, "{record}");
        }
    }

    /// A frame with a source has the path and the line. A frame without a source has
    /// line 0 and the address.
    #[test]
    fn frames_from_the_stack() {
        let stack = results(
            r#"4^done,stack=[frame={level="0",addr="0x08000100",func="main",file="main.c",fullname="/src/main.c",line="10"},frame={level="1",addr="0x08000080"},frame={level="x"}]"#,
        );

        let frames = frames(&stack, 2, LineBase::default());
        let from_zero = frames_json(&stack, LineBase::new(false, false));
        let json = serde_json::to_value(&frames).unwrap();

        assert_eq!(frames.len(), 2);
        assert_eq!(
            json[0],
            json!({ "id": 2_000_000, "name": "main", "line": 10, "column": 1,
                    "source": { "name": "main.c", "path": "/src/main.c" },
                    "instructionPointerReference": "0x08000100" })
        );
        assert_eq!(
            json[1],
            json!({ "id": 2_000_001, "name": "??", "line": 0, "column": 0,
                    "instructionPointerReference": "0x08000080" })
        );
        assert_eq!(
            (from_zero[0]["line"].clone(), from_zero[0]["column"].clone()),
            (json!(9), json!(0))
        );
        assert_eq!(from_zero[1]["line"], 0);
    }

    /// Returns the JSON of the frames of `stack` for thread 2 in the base `lines`.
    fn frames_json(stack: &Tuple, lines: LineBase) -> Value {
        serde_json::to_value(frames(stack, 2, lines)).unwrap()
    }
}
