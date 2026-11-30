//! Tests against a real OpenOCD. They are ignored by default.
//!
//! The session tests start `openocd` themselves with the dummy adapter. They use the binary
//! in the environment variable `OPENOCD`, or `openocd` on `PATH`. The attach tests need an
//! OpenOCD that runs already:
//!
//! ```sh
//! openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
//! ```
//!
//! No test here sends `halt`, `resume`, `step` or `reset`: `resume` on a `testee` target
//! ends OpenOCD 0.12.0 with a crash.

use std::process::Command;

use super::tool::{Run, finish};

/// The command that selects the dummy adapter, which needs no hardware.
const DUMMY: &str = "adapter driver dummy";

/// Runs `ocdctl` with the environment of the test process, so that `OPENOCD` and
/// `OPENOCD_TCL_ADDR` have their effect.
fn live(arguments: &[&str]) -> Run {
    finish(Command::new(env!("CARGO_BIN_EXE_ocdctl")).args(arguments))
}

/// A session with the dummy adapter reports its status as JSON.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn session_reports_the_status() {
    let run = live(&["-c", DUMMY, "--json", "status"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let status = run.json();
    assert!(
        status["version"]
            .as_str()
            .unwrap()
            .starts_with("Open On-Chip Debugger"),
        "{status}"
    );
    assert_eq!(status["adapter"], "dummy");
    assert!(status["targets"].is_array(), "{status}");
}

/// A session lists the adapter drivers and the transports of the real binary.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn session_lists_adapters_and_transports() {
    let adapters = live(&["-c", DUMMY, "--json", "adapters"]);
    let transports = live(&["-c", DUMMY, "transports"]);

    assert_eq!(adapters.code, 0, "{}", adapters.stderr);
    assert!(
        adapters.json()["adapters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "dummy"),
        "{}",
        adapters.stdout
    );
    assert_eq!(transports.code, 0, "{}", transports.stderr);
    assert!(
        transports.stdout.lines().any(|line| line == "jtag"),
        "{}",
        transports.stdout
    );
}

/// A session runs a Tcl command, and a command that fails gives the exit code 4.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn session_runs_tcl_commands() {
    let version = live(&["-c", DUMMY, "rpc", "version"]);
    let bogus = live(&["-c", DUMMY, "rpc", "bogus_command"]);

    assert_eq!(version.code, 0, "{}", version.stderr);
    assert!(
        version.stdout.starts_with("Open On-Chip Debugger"),
        "{}",
        version.stdout
    );
    assert_eq!(bogus.code, 4, "{}", bogus.stderr);
}

/// A config script that does not exist stops the start: exit code 3 and the log of OpenOCD.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn session_with_a_bad_script_has_code_3() {
    let run = live(&["-f", "ocdctl-live-no-such-script.cfg", "--json", "status"]);

    assert_eq!(run.code, 3, "{}", run.stderr);
    let error = run.error();
    assert_eq!(error["kind"], "connect");
    assert!(!error["log"].as_array().unwrap().is_empty(), "{error}");
}

/// The tool attaches to the OpenOCD at `OPENOCD_TCL_ADDR`, or at the default address.
#[test]
#[ignore = "needs a running OpenOCD"]
fn attached_instance_answers() {
    let status = live(&["--json", "status"]);
    let adapters = live(&["adapters"]);
    let version = live(&["rpc", "version"]);

    assert_eq!(status.code, 0, "{}", status.stderr);
    assert_eq!(status.json()["adapter"], "dummy");
    assert_eq!(adapters.code, 0, "{}", adapters.stderr);
    assert!(
        adapters.stdout.lines().any(|line| line == "dummy"),
        "{}",
        adapters.stdout
    );
    assert_eq!(version.code, 0, "{}", version.stderr);
    assert!(
        version.stdout.starts_with("Open On-Chip Debugger"),
        "{}",
        version.stdout
    );
}

/// The MCP server attached to the OpenOCD at `OPENOCD_TCL_ADDR` lists the inspect tools,
/// runs `version` and refuses a tool of each scope that is off.
///
/// A refused call never reaches OpenOCD, thus the control tools are safe here.
#[cfg(feature = "mcp")]
#[test]
#[ignore = "needs a running OpenOCD"]
fn mcp_server_answers() {
    use super::mcp::{INSPECT_TOOLS, Mcp, assert_unknown_tool, one_tool_per_scope};

    let mut mcp = Mcp::start(Command::new(env!("CARGO_BIN_EXE_ocdctl")).arg("mcp"));
    mcp.initialize();

    let version = mcp.call("version", &serde_json::json!({}));

    assert_eq!(mcp.tool_names(), INSPECT_TOOLS);
    assert_eq!(version["result"]["isError"], false, "{version}");
    assert!(
        version["result"]["structuredContent"]["version"]
            .as_str()
            .unwrap()
            .starts_with("Open On-Chip Debugger"),
        "{version}"
    );

    for (name, arguments) in one_tool_per_scope() {
        assert_unknown_tool(&mcp.call(name, &arguments), name);
    }

    assert_eq!(mcp.close_input(), Some(0), "{}", mcp.stderr());
}

/// An MCP server with its own session of the dummy adapter runs `version` and stops
/// OpenOCD at the end of its input.
#[cfg(feature = "mcp")]
#[test]
#[ignore = "needs the OpenOCD binary"]
fn mcp_server_in_a_session() {
    use super::mcp::Mcp;

    let mut mcp = Mcp::start(Command::new(env!("CARGO_BIN_EXE_ocdctl")).args(["-c", DUMMY, "mcp"]));
    mcp.initialize();

    let version = mcp.call("version", &serde_json::json!({}));

    assert_eq!(version["result"]["isError"], false, "{version}");
    assert_eq!(mcp.close_input(), Some(0), "{}", mcp.stderr());
}
