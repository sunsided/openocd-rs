//! Breakpoints: `setBreakpoints`, `setFunctionBreakpoints` and
//! `setInstructionBreakpoints`.
//!
//! Each request replaces the breakpoints of its group: the source lines of one file, all
//! function breakpoints, or all instruction breakpoints. The debug adapter deletes the
//! old breakpoints of the group with `-break-delete` and inserts the new ones with
//! `-break-insert`. The DAP breakpoint id is the GDB breakpoint number.
//!
//! GDB moves a breakpoint to the next line with code. The response has the line of GDB.
//! A location that GDB refuses, for example an unknown function, gives a breakpoint with
//! `verified: false` and the message of GDB.
//!
//! GDB selects hardware or software breakpoints. OpenOCD gives GDB a memory map, and GDB
//! uses hardware breakpoints for its read-only (flash) regions: "automatically using
//! hardware breakpoints for read-only addresses" (observed with GDB 17.1 and OpenOCD
//! 0.12.0 on a SAMD21). The target has a fixed number of hardware breakpoints, 4 on a
//! SAMD21. GDB inserts the breakpoints when the target resumes, thus a breakpoint above
//! that number makes `continue` fail with "Cannot insert hardware breakpoint" (observed).
//!
//! GDB refuses `-break-insert` and `-break-delete` while the target runs (observed). A
//! refused `-break-delete` left its hardware breakpoints in OpenOCD after the detach
//! (observed). Thus the debug adapter halts a running target first, changes the
//! breakpoints and lets the target run again. That halt is not a stop for the DAP client.
//! A stop for another reason, for example a breakpoint, goes to the DAP client, and the
//! target then stays halted.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::memory;
use super::{DebugAdapter, LineBase};
use crate::dap::config;
use crate::dap::mi::{self, Tuple};
use crate::failure::{Failure, Kind};

/// The largest number of breakpoints in one request.
pub const MAX_BREAKPOINTS: usize = 256;

/// The text of `addr` for a breakpoint with more than one location.
const MULTIPLE: &str = "<MULTIPLE>";

/// The GDB breakpoint numbers of each group.
#[derive(Debug, Default)]
pub struct Table {
    /// The source breakpoints of each file, by the path that the DAP client sent.
    sources: HashMap<String, Vec<u64>>,
    /// The function breakpoints.
    functions: Vec<u64>,
    /// The instruction breakpoints.
    instructions: Vec<u64>,
}

/// One group of breakpoints that one request replaces.
#[derive(Debug, Clone)]
enum Group {
    /// The source breakpoints of the file with this path.
    Source(String),
    /// The function breakpoints.
    Function,
    /// The instruction breakpoints.
    Instruction,
}

/// The source of `setBreakpoints`.
#[derive(Debug, Default, Deserialize)]
struct SourceArgument {
    /// The path of the file.
    #[serde(default)]
    path: Option<String>,
}

/// One source breakpoint.
#[derive(Debug, Deserialize)]
struct SourceBreakpoint {
    /// The line in the base of the DAP client.
    line: i64,
}

/// The arguments of `setBreakpoints`.
#[derive(Debug, Deserialize)]
struct SourceArguments {
    /// The file.
    #[serde(default)]
    source: SourceArgument,
    /// The breakpoints of the file. Absent is none.
    #[serde(default)]
    breakpoints: Vec<SourceBreakpoint>,
}

/// One function breakpoint.
#[derive(Debug, Deserialize)]
struct FunctionBreakpoint {
    /// The name of the function.
    name: String,
}

/// The arguments of `setFunctionBreakpoints`.
#[derive(Debug, Deserialize)]
struct FunctionArguments {
    /// The breakpoints.
    #[serde(default)]
    breakpoints: Vec<FunctionBreakpoint>,
}

/// One instruction breakpoint.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstructionBreakpoint {
    /// The address as text, as in a memory reference.
    instruction_reference: String,
    /// A byte offset from the address.
    #[serde(default)]
    offset: i64,
}

/// The arguments of `setInstructionBreakpoints`.
#[derive(Debug, Deserialize)]
struct InstructionArguments {
    /// The breakpoints.
    #[serde(default)]
    breakpoints: Vec<InstructionBreakpoint>,
}

impl Table {
    /// Returns the GDB numbers of `group`.
    fn numbers(&self, group: &Group) -> Vec<u64> {
        match group {
            Group::Source(path) => self.sources.get(path).cloned().unwrap_or_default(),
            Group::Function => self.functions.clone(),
            Group::Instruction => self.instructions.clone(),
        }
    }

    /// Replaces the GDB numbers of `group` with `numbers`.
    fn replace(&mut self, group: Group, numbers: Vec<u64>) {
        match group {
            Group::Source(path) if numbers.is_empty() => {
                self.sources.remove(&path);
            }
            Group::Source(path) => {
                self.sources.insert(path, numbers);
            }
            Group::Function => self.functions = numbers,
            Group::Instruction => self.instructions = numbers,
        }
    }
}

impl DebugAdapter<'_> {
    /// Answers `setBreakpoints`: the breakpoints on the lines of one file.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, the source has no path, GDB is not
    /// connected, or a GDB command fails other than with `^error`.
    pub(super) async fn set_breakpoints(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: SourceArguments = config::read(arguments)?;
        let path = arguments
            .source
            .path
            .ok_or_else(|| Failure::new(Kind::Usage, "setBreakpoints needs source.path"))?;
        let lines = self.lines;
        let quoted = mi::quote(&path);
        let locations = arguments
            .breakpoints
            .iter()
            .map(|breakpoint| {
                format!(
                    "--source {quoted} --line {}",
                    lines.line_in(breakpoint.line)
                )
            })
            .collect();

        self.replace_group(Group::Source(path), locations).await
    }

    /// Answers `setFunctionBreakpoints`.
    ///
    /// # Errors
    ///
    /// See [`DebugAdapter::set_breakpoints`].
    pub(super) async fn set_function_breakpoints(
        &mut self,
        arguments: &Value,
    ) -> Result<Value, Failure> {
        let arguments: FunctionArguments = config::read(arguments)?;
        let locations = arguments
            .breakpoints
            .iter()
            .map(|breakpoint| mi::quote(&breakpoint.name))
            .collect();

        self.replace_group(Group::Function, locations).await
    }

    /// Answers `setInstructionBreakpoints`.
    ///
    /// # Errors
    ///
    /// See [`DebugAdapter::set_breakpoints`]; also a usage [`Failure`] for an
    /// instruction reference that is not an address.
    pub(super) async fn set_instruction_breakpoints(
        &mut self,
        arguments: &Value,
    ) -> Result<Value, Failure> {
        let arguments: InstructionArguments = config::read(arguments)?;
        let locations = arguments
            .breakpoints
            .iter()
            .map(|breakpoint| {
                let address =
                    memory::address(&breakpoint.instruction_reference, breakpoint.offset)?;
                Ok(mi::quote(&format!("*{address:#x}")))
            })
            .collect::<Result<_, Failure>>()?;

        self.replace_group(Group::Instruction, locations).await
    }

    /// Replaces the breakpoints of `group` with one breakpoint for each location. Halts
    /// a running target for the time of the change.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for too many locations, without connection, or when a GDB command
    /// fails other than with `^error`.
    async fn replace_group(
        &mut self,
        group: Group,
        locations: Vec<String>,
    ) -> Result<Value, Failure> {
        if locations.len() > MAX_BREAKPOINTS {
            return Err(Failure::new(
                Kind::Usage,
                format!("more than {MAX_BREAKPOINTS} breakpoints in one request"),
            ));
        }

        self.require_connection()?;
        let resume = self.halt_quietly().await?;
        let old = self.breakpoints.numbers(&group);
        let outcome = self.exchange(&old, &locations).await;

        if let Ok((numbers, _)) = &outcome {
            self.breakpoints.replace(group, numbers.clone());
        }

        if resume {
            self.run_command("-exec-continue").await?;
        }

        outcome.map(|(_, breakpoints)| json!({ "breakpoints": breakpoints }))
    }

    /// Deletes the breakpoints `old` and inserts one for each location. Returns the new
    /// GDB numbers and the DAP breakpoints, in the sequence of `locations`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the delete fails, or an insert fails other than with `^error`.
    async fn exchange(
        &mut self,
        old: &[u64],
        locations: &[String],
    ) -> Result<(Vec<u64>, Vec<Value>), Failure> {
        if !old.is_empty() {
            let numbers: Vec<String> = old.iter().map(ToString::to_string).collect();
            self.execute(&format!("-break-delete {}", numbers.join(" ")))
                .await?;
        }

        let mut numbers = Vec::new();
        let mut breakpoints = Vec::new();

        for location in locations {
            match self.execute(&format!("-break-insert {location}")).await {
                Ok(results) => {
                    let (number, breakpoint) = breakpoint(&results, self.lines);
                    numbers.extend(number);
                    breakpoints.push(breakpoint);
                }
                Err(failure) if failure.kind == Kind::Command => {
                    breakpoints.push(json!({ "verified": false, "message": failure.message }));
                }
                Err(failure) => return Err(failure),
            }
        }

        Ok((numbers, breakpoints))
    }

    /// Halts a running target without a `stopped` event. Returns `true` when the target
    /// ran and this halt stopped it, thus the caller must let it run again.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB refuses the interrupt or does not report the stop.
    pub(super) async fn halt_quietly(&mut self) -> Result<bool, Failure> {
        if !self.target.running() {
            return Ok(false);
        }

        self.target.quiet = true;
        self.target.own_stop = false;

        let halted = match self.execute("-exec-interrupt").await {
            Ok(_) => self.wait_stop().await,
            Err(failure) => Err(failure),
        };

        self.target.quiet = false;
        halted?;

        Ok(std::mem::take(&mut self.target.own_stop))
    }
}

/// Converts the result of `-break-insert` into the GDB number and the DAP breakpoint,
/// with the line in the base `lines`.
///
/// A breakpoint with more than one location (`addr="<MULTIPLE>"`) takes the line and the
/// source of its first location (observed with GDB 17.1).
#[must_use]
pub fn breakpoint(results: &Tuple, lines: LineBase) -> (Option<u64>, Value) {
    let Some(bkpt) = results.get("bkpt").and_then(mi::Value::as_tuple) else {
        return (
            None,
            json!({ "verified": false, "message": "GDB gave no breakpoint" }),
        );
    };

    let number = bkpt.text("number").and_then(|number| number.parse().ok());
    let first = bkpt
        .get("locations")
        .and_then(mi::Value::as_list)
        .and_then(|locations| locations.first())
        .and_then(mi::Value::as_tuple);
    let location = match (bkpt.text("addr"), first) {
        (Some(MULTIPLE), Some(first)) => first,
        _ => bkpt,
    };

    let mut json = Map::new();
    json.insert("verified".to_owned(), json!(number.is_some()));

    if let Some(number) = number {
        json.insert("id".to_owned(), json!(number));
    }

    if let Some(line) = location.text("line").and_then(|line| line.parse().ok()) {
        json.insert("line".to_owned(), json!(lines.line_out(line)));
    }

    if let Some(path) = location.text("fullname") {
        let name = location.text("file").unwrap_or(path);
        json.insert("source".to_owned(), json!({ "name": name, "path": path }));
    }

    if let Some(address) = location
        .text("addr")
        .filter(|address| address.starts_with("0x"))
    {
        json.insert("instructionReference".to_owned(), json!(address));
    }

    (number, Value::Object(json))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the results of the record `line`.
    fn results(line: &str) -> Tuple {
        match mi::parse(line).unwrap() {
            mi::Record::Result { results, .. } => results,
            other => panic!("no results in {other:?}"),
        }
    }

    /// A breakpoint has its number, line, source and address (records of GDB 17.1).
    #[test]
    fn breakpoints_from_gdb() {
        let single = results(
            r#"14^done,bkpt={number="1",type="breakpoint",disp="keep",enabled="y",addr="0x00002100",func="setup()",file="a.ino",fullname="/s/a.ino",line="16",thread-groups=["i1"],times="0",original-location="-source a.ino -line 16"}"#,
        );
        let multiple = results(
            r#"34^done,bkpt={number="4",type="breakpoint",disp="keep",enabled="y",addr="<MULTIPLE>",times="0",original-location="setup",locations=[{number="4.1",enabled="y",addr="0x000021cc",func="setup()",file="a.ino",fullname="/s/a.ino",line="94",thread-groups=["i1"]},{number="4.2",enabled="y",addr="0x00004e04",line="60"}]}"#,
        );
        let bare = results(
            r#"4^done,bkpt={number="1",type="breakpoint",disp="keep",enabled="y",addr="0x000021ac",thread-groups=["i1"],times="0",original-location="*0x21ac"}"#,
        );

        assert_eq!(
            breakpoint(&single, LineBase::default()),
            (
                Some(1),
                json!({ "id": 1, "verified": true, "line": 16, "instructionReference": "0x00002100",
                        "source": { "name": "a.ino", "path": "/s/a.ino" } })
            )
        );
        assert_eq!(
            breakpoint(&multiple, LineBase::new(false, true)).1["line"],
            93
        );
        assert_eq!(
            breakpoint(&bare, LineBase::default()).1,
            json!({ "id": 1, "verified": true, "instructionReference": "0x000021ac" })
        );
        assert_eq!(breakpoint(&Tuple::default(), LineBase::default()).0, None);
    }

    /// An empty source group leaves the table, and the other groups are replaced.
    #[test]
    fn the_table_replaces_groups() {
        let mut table = Table::default();
        let source = Group::Source("/s/a.c".to_owned());

        table.replace(source.clone(), vec![1, 2]);
        table.replace(Group::Function, vec![3]);
        assert_eq!(table.numbers(&source), [1, 2]);
        assert_eq!(table.numbers(&Group::Function), [3]);

        table.replace(source.clone(), Vec::new());
        assert!(table.sources.is_empty(), "{table:?}");
        assert!(table.numbers(&Group::Instruction).is_empty(), "{table:?}");
    }
}
