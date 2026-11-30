//! The commands of the tool. Each group of commands has its own module.

pub mod rpc;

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
        Online::Rpc(arguments) => rpc::run(instance, output, arguments).await,
    }
}
