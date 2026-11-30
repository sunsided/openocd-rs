//! The commands of the tool. Each group of commands has its own module.

pub mod rpc;
pub mod run_control;

use std::time::Duration;

use crate::cli::Online;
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
        Online::Rpc(arguments) => rpc::run(instance, output, arguments).await,
    }
}
