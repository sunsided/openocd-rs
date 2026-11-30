//! The tools of the server: their definitions, the scope filter and the calls.
//!
//! [`catalogue::TOOLS`] has the definitions. Each tool uses the typed methods of
//! [`openocd::client::Client`]. Only the tool `rpc` of the scope
//! [`Scope::RawCommand`] sends Tcl that the caller wrote.

pub mod catalogue;
mod control;
mod inspect;
mod write;

use std::time::Duration;

use async_net::TcpStream;
use openocd::client::Client;
use serde_json::{Map, Value, json};

use crate::cli::Options;
use crate::commands::DEFAULT_LIMIT;
use crate::failure::{Failure, Kind};
use crate::instance::{Instance, limited};

use super::params::{Arguments, Param, input_schema};
use super::scope::{Scope, Scopes};

/// The work that a tool does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The version line of OpenOCD.
    Version,
    /// The version, the adapter, the transport and the targets.
    Status,
    /// The targets with their states.
    Targets,
    /// The state of one target.
    TargetState,
    /// Read target memory.
    ReadMemory,
    /// Read registers.
    ReadRegisters,
    /// The flash banks.
    FlashBanks,
    /// The adapter drivers of the OpenOCD build.
    Adapters,
    /// The transports of the OpenOCD build.
    Transports,
    /// The config scripts on this computer. Needs no OpenOCD.
    Configs,
    /// The capabilities of the OpenOCD instance.
    Capabilities,
    /// Halt a target.
    Halt,
    /// Resume a target.
    Resume,
    /// Run one instruction.
    Step,
    /// Reset all targets.
    Reset,
    /// Write target memory.
    WriteMemory,
    /// Write a register.
    WriteRegister,
    /// Write an image to flash.
    Program,
    /// Run one Tcl command.
    Rpc,
}

/// The definition of one tool.
#[derive(Debug)]
pub struct Tool {
    /// The name in `tools/list` and `tools/call`. Unique.
    pub name: &'static str,

    /// The scope that must be on for the tool to exist.
    pub scope: Scope,

    /// The text for the language model. It states the side effects.
    pub description: &'static str,

    /// The parameters.
    pub params: &'static [Param],

    /// The work of the tool.
    pub action: Action,
}

impl Tool {
    /// Returns the definition of the tool for `tools/list`.
    #[must_use]
    pub fn definition(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": input_schema(self.params),
            "annotations": {
                "readOnlyHint": self.scope == Scope::Inspect,
                "destructiveHint": matches!(
                    self.scope,
                    Scope::MemoryWrite | Scope::Flash | Scope::RawCommand
                ),
                "openWorldHint": false,
            },
        })
    }
}

/// What a call needs besides its arguments.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The OpenOCD instance for the life of the server.
    pub instance: &'a Instance,

    /// The options of the command line: the time limit and the search path.
    pub options: &'a Options,
}

/// Returns the tools of the scopes that are on, in the sequence of the catalogue.
pub fn listed(scopes: &Scopes) -> impl Iterator<Item = &'static Tool> + '_ {
    catalogue::TOOLS
        .iter()
        .filter(|tool| scopes.contains(tool.scope))
}

/// Returns the tool `name`. `None` for an unknown tool and for a tool of a scope that is
/// off: the server treats the two in the same way.
#[must_use]
pub fn find(name: &str, scopes: &Scopes) -> Option<&'static Tool> {
    listed(scopes).find(|tool| tool.name == name)
}

/// Checks the arguments, runs the tool in its time limit and returns its result.
///
/// The result is a JSON object.
///
/// # Errors
///
/// A usage [`Failure`] for arguments that the tool refuses. Nothing is sent then. The
/// [`Failure`] of the connection or of a command.
pub async fn call(
    tool: &Tool,
    values: &Map<String, Value>,
    context: Context<'_>,
) -> Result<Value, Failure> {
    let arguments = Arguments::check(values, tool.params)?;

    if tool.action == Action::Configs {
        return inspect::configs(arguments, context.options);
    }

    let work = async {
        let mut client = context.instance.client().await?;
        run(tool.action, &mut client, arguments).await
    };

    limited(time_limit(tool.action, arguments, context.options), work).await
}

/// Returns the time limit of a call. `None` is no limit.
///
/// As with the command line: a write to flash and `rpc` have a limit only when
/// `--timeout` is given, and `halt` gets its wait time in addition.
fn time_limit(action: Action, arguments: Arguments<'_>, options: &Options) -> Option<Duration> {
    let limit = options.timeout.unwrap_or(DEFAULT_LIMIT);

    match action {
        Action::Program | Action::Rpc => options.timeout,
        Action::Halt => Some(limit.saturating_add(control::wait(arguments))),
        _ => Some(limit),
    }
}

/// Runs the work of `action` on `client`.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn run(
    action: Action,
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    match action {
        Action::Halt | Action::Resume | Action::Step | Action::Reset => {
            control::run(action, client, arguments).await
        }
        Action::WriteMemory | Action::WriteRegister | Action::Program | Action::Rpc => {
            write::run(action, client, arguments).await
        }
        _ => inspect::run(action, client, arguments).await,
    }
}

/// Returns the failure for an action that a module of tools does not have.
///
/// The dispatch in [`run`] and [`call`] makes this impossible.
fn wrong_action(action: Action) -> Failure {
    Failure::new(Kind::Other, format!("no tool runs {action:?} here"))
}

/// Makes the target `name` the current target of the connection, when it is given.
///
/// # Errors
///
/// A command [`Failure`] when OpenOCD does not know the target.
async fn select(client: &mut Client<TcpStream>, name: Option<&str>) -> Result<(), Failure> {
    if let Some(name) = name {
        client.select_target(name).await?;
    }

    Ok(())
}

/// Converts a result of the command line into a JSON object.
///
/// # Errors
///
/// A [`Failure`] when the value has no JSON form. The result types always have one.
fn to_json(value: &impl serde::Serialize) -> Result<Value, Failure> {
    serde_json::to_value(value).map_err(|source| Failure::new(Kind::Other, source.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names are unique and follow the rules of the specification for tool names.
    #[test]
    fn names_are_unique_and_valid() {
        let mut names: Vec<&str> = catalogue::TOOLS.iter().map(|tool| tool.name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();

        assert_eq!(names.len(), count, "two tools have one name");
        for name in names {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')),
                "{name}"
            );
        }
    }

    /// Each scope has a tool, and the default set lists only the tools of `inspect`.
    #[test]
    fn listing_follows_the_scopes() {
        let default = Scopes::new(&[]);
        let all = Scopes::new(&[
            Scope::Control,
            Scope::MemoryWrite,
            Scope::Flash,
            Scope::RawCommand,
        ]);

        assert!(listed(&default).all(|tool| tool.scope == Scope::Inspect));
        assert_eq!(listed(&all).count(), catalogue::TOOLS.len());
        assert!(
            find("version", &default).is_some(),
            "an inspect tool is absent"
        );

        for (name, scope) in [
            ("halt", Scope::Control),
            ("write_memory", Scope::MemoryWrite),
            ("program", Scope::Flash),
            ("rpc", Scope::RawCommand),
        ] {
            assert!(find(name, &default).is_none(), "{name} is on by default");
            assert!(
                find(name, &Scopes::new(&[scope])).is_some(),
                "{name} is absent"
            );
        }

        assert!(
            find("no_such_tool", &all).is_none(),
            "an unknown tool exists"
        );
    }

    /// The definition has the schema of the parameters and the hints of the scope.
    #[test]
    fn definitions_have_schemas_and_hints() {
        for tool in catalogue::TOOLS {
            let definition = tool.definition();

            assert_eq!(definition["name"], tool.name);
            assert_eq!(definition["inputSchema"]["type"], "object", "{}", tool.name);
            assert!(!tool.description.is_empty(), "{}", tool.name);
            assert_eq!(
                definition["annotations"]["readOnlyHint"],
                tool.scope == Scope::Inspect,
                "{}",
                tool.name
            );
        }
    }

    /// The limit of the command line applies, `halt` adds its wait, and `program` and
    /// `rpc` have a limit only with `--timeout`.
    #[test]
    fn time_limits_follow_the_command_line() {
        use clap::Parser;

        let options = crate::cli::Cli::parse_from(["ocdctl", "status"]).options;
        let empty = Map::new();
        let none = Arguments::check(&empty, &[]).unwrap();
        let wait = json!({ "wait_seconds": 3 });
        let halt = Arguments::check(wait.as_object().unwrap(), catalogue::HALT_PARAMS).unwrap();

        assert_eq!(
            time_limit(Action::Version, none, &options),
            Some(DEFAULT_LIMIT)
        );
        assert_eq!(time_limit(Action::Program, none, &options), None);
        assert_eq!(time_limit(Action::Rpc, none, &options), None);
        assert_eq!(
            time_limit(Action::Halt, halt, &options),
            Some(DEFAULT_LIMIT.saturating_add(Duration::from_secs(3)))
        );
    }
}
