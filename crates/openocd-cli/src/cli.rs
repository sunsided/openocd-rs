//! The command line of `ocdctl`: the global options, the commands and the session plan.
//!
//! The doc comments of the items here are the help text of the tool.

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgMatches, Args, Parser, Subcommand};

use crate::commands::{discovery, events, flash, rpc, rtt, run_control};
use crate::failure::{Failure, Kind};

/// The environment variable with the address of a running OpenOCD.
pub const ADDRESS_ENV: &str = "OPENOCD_TCL_ADDR";

/// The address of the Tcl port when OpenOCD runs on this computer with its defaults.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1:6666";

/// The exit code table at the end of the help text.
const EXIT_CODES: &str = "\
Exit codes:
    0  success
    1  failure that has no other code
    2  usage error
    3  no connection to OpenOCD, or OpenOCD did not start
    4  OpenOCD ran a command and the command failed
    5  the command did not complete in the permitted time
    6  this OpenOCD does not have a command that the operation needs
  130  interrupted

Session:
  With -f or -c, ocdctl starts its own OpenOCD on a free Tcl port and stops it at the
  end. Without them, it attaches to a running OpenOCD: at --attach, or at the address in
  OPENOCD_TCL_ADDR, or at 127.0.0.1:6666.";

/// Control OpenOCD through its Tcl-RPC interface.
#[derive(Debug, Parser)]
#[command(name = "ocdctl", version, after_help = EXIT_CODES)]
pub struct Cli {
    /// The options that all commands share.
    #[command(flatten)]
    pub options: Options,

    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The options that all commands share.
///
/// The options that describe a session (`-f`, `-c` and `-s`) must be before the name of
/// the command, as with OpenOCD itself. Clap does not keep the sequence of an option that
/// is on both sides of a command name. The other options are global: they can also be
/// after the name of a command.
///
/// The field names are the identifiers of clap. An argument of a command must not have
/// the name of a global field, because it would replace the option in that command.
#[derive(Debug, Args)]
pub struct Options {
    /// Attach to a running OpenOCD at this address of its Tcl port
    ///
    /// Without this option and without -f and -c, the address is the value of the
    /// environment variable `OPENOCD_TCL_ADDR`, or 127.0.0.1:6666. The option cannot be
    /// used together with -f or -c.
    #[arg(long, global = true, value_name = "HOST:PORT")]
    pub attach: Option<String>,

    /// Start OpenOCD with this config script (can be used more than once)
    ///
    /// OpenOCD gets the -f and -c options in the sequence in which they are given here.
    /// Put them before the name of the command.
    #[arg(short = 'f', long = "file", value_name = "SCRIPT")]
    pub files: Vec<PathBuf>,

    /// Start OpenOCD with this command (can be used more than once)
    ///
    /// Put the option before the name of the command.
    #[arg(short = 'c', long = "command", value_name = "COMMAND")]
    pub commands: Vec<String>,

    /// Add a directory to the search path for config scripts (can be used more than once)
    ///
    /// Put the option before the name of the command.
    #[arg(short = 's', long, value_name = "DIR")]
    pub search: Vec<PathBuf>,

    /// The OpenOCD binary to start
    ///
    /// The default is the value of the environment variable OPENOCD, or `openocd` on PATH.
    #[arg(long, global = true, value_name = "PATH")]
    pub openocd: Option<PathBuf>,

    /// Time limit in seconds for the start of OpenOCD, the connection and the command
    ///
    /// The default is 10 seconds. A fraction is permitted, for example 0.5. The command
    /// `halt` gets the time of --wait in addition. The commands `flash` and `rpc` have a
    /// limit only when this option is given. The commands `events` and `rtt stream` have
    /// no limit after the connection is open. After a timeout, OpenOCD can continue to run
    /// the command.
    #[arg(long, global = true, value_name = "SECONDS", value_parser = seconds)]
    pub timeout: Option<Duration>,

    /// Write the result as JSON
    ///
    /// The result is one JSON document on one line of the standard output. An error is
    /// one JSON object on the standard error.
    #[arg(long, global = true)]
    pub json: bool,

    /// Show the log of the OpenOCD that ocdctl started on the standard error
    #[arg(short, long, global = true)]
    pub verbose: bool,
}

/// All commands of the tool.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// The commands that talk to an OpenOCD instance.
    #[command(flatten)]
    Online(Online),

    /// The commands that need no OpenOCD instance.
    #[command(flatten)]
    Offline(Offline),

    /// Serve the tools of ocdctl to an AI agent: an MCP server on stdin and stdout
    ///
    /// The server speaks the Model Context Protocol on the standard input and output. It
    /// keeps one OpenOCD instance for its life and ends at the end of its input. Only the
    /// tools of the scope `inspect` are on by default. Each other scope needs --allow.
    ///
    /// Tcl-RPC has no authentication and no encryption: each process that can connect to
    /// the Tcl port controls the debugger. Keep the port on localhost.
    #[cfg(feature = "mcp")]
    Mcp(crate::mcp::McpArgs),

    /// Debug a target from an editor: a debug adapter on stdin and stdout that drives GDB
    ///
    /// The debug adapter speaks the Debug Adapter Protocol (DAP) with a DAP client, for
    /// example an editor. It starts GDB, connects it to the GDB port of OpenOCD and
    /// translates the requests into GDB/MI commands. The DAP request `launch` starts
    /// OpenOCD with the `openocdArgs` of the debug configuration; `attach` connects to a
    /// running OpenOCD. -f, -c and --attach are not used. Needs GDB 9 or later.
    #[cfg(feature = "dap")]
    Dap(crate::dap::DapArgs),

    /// Show the USB adapters, the targets, the log and RTT in an interactive terminal UI
    ///
    /// The UI attaches to a running OpenOCD, or starts a session with -f and -c. It can
    /// also start a session for a USB adapter and a config script that you select. Press
    /// ? for the keys. Flash and reset ask for a confirmation. At the end, the UI stops
    /// the session that it started.
    #[cfg(feature = "tui")]
    Tui(crate::tui::TuiArgs),
}

/// The commands that talk to an OpenOCD instance.
#[derive(Debug, Subcommand)]
pub enum Online {
    /// Show the version, the adapter, the transport and the targets with their states
    Status,

    /// List the targets with their states
    Targets,

    /// Halt a target and wait until it is halted
    Halt(run_control::HaltArgs),

    /// Resume a target at its current program counter
    Resume(run_control::TargetArgs),

    /// Run one instruction on a halted target
    Step(run_control::TargetArgs),

    /// Reset all targets
    Reset(run_control::ResetArgs),

    /// Write an image file to flash, or list the flash banks
    ///
    /// The write is a destructive operation, and ocdctl asks no question before it.
    /// OpenOCD first resets and halts all targets. Then it erases each flash sector that
    /// the image touches and writes the image. All data in these sectors is lost. Sectors
    /// that the image does not touch keep their contents. `flash banks` does not write.
    Flash(flash::FlashArgs),

    /// List the adapter drivers that this build of OpenOCD has
    Adapters,

    /// List the transports that this build of OpenOCD has
    Transports,

    /// Print the notifications of OpenOCD until interrupted
    ///
    /// Each notification is one line: its type and its value. With --json, each
    /// notification is one JSON document on its own line. The command ends when --count
    /// is reached, when OpenOCD closes the connection or at Ctrl-C.
    Events(events::EventsArgs),

    /// Use RTT, the real-time transfer channels of a target
    #[command(subcommand)]
    Rtt(rtt::RttCommand),

    /// Run one Tcl command in OpenOCD and print its reply
    Rpc(rpc::RpcArgs),

    /// Read peripheral registers by their names in an SVD file and decode their fields
    ///
    /// The command reads memory only. It does not halt the target and does not write.
    /// It skips registers with a readAction and registers without read access.
    #[cfg(feature = "svd")]
    Peripheral(crate::commands::peripheral::PeripheralArgs),
}

/// The commands that need no OpenOCD instance.
#[derive(Debug, Subcommand)]
pub enum Offline {
    /// List the config scripts that OpenOCD can find on this computer
    ///
    /// The command reads the script directories itself and needs no OpenOCD. The search
    /// path is the path of the OpenOCD binary: the -s directories, then the directories
    /// from the environment, then the directories next to the binary. --openocd selects
    /// the binary.
    Configs(discovery::ConfigsArgs),

    /// Print a completion script for a shell on the standard output
    Completions {
        /// The shell that reads the script
        shell: clap_complete::Shell,
    },
}

/// One `-f` or `-c` option. OpenOCD runs them in the sequence of the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A config script (`-f`).
    File(PathBuf),
    /// A command (`-c`).
    Command(String),
}

/// How the tool gets its OpenOCD instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Attach to the OpenOCD instance at this address.
    Attach(String),

    /// Start a session with these steps.
    Spawn(Vec<Step>),
}

impl Plan {
    /// Makes the plan from the parsed command line and, for the attach address, the
    /// environment.
    ///
    /// The options `-f` and `-c` select a session. The environment variable has no effect
    /// then, so that a shell with `OPENOCD_TCL_ADDR` can still start sessions.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] when the command line has `--attach` together with `-f` or `-c`.
    pub fn new(matches: &ArgMatches, attach: Option<&str>) -> Result<Self, Failure> {
        let steps = steps(matches);

        match (attach, steps.is_empty()) {
            (Some(_), false) => Err(Failure::new(
                Kind::Usage,
                "--attach cannot be used together with -f or -c",
            )),
            (Some(address), true) => Ok(Self::Attach(address.to_owned())),
            (None, false) => Ok(Self::Spawn(steps)),
            (None, true) => Ok(Self::Attach(
                env::var(ADDRESS_ENV)
                    .ok()
                    .filter(|address| !address.is_empty())
                    .unwrap_or_else(|| DEFAULT_ADDRESS.to_owned()),
            )),
        }
    }
}

/// Returns the `-f` and `-c` options in the sequence of the command line.
///
/// `matches` is the result for the complete command line. Clap gives each value its
/// position, and the positions of the two options merge into one sequence.
fn steps(matches: &ArgMatches) -> Vec<Step> {
    let mut steps: BTreeMap<usize, Step> = positions::<PathBuf>(matches, "files")
        .map(|(index, script)| (index, Step::File(script)))
        .collect();

    steps.extend(
        positions::<String>(matches, "commands")
            .map(|(index, command)| (index, Step::Command(command))),
    );

    steps.into_values().collect()
}

/// Returns the values of the option `id` with their positions on the command line.
fn positions<T>(matches: &ArgMatches, id: &str) -> impl Iterator<Item = (usize, T)>
where
    T: Clone + Send + Sync + 'static,
{
    let indices = matches.indices_of(id).into_iter().flatten();
    let values = matches.try_get_many::<T>(id).ok().flatten();

    indices.zip(values.into_iter().flatten().cloned())
}

/// Reads a time in seconds, with an optional fraction.
///
/// # Errors
///
/// A text for the user when the value is not a number, is not above zero or is too large.
pub fn seconds(text: &str) -> Result<Duration, String> {
    let refuse = || format!("`{text}` is not a time in seconds above zero");
    let value: f64 = text.parse().map_err(|_| refuse())?;
    let duration = Duration::try_from_secs_f64(value).map_err(|_| refuse())?;

    if duration.is_zero() {
        return Err(refuse());
    }

    Ok(duration)
}

/// Reads a decimal number, or a hexadecimal number with the prefix `0x`.
///
/// # Errors
///
/// A text for the user when the value is not such a number or does not fit in 64 bits.
pub fn number(text: &str) -> Result<u64, String> {
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16),
        None => text.parse(),
    };

    parsed.map_err(|_| format!("`{text}` is not a decimal number or a 0x hexadecimal number"))
}

/// Reads a 32-bit number as [`number`] does: decimal, or hexadecimal with the prefix `0x`.
///
/// # Errors
///
/// A text for the user when the value is not such a number or does not fit in 32 bits.
pub fn number_u32(text: &str) -> Result<u32, String> {
    u32::try_from(number(text)?).map_err(|_| format!("`{text}` does not fit in 32 bits"))
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, FromArgMatches};

    use super::*;

    /// Parses a command line without the program name.
    fn matches(arguments: &[&str]) -> ArgMatches {
        Cli::command()
            .try_get_matches_from(std::iter::once("ocdctl").chain(arguments.iter().copied()))
            .unwrap()
    }

    /// Makes a file step.
    fn file(script: &str) -> Step {
        Step::File(PathBuf::from(script))
    }

    /// Makes a command step.
    fn command(text: &str) -> Step {
        Step::Command(text.to_owned())
    }

    /// The definition of the command line has no conflicts that clap can find.
    #[test]
    fn definition_is_consistent() {
        Cli::command().debug_assert();
    }

    /// Options before the command name keep their sequence.
    #[test]
    fn steps_before_the_command() {
        let matches = matches(&["-f", "a.cfg", "-c", "init", "-f", "b.cfg", "rpc", "x"]);

        assert_eq!(
            steps(&matches),
            [file("a.cfg"), command("init"), file("b.cfg")]
        );
    }

    /// The session options are refused after the command name, where clap would lose
    /// their sequence.
    #[test]
    fn steps_after_the_command_are_refused() {
        for option in ["-f", "-c", "-s"] {
            let result = Cli::command().try_get_matches_from(["ocdctl", "rpc", "x", option, "y"]);

            assert!(result.is_err(), "{option} is accepted after the command");
        }
    }

    /// The other options are accepted on both sides of the command name.
    #[test]
    fn global_options_are_on_both_sides() {
        for arguments in [
            ["--json", "--attach", "h:1", "rpc", "x"],
            ["rpc", "x", "--json", "--attach", "h:1"],
        ] {
            let cli = Cli::from_arg_matches(&matches(&arguments)).unwrap();

            assert!(cli.options.json, "{arguments:?}");
            assert_eq!(cli.options.attach.as_deref(), Some("h:1"), "{arguments:?}");
        }
    }

    /// `-f` or `-c` selects a session, and `--attach` with them is a usage error.
    #[test]
    fn plan_follows_the_options() {
        let spawn = Plan::new(&matches(&["-c", "init", "rpc", "x"]), None).unwrap();
        let attach = Plan::new(&matches(&["rpc", "x"]), Some("host:1")).unwrap();
        let both = Plan::new(&matches(&["-f", "a", "rpc", "x"]), Some("host:1"));

        assert_eq!(spawn, Plan::Spawn(vec![command("init")]));
        assert_eq!(attach, Plan::Attach("host:1".to_owned()));
        assert_eq!(both.unwrap_err().kind, Kind::Usage);
    }

    /// A search directory alone does not select a session.
    #[test]
    fn search_dir_does_not_spawn() {
        let plan = Plan::new(&matches(&["-s", "dir", "rpc", "x"]), Some("h:1"));

        assert_eq!(plan.unwrap(), Plan::Attach("h:1".to_owned()));
    }

    /// Seconds can have a fraction. Zero, negative values and text are refused.
    #[test]
    fn seconds_are_checked() {
        assert_eq!(seconds("2"), Ok(Duration::from_secs(2)));
        assert_eq!(seconds("0.5"), Ok(Duration::from_millis(500)));
        assert!(seconds("0").is_err(), "zero is refused");
        assert!(seconds("-1").is_err(), "a negative time is refused");
        assert!(seconds("soon").is_err(), "text is refused");
    }

    /// Numbers are decimal or hexadecimal.
    #[test]
    fn numbers_have_two_forms() {
        assert_eq!(number("4096"), Ok(4096));
        assert_eq!(number("0x08000000"), Ok(0x0800_0000));
        assert_eq!(number("0X10"), Ok(16));
        assert!(number("ten").is_err(), "text is refused");
        assert!(number("0x").is_err(), "a prefix alone is refused");
        assert_eq!(number_u32("0x8000"), Ok(0x8000));
        assert_eq!(number_u32("4096"), Ok(4096));
        assert_eq!(number_u32("0xffffffff"), Ok(u32::MAX));
        assert!(number_u32("0x100000000").is_err(), "33 bits are refused");
    }

    /// `flash` takes an image or the command `banks`, with the global options on each side.
    #[test]
    fn flash_has_an_image_or_a_command() {
        for arguments in [
            &["flash", "fw.elf", "--verify", "--json"][..],
            &["flash", "--json", "banks"],
            &["flash", "banks", "--json"],
            &["--json", "flash", "banks"],
        ] {
            let cli = Cli::from_arg_matches(&matches(arguments)).unwrap();

            assert!(cli.options.json, "{arguments:?}");
        }
    }
}
