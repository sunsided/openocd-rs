//! Helpers that run the `ocdctl` binary and find the stand-in for OpenOCD.

use std::env;
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The path of the tool. Cargo builds it before it builds this test.
const OCDCTL: &str = env!("CARGO_BIN_EXE_ocdctl");

/// The time that a step on a busy CI machine can use before a test fails.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// The environment variables that change what the tool does. Each test starts without
/// them, so that the environment of the developer or of the CI job has no effect.
const CLEARED: [&str; 3] = ["OPENOCD_TCL_ADDR", "OPENOCD", "OPENOCD_SCRIPTS"];

/// What one run of the tool gave.
#[derive(Debug)]
pub struct Run {
    /// The exit code. `-1` when a signal ended the process.
    pub code: i32,
    /// The text on the standard output.
    pub stdout: String,
    /// The text on the standard error.
    pub stderr: String,
}

impl Run {
    /// Reads the standard output as one JSON document.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).expect(&self.stdout)
    }

    /// Reads the standard error as one JSON error object and returns its `error` value.
    pub fn error(&self) -> Value {
        let document: Value = serde_json::from_str(&self.stderr).expect(&self.stderr);

        document["error"].clone()
    }
}

/// Returns a command for the tool with a clean environment and no standard input.
pub fn command() -> Command {
    let mut command = Command::new(OCDCTL);
    command.stdin(Stdio::null());

    for name in CLEARED {
        command.env_remove(name);
    }

    command
}

/// Runs the tool with `arguments` and waits for its end.
pub fn ocdctl(arguments: &[&str]) -> Run {
    finish(command().args(arguments))
}

/// Runs `command` and waits for its end.
pub fn finish(command: &mut Command) -> Run {
    let output = command.output().unwrap();

    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// Returns the path of the stand-in for OpenOCD, the binary of the package `fake-openocd`.
///
/// Cargo gives the path of a binary only to the tests of the package that owns it. This
/// test thus looks next to the `ocdctl` binary, where Cargo puts each binary of the
/// workspace. A run with `--workspace` builds the stand-in, because the tests of
/// `fake-openocd` need it.
pub fn fake_openocd() -> PathBuf {
    helper("fake-openocd")
}

/// Returns the path of the stand-in for GDB, the second binary of `fake-openocd`.
pub fn fake_gdb() -> PathBuf {
    helper("fake-gdb")
}

/// Returns the path of the helper binary `name` of the package `fake-openocd`, next to
/// the `ocdctl` binary.
fn helper(name: &str) -> PathBuf {
    let name = format!("{name}{}", env::consts::EXE_SUFFIX);
    let path = Path::new(OCDCTL).with_file_name(name);

    assert!(
        path.is_file(),
        "{} does not exist: run the tests with `--workspace`, or run `cargo build -p fake-openocd` first",
        path.display()
    );

    path
}

/// Returns a command for the tool that starts the stand-in as its OpenOCD.
pub fn with_fake() -> Command {
    let mut command = command();
    command.arg("--openocd").arg(fake_openocd());

    command
}

/// Reports if a process accepts connections on `port` of localhost.
pub fn accepts(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Waits until `condition` holds. Panics when it does not hold after [`PATIENCE`].
pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();

    while !condition() {
        assert!(start.elapsed() < PATIENCE, "timeout: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Finds the Tcl port in the log of a session that the tool wrote with `-v`.
pub fn tcl_port(log: &str) -> u16 {
    let (_, rest) = log
        .split_once("Listening on port ")
        .unwrap_or_else(|| panic!("no port line in: {log}"));
    let (port, _) = rest.split_once(' ').unwrap();

    port.parse().expect(port)
}
