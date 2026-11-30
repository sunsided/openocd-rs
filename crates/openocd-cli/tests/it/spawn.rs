//! Spawn mode: the tool starts the stand-in `fake-openocd` as its OpenOCD.
//!
//! The stand-in replies to a request with the text of the request. Thus these tests use
//! raw commands. A test knows that the stand-in is gone when nothing accepts connections
//! on its Tcl port.

use super::tool::{accepts, finish, tcl_port, wait_until, with_fake};

/// The steps and the search directories reach OpenOCD in the sequence of the command line,
/// after the port commands of the session.
#[test]
fn options_reach_openocd_in_sequence() {
    let run = finish(with_fake().args([
        "-s",
        "scripts",
        "-f",
        "a.cfg",
        "-c",
        "one",
        "-f",
        "b.cfg",
        "-c",
        "two",
        "rpc",
        "--raw",
        "fake args",
    ]));

    assert_eq!(run.code, 0, "{}", run.stderr);

    let arguments: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(
        arguments,
        [
            "-s",
            "scripts",
            "-c",
            "tcl_port 0",
            "-c",
            "gdb_port disabled",
            "-c",
            "telnet_port disabled",
            "-f",
            "a.cfg",
            "-c",
            "one",
            "-f",
            "b.cfg",
            "-c",
            "two"
        ]
    );
}

/// `-f` or `-c` starts a session also when the environment has an attach address.
#[test]
fn environment_address_does_not_stop_a_session() {
    let run = finish(
        with_fake()
            .env("OPENOCD_TCL_ADDR", "127.0.0.1:1")
            .args(["-c", "init", "rpc", "--raw", "ping"]),
    );

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "ping\n");
}

/// The binary also comes from the environment variable `OPENOCD`.
#[test]
fn binary_comes_from_the_environment() {
    let mut command = super::tool::command();
    command
        .env("OPENOCD", super::tool::fake_openocd())
        .args(["-c", "init", "rpc", "--raw", "ping"]);

    let run = finish(&mut command);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "ping\n");
}

/// `-v` shows the log on the standard error, and the session is stopped at the end.
#[test]
fn verbose_shows_the_log_and_the_session_stops() {
    let run = finish(with_fake().args(["-v", "-c", "init", "rpc", "--raw", "ping"]));

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "ping\n");
    assert!(
        run.stderr
            .contains("openocd: Open On-Chip Debugger 0.12.0+fake"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("openocd: shutdown command invoked"),
        "{}",
        run.stderr
    );

    let port = tcl_port(&run.stderr);
    wait_until("the stand-in is gone", || !accepts(port));
}

/// Without `-v`, the log of a session that works is not shown.
#[test]
fn log_is_quiet_without_verbose() {
    let run = finish(with_fake().args(["-c", "init", "rpc", "--raw", "ping"]));

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
}

/// A failed command still stops the session. The stand-in gives no return code, thus the
/// command without `--raw` fails.
#[test]
fn session_stops_after_a_failed_command() {
    let run = finish(with_fake().args(["-v", "-c", "init", "rpc", "version"]));

    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stderr.contains("error: unexpected reply"),
        "{}",
        run.stderr
    );

    let port = tcl_port(&run.stderr);
    wait_until("the stand-in is gone", || !accepts(port));
}

/// An OpenOCD that ends at its start gives the exit code 3 and its last log lines.
#[test]
fn failed_start_shows_the_log() {
    let text = finish(
        with_fake()
            .env("FAKE_OPENOCD", "exit-early")
            .args(["-c", "init", "rpc", "--raw", "ping"]),
    );
    let json = finish(
        with_fake()
            .env("FAKE_OPENOCD", "exit-early")
            .args(["--json", "-c", "init", "rpc", "--raw", "ping"]),
    );

    assert_eq!(text.code, 3, "{}", text.stderr);
    assert!(text.stdout.is_empty(), "{}", text.stdout);
    assert!(
        text.stderr
            .contains("openocd: Error: Debug Adapter has to be specified"),
        "{}",
        text.stderr
    );
    assert!(
        text.stderr
            .contains("error: OpenOCD ended before it was ready"),
        "{}",
        text.stderr
    );

    assert_eq!(json.code, 3, "{}", json.stderr);
    assert_eq!(json.error()["kind"], "connect");
    let log = json.error()["log"].as_array().unwrap().clone();
    assert!(
        log.iter()
            .any(|line| line.as_str().unwrap().contains("Debug Adapter")),
        "{log:?}"
    );
    assert!(
        !json.error()["message"]
            .as_str()
            .unwrap()
            .contains("last log lines"),
        "{}",
        json.stderr
    );
}

/// An OpenOCD that is not ready in the time limit gives the exit code 3.
#[test]
fn start_timeout_has_code_3() {
    let run = finish(with_fake().env("FAKE_OPENOCD", "never-ready").args([
        "--timeout",
        "0.5",
        "-c",
        "init",
        "rpc",
        "--raw",
        "ping",
    ]));

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert!(run.stderr.contains("was not ready after"), "{}", run.stderr);
}

/// A binary that does not exist gives the exit code 3.
#[test]
fn missing_binary_has_code_3() {
    let run = finish(super::tool::command().args([
        "--openocd",
        "no-such-directory/openocd",
        "-c",
        "init",
        "rpc",
        "version",
    ]));

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert!(run.stderr.contains("was not found"), "{}", run.stderr);
}

/// Ctrl-C stops the session in a clean way and gives the exit code 130.
///
/// The stand-in never replies to the command, so the signal arrives while the command is
/// in progress.
#[cfg(unix)]
#[test]
fn interrupt_stops_the_session() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let mut child = with_fake()
        .args([
            "-v",
            "--timeout",
            "50",
            "-c",
            "init",
            "rpc",
            "--raw",
            "fake hang",
        ])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(child.stderr.take().unwrap());
    let mut seen = String::new();

    while !seen.contains("Listening on port") {
        assert_ne!(log.read_line(&mut seen).unwrap(), 0, "no port in: {seen}");
    }

    let port = tcl_port(&seen);
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success(), "kill failed");

    let status = child.wait().unwrap();

    assert_eq!(status.code(), Some(130), "{seen}");
    wait_until("the stand-in is gone", || !accepts(port));
}
