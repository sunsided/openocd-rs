//! The commands of the tool. Each group of commands has its own module.

pub mod discovery;
pub mod events;
pub mod flash;
#[cfg(feature = "svd")]
pub mod peripheral;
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
        #[cfg(feature = "svd")]
        Online::Peripheral(arguments) => peripheral::run(instance, output, arguments).await,
    }
}

/// Returns the time limit for `command`. `None` is no limit.
///
/// A write to flash can take minutes, thus it has a limit only when the user gives one.
/// `rpc` can run each command of OpenOCD, also a long one such as `dump_image`, thus it
/// also has a limit only when the user gives one.
/// `events` and `rtt stream` run until they are interrupted. Their connections keep the
/// time limit of the instance.
#[must_use]
pub fn time_limit(command: &Online, options: &Options) -> Option<Duration> {
    let limit = options.timeout.unwrap_or(DEFAULT_LIMIT);

    match command {
        Online::Flash(arguments) if arguments.writes() => options.timeout,
        Online::Rpc(_) => options.timeout,
        Online::Events(_) | Online::Rtt(rtt::RttCommand::Stream(_)) => None,
        // The wait for the halt is extra time, so that `--wait` alone is sufficient.
        Online::Halt(arguments) => Some(limit.saturating_add(arguments.wait)),
        _ => Some(limit),
    }
}

/// Reports if `command` shows the log of a session also without `--verbose`.
///
/// The log of OpenOCD is the only progress report of a write to flash.
#[must_use]
pub const fn shows_log(command: &Online) -> bool {
    matches!(command, Online::Flash(arguments) if arguments.writes())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::{Cli, Command};

    /// Returns the time limit for a command line.
    fn limit_of(arguments: &[&str]) -> Option<Duration> {
        let cli = Cli::parse_from([&["ocdctl"], arguments].concat());
        let Command::Online(command) = &cli.command else {
            panic!("{arguments:?} is not a command for an instance");
        };

        time_limit(command, &cli.options)
    }

    /// Each command has the limit that its work needs.
    #[test]
    fn limits_follow_the_command() {
        let seconds = Duration::from_secs;

        assert_eq!(limit_of(&["status"]), Some(DEFAULT_LIMIT));
        assert_eq!(limit_of(&["--timeout", "3", "status"]), Some(seconds(3)));
        assert_eq!(limit_of(&["halt", "--wait", "60"]), Some(seconds(70)));
        assert_eq!(limit_of(&["flash", "fw.elf"]), None);
        assert_eq!(
            limit_of(&["flash", "fw.elf", "--timeout", "90"]),
            Some(seconds(90))
        );
        assert_eq!(limit_of(&["flash", "banks"]), Some(DEFAULT_LIMIT));
        assert_eq!(limit_of(&["events"]), None);
        assert_eq!(limit_of(&["rtt", "stream", "9090"]), None);
        assert_eq!(limit_of(&["rtt", "channels"]), Some(DEFAULT_LIMIT));
        assert_eq!(limit_of(&["rpc", "version"]), None);
        assert_eq!(
            limit_of(&["rpc", "version", "--timeout", "300"]),
            Some(seconds(300))
        );
    }
}
