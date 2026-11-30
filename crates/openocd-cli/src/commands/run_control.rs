//! The run-control commands: `status`, `targets`, `halt`, `resume`, `step` and `reset`.

use std::io::{self, Write};
use std::time::Duration;

use async_net::TcpStream;
use clap::{Args, ValueEnum};
use openocd::client::{self, Client, Endian, ResetMode};
use serde::Serialize;

use crate::cli::seconds;
use crate::failure::{Failure, Kind};
use crate::instance::Instance;
use crate::output::{Done, Output, Render, table};

/// The arguments of a command that acts on one target.
#[derive(Debug, Args)]
pub struct TargetArgs {
    /// The target to act on
    ///
    /// The default is the current target of OpenOCD, which is the last target of its
    /// config scripts.
    #[arg(long, value_name = "NAME")]
    pub target: Option<String>,
}

/// The arguments of `halt`.
#[derive(Debug, Args)]
pub struct HaltArgs {
    /// The target to halt.
    #[command(flatten)]
    pub target: TargetArgs,

    /// Time in seconds that OpenOCD waits until the target is halted
    #[arg(long, value_name = "SECONDS", default_value = "5", value_parser = seconds)]
    pub wait: Duration,
}

/// The arguments of `reset`.
#[derive(Debug, Args)]
pub struct ResetArgs {
    /// What the targets do after the reset
    #[arg(value_enum, default_value_t = Mode::Run)]
    pub mode: Mode,
}

/// The reset mode on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Mode {
    /// The targets run after the reset
    Run,
    /// The targets halt directly after the reset
    Halt,
    /// The targets halt, then OpenOCD runs their `reset-init` events
    Init,
}

impl From<Mode> for ResetMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Run => Self::Run,
            Mode::Halt => Self::Halt,
            Mode::Init => Self::Init,
        }
    }
}

/// One target in the output of `status` and `targets`.
#[derive(Debug, Serialize)]
struct TargetRow {
    /// The name of the target.
    name: String,
    /// The target state, as OpenOCD names it.
    state: String,
    /// The target type, for example `cortex_m`.
    #[serde(rename = "type")]
    target_type: String,
    /// The byte order: `little` or `big`.
    endian: &'static str,
    /// `true` for the current target of the connection.
    current: bool,
}

/// The result of `targets`.
#[derive(Debug, Serialize)]
pub struct TargetList {
    /// The targets, in the sequence of their creation.
    targets: Vec<TargetRow>,
}

impl Render for TargetList {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        render_targets(out, &self.targets)
    }
}

/// The result of `status`.
#[derive(Debug, Serialize)]
pub struct Status {
    /// The version line of OpenOCD.
    version: String,
    /// The adapter driver. `None` when OpenOCD does not tell it.
    adapter: Option<String>,
    /// The transport. `None` when OpenOCD does not tell it.
    transport: Option<String>,
    /// The targets, in the sequence of their creation.
    targets: Vec<TargetRow>,
}

impl Render for Status {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        let unknown = || "unknown".to_owned();

        writeln!(out, "version    {}", self.version)?;
        writeln!(
            out,
            "adapter    {}",
            self.adapter.clone().unwrap_or_else(unknown)
        )?;
        writeln!(
            out,
            "transport  {}",
            self.transport.clone().unwrap_or_else(unknown)
        )?;
        writeln!(out)?;

        render_targets(out, &self.targets)
    }
}

/// Writes the table of targets, or one line when there is no target.
fn render_targets(out: &mut dyn Write, targets: &[TargetRow]) -> io::Result<()> {
    if targets.is_empty() {
        return writeln!(out, "no targets");
    }

    let rows: Vec<Vec<String>> = targets
        .iter()
        .map(|target| {
            vec![
                target.name.clone(),
                target.state.clone(),
                target.target_type.clone(),
                target.endian.to_owned(),
                if target.current { "*" } else { "" }.to_owned(),
            ]
        })
        .collect();

    table(
        out,
        &["TARGET", "STATE", "TYPE", "ENDIAN", "CURRENT"],
        &rows,
    )
}

/// Shows the version, the adapter, the transport and the targets.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn status(instance: &Instance, output: &Output) -> Result<(), Failure> {
    let mut client = instance.client().await?;

    output.emit(&read_status(&mut client).await?)
}

/// Asks OpenOCD for the version, the adapter, the transport and the targets.
///
/// # Errors
///
/// The [`Failure`] of a command.
pub async fn read_status(client: &mut Client<TcpStream>) -> Result<Status, Failure> {
    Ok(Status {
        version: client.version().await?.trim().to_owned(),
        adapter: optional(client.adapter_name().await)?,
        transport: optional(client.transport().await)?,
        targets: target_rows(client).await?,
    })
}

/// Lists the targets with their states.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn targets(instance: &Instance, output: &Output) -> Result<(), Failure> {
    let mut client = instance.client().await?;

    output.emit(&read_targets(&mut client).await?)
}

/// Asks OpenOCD for each target and its state, type and byte order.
///
/// # Errors
///
/// The [`Failure`] of a command.
pub async fn read_targets(client: &mut Client<TcpStream>) -> Result<TargetList, Failure> {
    Ok(TargetList {
        targets: target_rows(client).await?,
    })
}

/// Halts a target and waits until it is halted.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn halt(
    instance: &Instance,
    output: &Output,
    arguments: &HaltArgs,
) -> Result<(), Failure> {
    let mut client = selected(instance, &arguments.target).await?;
    client.halt(arguments.wait).await?;

    output.emit(&Done { action: "halt" })
}

/// Resumes a target.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn resume(
    instance: &Instance,
    output: &Output,
    arguments: &TargetArgs,
) -> Result<(), Failure> {
    let mut client = selected(instance, arguments).await?;
    client.resume().await?;

    output.emit(&Done { action: "resume" })
}

/// Runs one instruction on a target.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn step(
    instance: &Instance,
    output: &Output,
    arguments: &TargetArgs,
) -> Result<(), Failure> {
    let mut client = selected(instance, arguments).await?;
    client.step().await?;

    output.emit(&Done { action: "step" })
}

/// Resets all targets.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
pub async fn reset(
    instance: &Instance,
    output: &Output,
    arguments: &ResetArgs,
) -> Result<(), Failure> {
    let mut client = instance.client().await?;
    client.reset(arguments.mode.into()).await?;

    output.emit(&Done { action: "reset" })
}

/// Opens a command connection and makes the target of `arguments` its current target.
///
/// # Errors
///
/// The [`Failure`] of the connection, and a command failure when OpenOCD does not know
/// the target.
async fn selected(
    instance: &Instance,
    arguments: &TargetArgs,
) -> Result<Client<TcpStream>, Failure> {
    let mut client = instance.client().await?;

    if let Some(name) = &arguments.target {
        client.select_target(name).await?;
    }

    Ok(client)
}

/// Asks OpenOCD for each target and its state, type and byte order.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn target_rows(client: &mut Client<TcpStream>) -> Result<Vec<TargetRow>, Failure> {
    let current = client.current_target().await?;
    let mut rows = Vec::new();

    for name in client.target_names().await? {
        let state = client.target_state(&name).await?;
        let properties = client.target_properties(&name).await?;

        rows.push(TargetRow {
            current: current.as_deref() == Some(name.as_str()),
            state: state.name().to_owned(),
            target_type: properties.target_type,
            endian: match properties.endian {
                Endian::Little => "little",
                Endian::Big => "big",
            },
            name,
        });
    }

    Ok(rows)
}

/// Changes a command error into `None`, for a value that `status` can go without.
///
/// # Errors
///
/// Each [`Failure`] that is not a command error, for example a lost connection.
fn optional(result: Result<String, client::Error>) -> Result<Option<String>, Failure> {
    match result.map_err(Failure::from) {
        Ok(value) => Ok(Some(value).filter(|value| !value.is_empty())),
        Err(failure) if failure.kind == Kind::Command => Ok(None),
        Err(failure) => Err(failure),
    }
}

#[cfg(test)]
mod tests {
    use openocd::tcl;

    use super::*;

    /// Makes a row for a target that is halted.
    fn row(name: &str, current: bool) -> TargetRow {
        TargetRow {
            name: name.to_owned(),
            state: "halted".to_owned(),
            target_type: "cortex_m".to_owned(),
            endian: "little",
            current,
        }
    }

    /// Renders a value as text.
    fn text(value: &impl Render) -> String {
        let mut out = Vec::new();
        value.render(&mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    /// The status text has the three facts, an empty line and the table of targets.
    #[test]
    fn status_text_has_facts_and_targets() {
        let status = Status {
            version: "Open On-Chip Debugger 0.12.0".to_owned(),
            adapter: Some("dummy".to_owned()),
            transport: None,
            targets: vec![row("a.cpu", false), row("b.cpu", true)],
        };

        assert_eq!(
            text(&status),
            "version    Open On-Chip Debugger 0.12.0\n\
             adapter    dummy\n\
             transport  unknown\n\
             \n\
             TARGET  STATE   TYPE      ENDIAN  CURRENT\n\
             a.cpu   halted  cortex_m  little\n\
             b.cpu   halted  cortex_m  little  *\n"
        );
    }

    /// An instance without a target gives one line and no table header.
    #[test]
    fn no_targets_is_one_line() {
        assert_eq!(text(&TargetList { targets: vec![] }), "no targets\n");
    }

    /// A command error and an empty text are `None`. A lost connection stays an error.
    #[test]
    fn optional_keeps_connection_errors() {
        let failed = optional(Err(client::Error::NoDetail { code: -4 }));
        let empty = optional(Ok(String::new()));
        let value = optional(Ok("jtag".to_owned()));
        let lost = optional(Err(client::Error::Tcl(tcl::Error::Disconnected)));

        assert_eq!(failed.unwrap(), None);
        assert_eq!(empty.unwrap(), None);
        assert_eq!(value.unwrap().as_deref(), Some("jtag"));
        assert_eq!(lost.unwrap_err().kind, Kind::Connect);
    }
}
