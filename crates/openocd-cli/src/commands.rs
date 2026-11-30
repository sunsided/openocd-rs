//! The commands of the tool. Each group of commands has its own module.

pub mod discovery;
pub mod events;
pub mod flash;
pub mod rpc;
pub mod rtt;
pub mod run_control;

use std::time::Duration;

use crate::cli::{Online, Options};
use crate::failure::Failure;
use crate::instance::Instance;
use crate::output::Output;

/// The time limit of a command when the user gives none.
pub const DEFAULT_LIMIT: Duration = Duration::from_secs(10);

/// Runs one command against `instance` and writes its result to `output`.
///
/// # Errors
///
/// The [`Failure`] of the command.
pub async fn run(command: &Online, instance: &Instance, output: &Output) -> Result<(), Failure> {
    match command {
        Online::Status => run_control::status(instance, output).await,
        Online::Targets => run_control::targets(instance, output).await,
        Online::Halt(arguments) => run_control::halt(instance, output, arguments).await,
        Online::Resume(arguments) => run_control::resume(instance, output, arguments).await,
        Online::Step(arguments) => run_control::step(instance, output, arguments).await,
        Online::Reset(arguments) => run_control::reset(instance, output, arguments).await,
        Online::Flash(arguments) => flash::run(instance, output, arguments).await,
        Online::Adapters => discovery::adapters(instance, output).await,
        Online::Transports => discovery::transports(instance, output).await,
        Online::Events(arguments) => events::run(instance, output, arguments).await,
        Online::Rtt(command) => rtt::run(instance, output, command).await,
        Online::Rpc(arguments) => rpc::run(instance, output, arguments).await,
    }
}

/// Returns the time limit for `command`. `None` is no limit.
///
/// A write to flash can take minutes, thus it has a limit only when the user gives one.
/// `events` and `rtt stream` run until they are interrupted. Their connections keep the
/// time limit of the instance.
#[must_use]
pub fn time_limit(command: &Online, options: &Options) -> Option<Duration> {
    match command {
        Online::Flash(arguments) if arguments.writes() => options.timeout,
        Online::Events(_) | Online::Rtt(rtt::RttCommand::Stream(_)) => None,
        _ => Some(options.timeout.unwrap_or(DEFAULT_LIMIT)),
    }
}

/// Reports if `command` shows the log of a session also without `--verbose`.
///
/// The log of OpenOCD is the only progress report of a write to flash.
#[must_use]
pub const fn shows_log(command: &Online) -> bool {
    matches!(command, Online::Flash(arguments) if arguments.writes())
}
