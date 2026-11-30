//! The tools of the scope `control`: halt, resume, step and reset.

use std::time::Duration;

use async_net::TcpStream;
use openocd::client::{Client, ResetMode};
use serde_json::{Value, json};

use super::catalogue::DEFAULT_WAIT_SECONDS;
use super::{Action, select, wrong_action};
use crate::failure::Failure;
use crate::mcp::params::Arguments;

/// Returns the wait of `halt` from the argument `wait_seconds`, or the default wait.
#[must_use]
pub fn wait(arguments: Arguments<'_>) -> Duration {
    Duration::from_secs(
        arguments
            .integer("wait_seconds")
            .unwrap_or(DEFAULT_WAIT_SECONDS),
    )
}

/// Runs the work of the control tool `action` on `client`.
///
/// # Errors
///
/// The [`Failure`] of a command.
pub async fn run(
    action: Action,
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    match action {
        Action::Halt => halt(client, arguments).await,
        Action::Resume => resume(client, arguments).await,
        Action::Step => step(client, arguments).await,
        Action::Reset => reset(client, arguments).await,
        _ => Err(wrong_action(action)),
    }
}

/// Halts a target and waits until it is halted.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn halt(client: &mut Client<TcpStream>, arguments: Arguments<'_>) -> Result<Value, Failure> {
    select(client, arguments.text("target")).await?;
    client.halt(wait(arguments)).await?;

    Ok(done("halt", arguments))
}

/// Resumes a target.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn resume(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    select(client, arguments.text("target")).await?;
    client.resume().await?;

    Ok(done("resume", arguments))
}

/// Runs one instruction on a target.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn step(client: &mut Client<TcpStream>, arguments: Arguments<'_>) -> Result<Value, Failure> {
    select(client, arguments.text("target")).await?;
    client.step().await?;

    Ok(done("step", arguments))
}

/// Resets all targets in the mode of the argument `mode`.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn reset(client: &mut Client<TcpStream>, arguments: Arguments<'_>) -> Result<Value, Failure> {
    let mode = arguments
        .text("mode")
        .and_then(ResetMode::from_name)
        .unwrap_or(ResetMode::Run);
    client.reset(mode).await?;

    Ok(json!({ "action": "reset", "mode": mode.name() }))
}

/// Returns the result of an action on one target. `target` is `null` for the current
/// target.
fn done(action: &str, arguments: Arguments<'_>) -> Value {
    json!({ "action": action, "target": arguments.text("target") })
}
