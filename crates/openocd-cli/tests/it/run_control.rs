//! The run-control commands against the scripted server.
//!
//! These commands never go to a real OpenOCD in a test: `resume` ends OpenOCD 0.12.0 when
//! the target has the type `testee`. The tests thus check the exact commands that arrive.

use serde_json::json;

use super::server::{Script, Server};
use super::tool::ocdctl;

/// Returns a script for an OpenOCD instance with two targets. `b.cpu` is the current one.
fn two_targets() -> Script {
    Script::new()
        .reply("version", "Open On-Chip Debugger 0.12.0")
        .reply("adapter name", "dummy")
        .reply("transport select", "jtag")
        .reply("target names", "a.cpu b.cpu")
        .reply("target current", "b.cpu")
        .reply(r#""a.cpu" curstate"#, "halted")
        .reply(r#""b.cpu" curstate"#, "running")
        .reply(
            r#"list ["a.cpu" cget -type] ["a.cpu" cget -endian]"#,
            "cortex_m little",
        )
        .reply(
            r#"list ["b.cpu" cget -type] ["b.cpu" cget -endian]"#,
            "arm926ejs big",
        )
}

/// The JSON form of the two targets of [`two_targets`].
fn two_targets_json() -> serde_json::Value {
    json!([
        {
            "name": "a.cpu",
            "state": "halted",
            "type": "cortex_m",
            "endian": "little",
            "current": false
        },
        {
            "name": "b.cpu",
            "state": "running",
            "type": "arm926ejs",
            "endian": "big",
            "current": true
        }
    ])
}

/// `status` shows the version, the adapter, the transport and each target.
#[test]
fn status_shows_the_instance() {
    let server = Server::start(two_targets());

    let text = ocdctl(&["--attach", &server.address(), "status"]);
    let json = ocdctl(&["--attach", &server.address(), "status", "--json"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(
        text.stdout,
        "version    Open On-Chip Debugger 0.12.0\n\
         adapter    dummy\n\
         transport  jtag\n\
         \n\
         TARGET  STATE    TYPE       ENDIAN  CURRENT\n\
         a.cpu   halted   cortex_m   little\n\
         b.cpu   running  arm926ejs  big     *\n"
    );

    assert_eq!(json.code, 0, "{}", json.stderr);
    assert_eq!(
        json.json(),
        json!({
            "version": "Open On-Chip Debugger 0.12.0",
            "adapter": "dummy",
            "transport": "jtag",
            "targets": two_targets_json()
        })
    );
}

/// `status` works when OpenOCD has no targets and does not tell its transport.
#[test]
fn status_without_targets() {
    let script = Script::new()
        .reply("version", "Open On-Chip Debugger 0.12.0")
        .reply("adapter name", "dummy")
        .failure("transport select", 1, "no transport is selected")
        .reply("target names", "")
        .reply("target current", "");
    let server = Server::start(script);

    let run = ocdctl(&["--attach", &server.address(), "--json", "status"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.json(),
        json!({
            "version": "Open On-Chip Debugger 0.12.0",
            "adapter": "dummy",
            "transport": null,
            "targets": []
        })
    );
}

/// `targets` lists each target, as a table and as JSON.
#[test]
fn targets_lists_each_target() {
    let server = Server::start(two_targets());

    let text = ocdctl(&["--attach", &server.address(), "targets"]);
    let json = ocdctl(&["--attach", &server.address(), "--json", "targets"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(text.stdout.lines().count(), 3, "{}", text.stdout);
    assert!(text.stdout.starts_with("TARGET  STATE"), "{}", text.stdout);
    assert_eq!(json.json(), json!({ "targets": two_targets_json() }));
}

/// `halt` sends the wait time in milliseconds to the current target.
#[test]
fn halt_sends_the_wait_time() {
    let server = Server::start(Script::new().reply("halt 5000", "").reply("halt 250", ""));

    let default = ocdctl(&["--attach", &server.address(), "halt"]);
    let short = ocdctl(&[
        "--attach",
        &server.address(),
        "--json",
        "halt",
        "--wait",
        "0.25",
    ]);

    assert_eq!(default.code, 0, "{}", default.stderr);
    assert_eq!(default.stdout, "halt: done\n");
    assert_eq!(short.json(), json!({ "action": "halt" }));
    assert_eq!(server.requests(), ["halt 5000", "halt 250"]);
}

/// `--target` selects the target before the command, on the same connection.
#[test]
fn target_option_selects_the_target_first() {
    let script = Script::new()
        .reply(r#"targets "a.cpu""#, "")
        .reply("halt 5000", "")
        .reply("resume", "")
        .reply("step", "");
    let server = Server::start(script);
    let address = server.address();

    for command in ["halt", "resume", "step"] {
        let run = ocdctl(&["--attach", &address, command, "--target", "a.cpu"]);

        assert_eq!(run.code, 0, "{command}: {}", run.stderr);
        assert_eq!(run.stdout, format!("{command}: done\n"));
    }

    assert_eq!(
        server.requests(),
        [
            r#"targets "a.cpu""#,
            "halt 5000",
            r#"targets "a.cpu""#,
            "resume",
            r#"targets "a.cpu""#,
            "step"
        ]
    );
}

/// A target that OpenOCD does not know stops the command before it acts.
#[test]
fn unknown_target_stops_the_command() {
    let script = Script::new()
        .failure(
            r#"targets "no.cpu""#,
            -4,
            "Target: no.cpu is unknown, try one of:\n",
        )
        .reply("resume", "");
    let server = Server::start(script);

    let run = ocdctl(&[
        "--attach",
        &server.address(),
        "resume",
        "--target",
        "no.cpu",
    ]);

    assert_eq!(run.code, 4, "{}", run.stderr);
    assert!(run.stderr.contains("no.cpu is unknown"), "{}", run.stderr);
    assert_eq!(server.requests(), [r#"targets "no.cpu""#]);
}

/// `reset` sends the reset mode. The default mode is `run`.
#[test]
fn reset_sends_the_mode() {
    let script = Script::new()
        .reply("reset run", "")
        .reply("reset halt", "")
        .reply("reset init", "");
    let server = Server::start(script);
    let address = server.address();

    assert_eq!(
        ocdctl(&["--attach", &address, "reset"]).stdout,
        "reset: done\n"
    );
    assert_eq!(ocdctl(&["--attach", &address, "reset", "halt"]).code, 0);
    assert_eq!(ocdctl(&["--attach", &address, "reset", "init"]).code, 0);
    assert_eq!(ocdctl(&["--attach", &address, "reset", "sideways"]).code, 2);

    assert_eq!(server.requests(), ["reset run", "reset halt", "reset init"]);
}

/// A failed command is readable and gives the exit code 4, also without a text.
#[test]
fn failures_are_readable() {
    let script = Script::new()
        .failure("halt 5000", -4, "")
        .failure("step", -304, "");
    let server = Server::start(script);

    let halt = ocdctl(&["--attach", &server.address(), "halt"]);
    let step = ocdctl(&["--attach", &server.address(), "step"]);

    assert_eq!(halt.code, 4, "{}", halt.stderr);
    assert!(halt.stdout.is_empty(), "{}", halt.stdout);
    assert!(
        halt.stderr.contains("failed with code -4 and no text"),
        "{}",
        halt.stderr
    );
    assert_eq!(step.code, 4, "{}", step.stderr);
    assert!(
        step.stderr.contains("the target is not halted"),
        "{}",
        step.stderr
    );
}

/// Upstream master gives the return code `1` and the OpenOCD code in `errorCode`. The
/// messages are the same as for 0.12.0.
#[test]
fn failures_with_error_code_are_readable() {
    let script = Script::new()
        .failure_in_error_code("halt 5000", -4, "")
        .failure_in_error_code("step", -304, "Error: [t.cpu] not halted");
    let server = Server::start(script);

    let halt = ocdctl(&["--attach", &server.address(), "halt"]);
    let step = ocdctl(&["--attach", &server.address(), "step"]);

    assert_eq!(halt.code, 4, "{}", halt.stderr);
    assert!(
        halt.stderr.contains("failed with code -4 and no text"),
        "{}",
        halt.stderr
    );
    assert_eq!(step.code, 4, "{}", step.stderr);
    assert!(
        step.stderr
            .contains("the target is not halted: Error: [t.cpu] not halted"),
        "{}",
        step.stderr
    );
}

/// An OpenOCD instance without run-control commands gives the exit code 4.
#[test]
fn missing_command_has_code_4() {
    let server = Server::start(Script::new());

    let run = ocdctl(&["--attach", &server.address(), "resume"]);

    assert_eq!(run.code, 4, "{}", run.stderr);
    assert!(run.stderr.contains("unknown command"), "{}", run.stderr);
}
