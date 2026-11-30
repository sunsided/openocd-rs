//! The command `events` and the RTT commands against the scripted server.

use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::thread;

use serde_json::{Value, json};

use super::server::{NO_CAPABILITIES, Script, Server};
use super::tool::ocdctl;

/// A script with three notifications of different types.
fn notifications() -> Script {
    Script::new()
        .notification("type target_event event halted\r\n")
        .notification("type target_state state halted\r\n")
        .notification("type target_reset mode run\r\n")
}

/// Reads each line of `text` as a JSON document.
fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// `events` prints each notification and ends when OpenOCD closes the connection.
#[test]
fn events_end_with_the_connection() {
    let server = Server::start(notifications().close_after_notifications());

    let run = ocdctl(&["--attach", &server.address(), "events"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "target_event halted\ntarget_state halted\ntarget_reset run\n"
    );
    assert_eq!(server.requests(), ["raw: tcl_notifications on"]);
}

/// With JSON, each notification is one document on its own line.
#[test]
fn events_are_json_lines() {
    let server = Server::start(notifications().close_after_notifications());

    let run = ocdctl(&["--attach", &server.address(), "--json", "events"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        json_lines(&run.stdout),
        [
            json!({ "type": "target_event", "event": "halted" }),
            json!({ "type": "target_state", "state": "halted" }),
            json!({ "type": "target_reset", "mode": "run" })
        ]
    );
}

/// `--count` ends the command while the connection stays open, also past the default
/// time limit of other commands.
#[test]
fn count_ends_the_events() {
    let server = Server::start(notifications());

    let run = ocdctl(&["--attach", &server.address(), "events", "--count", "2"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "target_event halted\ntarget_state halted\n");
}

/// `--trace` asks for trace data, and trace data is hexadecimal text.
#[test]
fn trace_data_is_hexadecimal() {
    let script = Script::new()
        .notification("type target_trace data 0aFF\r\n")
        .close_after_notifications();
    let server = Server::start(script);

    let run = ocdctl(&["--attach", &server.address(), "events", "--trace"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "target_trace 0aff\n");
    assert_eq!(
        server.requests(),
        ["raw: tcl_notifications on; tcl_trace on"]
    );
}

/// Ctrl-C ends `events` with the exit code 130.
#[cfg(unix)]
#[test]
fn interrupt_ends_the_events() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use super::tool::command;

    let server = Server::start(notifications());
    let mut child = command()
        .args(["--attach", &server.address(), "events"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();

    // The first line shows that the signal handler is in place.
    assert_ne!(lines.read_line(&mut line).unwrap(), 0, "no event");

    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success(), "kill failed");

    assert_eq!(child.wait().unwrap().code(), Some(130));
}

/// Each simple RTT command sends one command of OpenOCD.
#[test]
fn rtt_commands_reach_openocd() {
    let cases: [(&[&str], &str); 7] = [
        (
            &["rtt", "setup", "0x20000000", "4096"],
            r#"rtt setup 0x20000000 4096 "SEGGER RTT""#,
        ),
        (
            &["rtt", "setup", "536870912", "16", "--id", "my id"],
            r#"rtt setup 0x20000000 16 "my id""#,
        ),
        (
            &["rtt", "setup", "0x20000000", "0x8000"],
            r#"rtt setup 0x20000000 32768 "SEGGER RTT""#,
        ),
        (&["rtt", "start"], "rtt start"),
        (&["rtt", "stop"], "rtt stop"),
        (
            &["rtt", "server", "start", "9090", "1"],
            "rtt server start 9090 1",
        ),
        (&["rtt", "server", "stop", "9090"], "rtt server stop 9090"),
    ];

    for (arguments, command) in cases {
        let server = Server::start(Script::new().reply(command, ""));
        let address = server.address();
        let mut all = vec!["--attach", address.as_str()];
        all.extend(arguments);

        let run = ocdctl(&all);

        assert_eq!(run.code, 0, "{arguments:?}: {}", run.stderr);
        assert!(run.stdout.ends_with(": done\n"), "{}", run.stdout);
        assert_eq!(server.requests().last().unwrap(), command);
    }
}

/// `rtt channels` lists the channels of both directions.
#[test]
fn rtt_channels_are_listed() {
    let reply = "{{name Terminal size 1024 flags 0}} {{name Terminal size 16 flags 0}}";
    let server = Server::start(Script::new().reply("rtt channellist", reply));
    let address = server.address();

    let text = ocdctl(&["--attach", &address, "rtt", "channels"]);
    let json = ocdctl(&["--attach", &address, "--json", "rtt", "channels"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(
        text.stdout,
        "DIRECTION  NAME      SIZE  FLAGS\n\
         up         Terminal  1024  0\n\
         down       Terminal  16    0\n"
    );
    assert_eq!(
        json.json(),
        json!({
            "up": [{ "name": "Terminal", "size": 1024, "flags": 0 }],
            "down": [{ "name": "Terminal", "size": 16, "flags": 0 }]
        })
    );
}

/// An OpenOCD without the RTT commands gives the exit code 6.
#[test]
fn rtt_without_support_has_code_6() {
    for arguments in [&["rtt", "start"][..], &["rtt", "stream", "9090"]] {
        let server = Server::start(Script::new().capabilities(NO_CAPABILITIES));
        let address = server.address();
        let mut all = vec!["--attach", address.as_str(), "--json"];
        all.extend(arguments);

        let run = ocdctl(&all);

        assert_eq!(run.code, 6, "{arguments:?}: {}", run.stderr);
        assert_eq!(run.error()["kind"], "unsupported");
    }
}

/// Starts a TCP server that sends `data` to one client and closes. Returns its port.
fn data_port(data: &'static [u8]) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();

    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.write_all(data).unwrap();
    });

    port
}

/// `rtt stream` starts the server of OpenOCD, prints the bytes of its port and stops the
/// server at the end.
#[test]
fn rtt_stream_prints_the_data_and_stops_the_server() {
    let port = data_port(b"hello\n").to_string();
    let start = format!("rtt server start {port} 2");
    let stop = format!("rtt server stop {port}");
    let server = Server::start(Script::new().reply(&start, "").reply(&stop, ""));

    let run = ocdctl(&[
        "--attach",
        &server.address(),
        "rtt",
        "stream",
        &port,
        "--channel",
        "2",
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "hello\n");

    let requests = server.requests();
    let commands: Vec<&String> = requests
        .iter()
        .filter(|request| request.starts_with("rtt"))
        .collect();
    assert_eq!(commands, [&start, &stop]);
}

/// With JSON, `rtt stream` prints the bytes as hexadecimal text.
#[test]
fn rtt_stream_is_json_lines() {
    let port = data_port(b"hi\n").to_string();
    let start = format!("rtt server start {port} 0");
    let stop = format!("rtt server stop {port}");
    let server = Server::start(Script::new().reply(&start, "").reply(&stop, ""));

    let run = ocdctl(&[
        "--attach",
        &server.address(),
        "--json",
        "rtt",
        "stream",
        &port,
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let data: String = json_lines(&run.stdout)
        .iter()
        .map(|line| line["data"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(data, "68690a");
}

/// When the port of the server refuses the connection, the exit code is 3 and the server
/// of OpenOCD is stopped all the same.
#[test]
fn rtt_stream_stops_the_server_after_an_error() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let start = format!("rtt server start {port} 0");
    let stop = format!("rtt server stop {port}");
    let server = Server::start(Script::new().reply(&start, "").reply(&stop, ""));

    let run = ocdctl(&["--attach", &server.address(), "rtt", "stream", &port]);

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert_eq!(server.requests().last().unwrap(), &stop);
}

/// Ctrl-C ends `rtt stream` with the exit code 130, and the server of OpenOCD is stopped.
#[cfg(unix)]
#[test]
fn interrupt_stops_the_rtt_server() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;

    use super::tool::command;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (release, hold) = mpsc::channel::<()>();

    // The data connection stays open until the test ends.
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.write_all(b"ready\n").unwrap();
        // The receive ends with an error when the test drops its end.
        hold.recv().unwrap_err();
    });

    let start = format!("rtt server start {port} 0");
    let stop = format!("rtt server stop {port}");
    let server = Server::start(Script::new().reply(&start, "").reply(&stop, ""));
    let mut child = command()
        .args(["--attach", &server.address(), "rtt", "stream", &port])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();

    assert_ne!(lines.read_line(&mut line).unwrap(), 0, "no data");

    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success(), "kill failed");

    assert_eq!(child.wait().unwrap().code(), Some(130));
    assert_eq!(server.requests().last().unwrap(), &stop);
    drop(release);
}
