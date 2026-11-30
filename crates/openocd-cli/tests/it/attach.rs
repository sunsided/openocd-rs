//! Attach mode: the tool talks to the scripted server. Also the command `rpc`.

use std::time::{Duration, Instant};

use super::server::{Script, Server};
use super::tool::{PATIENCE, command, finish, ocdctl};

/// `rpc` sends the command with the wrapper and prints the result text.
#[test]
fn rpc_prints_the_reply() {
    let server = Server::start(Script::new().reply("version", "Open On-Chip Debugger 0.12.0"));

    let run = ocdctl(&["--attach", &server.address(), "rpc", "version"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "Open On-Chip Debugger 0.12.0\n");
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    assert_eq!(server.requests(), ["version"]);
}

/// With `--json`, the reply is the field `reply` of one JSON document on one line.
#[test]
fn rpc_json_has_the_reply_field() {
    let server = Server::start(Script::new().reply("set x {a b}", "a b"));

    let run = ocdctl(&[
        "rpc",
        "set x {a b}",
        "--json",
        "--attach",
        &server.address(),
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
    assert_eq!(run.json(), serde_json::json!({ "reply": "a b" }));
    assert_eq!(server.requests(), ["set x {a b}"]);
}

/// A command error gives the exit code 4 and the text of OpenOCD.
#[test]
fn rpc_command_error_has_code_4() {
    let server = Server::start(Script::new());

    let text = ocdctl(&["--attach", &server.address(), "rpc", "bogus"]);
    let json = ocdctl(&["--attach", &server.address(), "--json", "rpc", "bogus"]);

    assert_eq!(text.code, 4, "{}", text.stderr);
    assert!(text.stdout.is_empty(), "{}", text.stdout);
    assert!(
        text.stderr.contains("invalid command name \"bogus\""),
        "{}",
        text.stderr
    );
    assert_eq!(json.code, 4, "{}", json.stderr);
    assert!(json.stdout.is_empty(), "{}", json.stdout);
    assert_eq!(json.error()["kind"], "command");
    assert_eq!(json.error()["exit_code"], 4);
    assert!(json.error()["message"].is_string(), "{}", json.stderr);
    assert!(json.error()["log"].is_array(), "{}", json.stderr);
}

/// `--raw` sends the command without the wrapper, and a failed command is a reply.
#[test]
fn rpc_raw_sends_the_command_as_it_is() {
    let server = Server::start(Script::new().failure("bogus", 1, "invalid command name"));

    let run = ocdctl(&["--attach", &server.address(), "rpc", "--raw", "bogus"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "invalid command name\n");
    assert_eq!(server.requests(), ["raw: bogus"]);
}

/// A command without a reply ends with the exit code 5 after the time limit.
#[test]
fn timeout_has_code_5() {
    let server = Server::start(Script::new().silence("sleep 100000"));
    let address = server.address();

    let run = ocdctl(&[
        "--attach",
        &address,
        "--timeout",
        "0.3",
        "--json",
        "rpc",
        "sleep 100000",
    ]);

    assert_eq!(run.code, 5, "{}", run.stderr);
    assert_eq!(run.error()["kind"], "timeout");
}

/// The delay of the slow reply. It is longer than the default time limit of 10 s.
const SLOW: Duration = Duration::from_secs(11);

/// Returns a server on which `dump_image` replies only after [`SLOW`].
fn slow_server() -> Server {
    Server::start(Script::new().late_reply("dump_image", SLOW, "dumped"))
}

/// Without `--timeout`, `rpc` waits for a reply that comes after the default limit.
#[test]
fn rpc_slow_reply_has_no_default_limit() {
    let server = slow_server();

    let run = ocdctl(&["--attach", &server.address(), "rpc", "dump_image"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "dumped\n");
}

/// With `--timeout`, a slow `rpc` ends with the exit code 5. The text tells that OpenOCD
/// can continue to run the command.
#[test]
fn rpc_slow_reply_times_out_with_a_limit() {
    let server = slow_server();
    let address = server.address();
    let arguments = [
        "--attach",
        &address,
        "--timeout",
        "0.3",
        "rpc",
        "dump_image",
    ];

    let text = ocdctl(&arguments);
    let json = ocdctl(&[&arguments[..], &["--json"]].concat());

    assert_eq!(text.code, 5, "{}", text.stderr);
    assert_eq!(
        text.stderr.lines().next(),
        Some("error: the command did not complete in 300ms; OpenOCD can continue to run it"),
        "{}",
        text.stderr
    );
    assert_eq!(json.code, 5, "{}", json.stderr);
    assert_eq!(json.error()["kind"], "timeout");
    assert!(
        json.error()["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("OpenOCD can continue to run it")),
        "{}",
        json.stderr
    );
}

/// Without `--attach`, the address comes from the environment variable.
#[test]
fn address_comes_from_the_environment() {
    let server = Server::start(Script::new().reply("version", "from the environment"));

    let run = finish(
        command()
            .env("OPENOCD_TCL_ADDR", server.address())
            .args(["rpc", "version"]),
    );

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "from the environment\n");
}

/// The option `--attach` wins over the environment variable.
#[test]
fn option_wins_over_the_environment() {
    let server = Server::start(Script::new().reply("version", "from the option"));

    let run = finish(command().env("OPENOCD_TCL_ADDR", "127.0.0.1:1").args([
        "--attach",
        &server.address(),
        "rpc",
        "version",
    ]));

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "from the option\n");
}

/// A port on which nothing listens gives the exit code 3.
#[test]
fn closed_port_has_code_3() {
    let run = ocdctl(&[
        "--attach",
        "127.0.0.1:1",
        "--timeout",
        "20",
        "rpc",
        "version",
    ]);

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert!(
        run.stderr
            .starts_with("error: cannot connect to OpenOCD at 127.0.0.1:1"),
        "{}",
        run.stderr
    );
}

/// A host name that does not exist gives the exit code 3 well before the time limit of
/// the test.
#[test]
fn unknown_host_has_code_3() {
    let start = Instant::now();

    let run = ocdctl(&[
        "--attach",
        "no-such-host.invalid:6666",
        "--timeout",
        "20",
        "--json",
        "rpc",
        "x",
    ]);

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert_eq!(run.error()["kind"], "connect");
    assert!(start.elapsed() < PATIENCE, "{:?}", start.elapsed());
}

/// An address that is not `host:port` gives the exit code 3.
#[test]
fn malformed_address_has_code_3() {
    let run = ocdctl(&[
        "--attach",
        "not an address",
        "--timeout",
        "20",
        "rpc",
        "version",
    ]);

    assert_eq!(run.code, 3, "{}", run.stderr);
}
