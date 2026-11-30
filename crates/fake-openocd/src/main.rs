//! A stand-in for the OpenOCD binary, for the lifecycle tests of `openocd::process`.
//!
//! The program does what a session sees of OpenOCD, and nothing more:
//!
//! - `--version` writes a version line to the standard error.
//! - Without it, the program writes the version line, opens the ports that the `-c`
//!   port commands select, writes the `Listening on port N for X connections` lines and
//!   serves Tcl-RPC frames on the Tcl port. See [`server`] for the commands.
//!
//! The environment variable `FAKE_OPENOCD` selects failure cases. It holds words with
//! commas between them:
//!
//! | Word | Effect |
//! |---|---|
//! | `exit-early` | writes an error line and ends with exit code 3 before it opens a port |
//! | `never-ready` | does not open the Tcl port and does not end |
//! | `ignore-shutdown` | replies to `shutdown` but does not end |
//! | `ignore-terminate` | does not end on `SIGTERM` (Unix) |
//! | `flood` | writes many lines to both output pipes before it opens a port |

#![forbid(unsafe_code)]

mod server;

use std::env;
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::process::ExitCode;
use std::thread;

/// The version line. The suffix shows that this is not an upstream release.
const VERSION: &str = "Open On-Chip Debugger 0.12.0+fake (stand-in)";

/// The name of the environment variable that selects failure cases.
const BEHAVIOUR: &str = "FAKE_OPENOCD";

/// The number of lines that the word `flood` writes to each output pipe.
///
/// The text is much larger than the buffer of a pipe. The program thus blocks if nobody
/// reads the pipes.
const FLOOD_LINES: u32 = 20_000;

/// The failure cases that the environment selects.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one independent switch from the environment"
)]
struct Behaviour {
    /// End with an error before a port opens.
    exit_early: bool,
    /// Do not open the Tcl port and do not end.
    never_ready: bool,
    /// Do not end on the command `shutdown`.
    ignore_shutdown: bool,
    /// Do not end on `SIGTERM`.
    ignore_terminate: bool,
    /// Write many lines to both output pipes at the start.
    flood: bool,
}

impl Behaviour {
    /// Reads the failure cases from the environment.
    fn from_environment() -> Self {
        let words = env::var(BEHAVIOUR).unwrap_or_default();
        let has = |word: &str| words.split(',').any(|candidate| candidate == word);

        Self {
            exit_early: has("exit-early"),
            never_ready: has("never-ready"),
            ignore_shutdown: has("ignore-shutdown"),
            ignore_terminate: has("ignore-terminate"),
            flood: has("flood"),
        }
    }
}

/// Selects the role of the process from its arguments: version text, descendant or
/// OpenOCD instance.
fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let has = |option: &str| arguments.iter().any(|argument| argument == option);

    if has("--version") {
        eprintln!("{VERSION}");
        return ExitCode::SUCCESS;
    }

    if has("--linger") {
        return linger();
    }

    run(arguments, &Behaviour::from_environment())
}

/// Plays an OpenOCD instance until a command or a signal ends the process.
fn run(arguments: Vec<String>, behaviour: &Behaviour) -> ExitCode {
    eprintln!("{VERSION}");

    if behaviour.flood {
        flood();
    }

    if behaviour.exit_early {
        eprintln!("Error: Debug Adapter has to be specified, see \"adapter driver\" command");
        return ExitCode::from(3);
    }

    if behaviour.never_ready {
        // The other ports show a test that this process still exists.
        let _ports = (
            open_port(&arguments, "telnet", "disabled"),
            open_port(&arguments, "gdb", "disabled"),
        );
        sleep_forever();
    }

    // The handler must stay registered for the life of the process.
    let _terminate_handler = behaviour.ignore_terminate.then(ignore_terminate);

    let tcl = match open_port(&arguments, "tcl", "0") {
        Ok(Some(listener)) => listener,
        Ok(None) => sleep_forever(),
        Err(code) => return code,
    };
    let (Ok(_telnet), Ok(_gdb)) = (
        open_port(&arguments, "telnet", "disabled"),
        open_port(&arguments, "gdb", "disabled"),
    ) else {
        return ExitCode::FAILURE;
    };

    server::serve(&tcl, arguments, behaviour.ignore_shutdown);

    ExitCode::FAILURE
}

/// Opens the port of one interface as the last `-c "<name>_port <value>"` argument says.
///
/// Writes the same log lines as OpenOCD. Returns `None` for the value `disabled`.
///
/// # Errors
///
/// The exit code of the process when the port cannot be bound or the value is not a port.
fn open_port(
    arguments: &[String],
    name: &str,
    default: &str,
) -> Result<Option<TcpListener>, ExitCode> {
    let command = format!("{name}_port ");
    let value = arguments
        .iter()
        .rev()
        .find_map(|argument| argument.strip_prefix(&command))
        .unwrap_or(default);

    if value == "disabled" {
        eprintln!("Info : {name} server disabled");
        return Ok(None);
    }

    let Ok(port) = value.parse::<u16>() else {
        eprintln!("Error: {value} is not a port");
        return Err(ExitCode::FAILURE);
    };

    match bind(port) {
        Ok((listener, port)) => {
            eprintln!("Info : Listening on port {port} for {name} connections");
            Ok(Some(listener))
        }
        Err(error) => {
            eprintln!("Error: couldn't bind {name} to socket on port {port}: {error}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// Binds a port on localhost and returns the listener with the real port number.
///
/// # Errors
///
/// The error of the operating system, for example when the port is in use.
fn bind(port: u16) -> io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = listener.local_addr()?.port();

    Ok((listener, port))
}

/// Writes many lines to the standard output and then to the standard error.
fn flood() {
    write_flood(&mut io::stdout().lock());
    write_flood(&mut io::stderr().lock());
}

/// Writes [`FLOOD_LINES`] lines to `pipe`. Stops at the first failure.
fn write_flood(pipe: &mut impl Write) {
    for index in 0..FLOOD_LINES {
        let line = writeln!(
            pipe,
            "Debug: {index} flood line that fills the pipe when nobody reads it, again and again"
        );

        if line.is_err() {
            return;
        }
    }
}

/// Blocks the thread and never returns.
fn sleep_forever() -> ! {
    loop {
        thread::park();
    }
}

/// Installs a handler for `SIGTERM`, so that the signal does not end the process.
///
/// Returns the registration. The handler is removed when the registration is dropped.
#[cfg(unix)]
fn ignore_terminate() -> Option<async_signal::Signals> {
    async_signal::Signals::new([async_signal::Signal::Term]).ok()
}

/// Does nothing: this platform has no `SIGTERM`.
#[cfg(not(unix))]
fn ignore_terminate() {}

/// Plays a descendant of OpenOCD that never ends by itself.
///
/// The process opens a port, writes the port number as one line to the standard output
/// and then accepts connections for ever. A test sees through the port if the process
/// still exists.
fn linger() -> ExitCode {
    let Ok((listener, port)) = bind(0) else {
        return ExitCode::FAILURE;
    };

    println!("{port}");

    if io::stdout().flush().is_err() {
        return ExitCode::FAILURE;
    }

    for connection in listener.incoming() {
        drop(connection);
    }

    ExitCode::FAILURE
}
