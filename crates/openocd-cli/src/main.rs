//! `ocdctl`: a command line tool that controls OpenOCD through its Tcl-RPC interface.
//!
//! The tool is a thin shell over the crate `openocd`. It parses the command line, gets an
//! OpenOCD instance, runs one command and writes the result.
//!
//! - [`cli`] has the command line and the session plan.
//! - [`instance`] has the OpenOCD instance, attached or started.
//! - [`commands`] has one module for each group of commands.
//! - [`output`] writes results and errors as text or JSON.
//! - [`failure`] has the failure type and the exit codes.
//! - [`interrupt`] handles Ctrl-C.
//! - `mcp` has the MCP server of `ocdctl mcp`, with the feature `mcp`.
//! - `dap` has the debug adapter of `ocdctl dap`, with the feature `dap`.
//! - `tui` has the terminal UI of `ocdctl tui`, with the feature `tui`.
//!
//! # End of the process
//!
//! [`main`] returns the exit code. No code calls `std::process::exit`, so each destructor
//! runs and a session never leaves an OpenOCD process behind. A session is stopped in a
//! clean way after the command, after an error, after a timeout and after Ctrl-C. A second
//! Ctrl-C in that time kills OpenOCD.

#![forbid(unsafe_code)]

mod cli;
mod commands;
#[cfg(feature = "dap")]
mod dap;
mod failure;
mod instance;
mod interrupt;
#[cfg(feature = "mcp")]
mod mcp;
mod output;
#[cfg(feature = "tui")]
mod tui;

use std::io::{self, Write};
use std::process::ExitCode;

use clap::{ArgMatches, CommandFactory, FromArgMatches};
use openocd::process::Port;

use crate::cli::{Cli, Command, Offline, Online, Options, Plan};
use crate::failure::{Failure, Kind};
use crate::instance::{Instance, Setup, limited};
use crate::interrupt::Interrupt;
use crate::output::Output;

/// Parses the command line, runs the command and returns the exit code.
fn main() -> ExitCode {
    let parsed = Cli::command()
        .try_get_matches()
        .and_then(|matches| Cli::from_arg_matches(&matches).map(|cli| (cli, matches)));

    let (cli, matches) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return usage_exit(&error),
    };
    let output = Output::new(cli.options.json);

    match run(&cli, &matches, &output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            output.report(&failure);
            ExitCode::from(failure.kind.exit_code())
        }
    }
}

/// Prints the help text or the usage error of clap and returns the exit code for it.
fn usage_exit(error: &clap::Error) -> ExitCode {
    // Nothing can report a failure of the standard output or the standard error.
    drop(error.print());

    if error.use_stderr() {
        ExitCode::from(Kind::Usage.exit_code())
    } else {
        ExitCode::SUCCESS
    }
}

/// Runs the command of `cli`.
///
/// # Errors
///
/// The [`Failure`] of the command or of the session.
fn run(cli: &Cli, matches: &ArgMatches, output: &Output) -> Result<(), Failure> {
    match &cli.command {
        Command::Offline(Offline::Configs(arguments)) => {
            commands::discovery::configs(arguments, &cli.options, output)
        }
        Command::Offline(Offline::Completions { shell }) => completions(*shell),
        Command::Online(command) => {
            let plan = Plan::new(matches, cli.options.attach.as_deref())?;

            async_io::block_on(Box::pin(online(
                command,
                &plan,
                &setup(&cli.options),
                &cli.options,
                output,
            )))
        }
        #[cfg(feature = "dap")]
        Command::Dap(arguments) => {
            dap_plan(&cli.options)?;

            async_io::block_on(Box::pin(dap::serve(&cli.options, arguments)))
        }
        #[cfg(feature = "mcp")]
        Command::Mcp(arguments) => {
            let plan = Plan::new(matches, cli.options.attach.as_deref())?;

            async_io::block_on(Box::pin(mcp::serve(
                &plan,
                &setup(&cli.options),
                &cli.options,
                arguments,
            )))
        }
        #[cfg(feature = "tui")]
        Command::Tui(arguments) => {
            let plan = Plan::new(matches, cli.options.attach.as_deref())?;

            async_io::block_on(Box::pin(tui::run(
                &plan,
                &setup(&cli.options),
                &cli.options,
                arguments,
            )))
        }
    }
}

/// Checks that the command line has no session options for `dap`.
///
/// The debug adapter gets the OpenOCD instance from the DAP requests `launch` and
/// `attach`, not from `-f`, `-c` and `--attach`. `-s` and `--openocd` apply to `launch`.
///
/// # Errors
///
/// A usage [`Failure`] when `-f`, `-c` or `--attach` is given.
#[cfg(feature = "dap")]
fn dap_plan(options: &Options) -> Result<(), Failure> {
    if options.files.is_empty() && options.commands.is_empty() && options.attach.is_none() {
        return Ok(());
    }

    Err(Failure::new(
        Kind::Usage,
        "dap takes -f, -c and the GDB address from the DAP requests launch and attach",
    ))
}

/// Returns what a session needs besides its steps, from the options of the command line.
fn setup(options: &Options) -> Setup<'_> {
    Setup {
        binary: options.openocd.as_ref(),
        search: &options.search,
        limit: options.timeout.unwrap_or(commands::DEFAULT_LIMIT),
        gdb: Port::Disabled,
    }
}

/// Writes the completion script for `shell` to the standard output.
///
/// # Errors
///
/// A [`Failure`] when the standard output refuses the bytes.
fn completions(shell: clap_complete::Shell) -> Result<(), Failure> {
    let mut command = Cli::command();
    let name = command.get_name().to_owned();
    let mut script = Vec::new();

    // The generator panics on a write error, thus it writes to memory.
    clap_complete::generate(shell, &mut command, name, &mut script);

    let mut out = io::stdout().lock();
    out.write_all(&script)?;
    out.flush()?;

    Ok(())
}

/// Gets the OpenOCD instance, runs `command` and stops the session.
///
/// The session is stopped also when the command fails, when its time limit is over and
/// when a signal arrives.
///
/// # Errors
///
/// The [`Failure`] of the command. When the command is successful, the failure of the stop.
async fn online(
    command: &Online,
    plan: &Plan,
    setup: &Setup<'_>,
    options: &Options,
    output: &Output,
) -> Result<(), Failure> {
    let mut interrupt = Interrupt::install()?;
    let instance = interrupt.guard(Instance::open(plan, setup)).await?;
    let mut log = instance.log(options.verbose || commands::shows_log(command));

    let work = limited(
        commands::time_limit(command, options),
        Box::pin(commands::run(command, &instance, output)),
    );
    let result = interrupt.guard(log.during(work)).await;

    // A second signal drops this future, and the dropped session kills OpenOCD.
    let closed = interrupt.guard(Box::pin(instance.close())).await;
    log.finish().await;

    result.and(closed)
}
