//! `ocdctl dap` with RTT: a scripted Tcl-RPC server takes the place of OpenOCD, and a
//! test TCP server takes the place of the RTT server of OpenOCD.

use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Dap, gdb_port};
use crate::server::{Script, Server};

/// The `rtt setup` command for the configuration of these tests.
const SETUP: &str = r#"rtt setup 0x20000000 1024 "SEGGER RTT""#;

/// Starts a TCP server that sends `parts` to the first connection, with a pause between
/// them, and then closes it. Returns the port.
fn rtt_server(parts: &'static [&'static [u8]]) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();

    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();

        for part in parts {
            stream.write_all(part).unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(50));
        }
    });

    port
}

/// Attaches with RTT on channel 0 at `port` through the Tcl server `tcl`.
fn attach_with_rtt(tcl: &Server, port: u16) -> (Dap, TcpListener) {
    let (listener, address) = gdb_port();
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    dap.success(
        "attach",
        &json!({
            "gdbAddress": address,
            "tclAddress": tcl.address(),
            "rtt": { "address": "0x20000000", "size": 1024,
                     "channels": [{ "channel": 0, "port": port }] },
        }),
    );
    dap.event("initialized");
    dap.success("configurationDone", &json!({}));

    (dap, listener)
}

/// Collects the text of the `output` events of the categories `stdout` and `console`
/// until `done` accepts them.
fn outputs(dap: &mut Dap, done: impl Fn(&str, &str) -> bool) -> (String, String) {
    let mut stdout = String::new();
    let mut console = String::new();

    while !done(&stdout, &console) {
        let event = dap.event("output");
        let text = event["output"].as_str().unwrap();

        match event["category"].as_str() {
            Some("stdout") => stdout.push_str(text),
            Some("console") => console.push_str(text),
            _ => {}
        }
    }

    (stdout, console)
}

/// The bytes of the RTT server arrive as `output` events, also a character whose bytes
/// the server writes in two parts (TCP can join them; the unit test
/// `utf8_across_reads` covers the split itself). The end of the debug run stops RTT and
/// the server.
#[test]
fn rtt_data_becomes_output() {
    let port = rtt_server(&[b"hello \xe2\x82", b"\xac\n"]);
    let start = format!("rtt server start {port} 0");
    let stop = format!("rtt server stop {port}");
    let tcl = Server::start(
        Script::new()
            .reply(SETUP, "")
            .reply(&start, "")
            .reply("rtt start", "")
            .reply("rtt channellist", "{{name Terminal size 1024 flags 0}} {}")
            .reply("rtt stop", "")
            .reply(&stop, ""),
    );
    let (mut dap, _listener) = attach_with_rtt(&tcl, port);

    let (stdout, console) = outputs(&mut dap, |stdout, console| {
        stdout.contains('\n') && console.contains("control block")
    });

    assert_eq!(stdout, "hello €\n");
    assert!(
        console.contains("OpenOCD found the control block"),
        "{console}"
    );
    assert_eq!(dap.success("disconnect", &json!({})), Value::Null);
    assert_eq!(dap.wait(), Some(0), "{}", dap.stderr());

    let commands: Vec<String> = tcl
        .requests()
        .into_iter()
        .filter(|request| request.starts_with("rtt"))
        .collect();
    for expected in [
        SETUP,
        &start,
        "rtt start",
        "rtt channellist",
        "rtt stop",
        &stop,
    ] {
        assert!(
            commands.iter().any(|command| command == expected),
            "{expected}: {commands:?}"
        );
    }
}

/// A failure of `rtt start` reaches the debug console, and the debug run continues.
#[test]
fn rtt_start_failure_is_reported() {
    let port = rtt_server(&[]);
    let tcl = Server::start(
        Script::new()
            .reply(SETUP, "")
            .reply(&format!("rtt server start {port} 0"), "")
            .failure("rtt start", -4, "RTT is not configured")
            .reply("rtt stop", "")
            .reply(&format!("rtt server stop {port}"), ""),
    );
    let (mut dap, _listener) = attach_with_rtt(&tcl, port);

    let (_, console) = outputs(&mut dap, |_, console| console.contains("RTT:"));

    assert!(console.contains("RTT is not configured"), "{console}");
    dap.success("threads", &json!({}));
    assert_eq!(dap.close_input(), Some(0));
}

/// RTT in `attach` needs the Tcl port. An OpenOCD without RTT gives a message in the
/// debug console, and the debug run continues.
#[test]
fn rtt_needs_a_tcl_port_with_rtt() {
    let (_listener, address) = gdb_port();
    let without_rtt = Server::start(Script::new().capabilities(crate::server::NO_CAPABILITIES));
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    let missing = dap.failure(
        "attach",
        &json!({ "gdbAddress": address, "rtt": { "address": 0, "size": 16 } }),
    );
    dap.success(
        "attach",
        &json!({ "gdbAddress": address, "tclAddress": without_rtt.address(),
                 "rtt": { "address": 0, "size": 16 } }),
    );
    let (_, console) = outputs(&mut dap, |_, console| console.contains("RTT:"));

    assert!(missing.contains("tclAddress"), "{missing}");
    assert!(console.contains("rtt setup"), "{console}");
    dap.success("threads", &json!({}));
    assert_eq!(dap.close_input(), Some(0));
}

/// `launch` sets up RTT through its session. The stand-in for OpenOCD has no RTT, thus
/// the debug console gets an RTT failure message, and the debug run continues.
#[test]
fn launch_sets_up_rtt_in_the_session() {
    let mut dap = Dap::with_fake_openocd();
    dap.initialize();

    dap.success(
        "launch",
        &json!({ "openocdArgs": ["-c", "init"], "rtt": { "address": "0x20000000", "size": 16 } }),
    );
    let (_, console) = outputs(&mut dap, |_, console| console.contains("RTT:"));

    assert!(console.starts_with("RTT: "), "{console}");
    dap.success("disconnect", &json!({}));
    assert_eq!(dap.wait(), Some(0), "{}", dap.stderr());
}

/// After a failed search, no search follows while the target is halted.
#[test]
fn no_search_while_halted() {
    let port = rtt_server(&[]);
    let start = format!("rtt server start {port} 0");
    let tcl = Server::start(
        Script::new()
            .reply(SETUP, "")
            .reply(&start, "")
            .reply("rtt start", "")
            .failure("rtt channellist", -4, "rtt: Control block not available")
            .reply("[target current] curstate", "halted")
            .reply("rtt stop", "")
            .reply(&format!("rtt server stop {port}"), ""),
    );
    let (mut dap, _listener) = attach_with_rtt(&tcl, port);

    super::super::tool::wait_until("two state queries", || {
        tcl.requests()
            .iter()
            .filter(|request| request.contains("curstate"))
            .count()
            >= 2
    });

    let starts = tcl
        .requests()
        .iter()
        .filter(|request| *request == "rtt start")
        .count();
    assert_eq!(starts, 1, "{:?}", tcl.requests());
    dap.success("disconnect", &json!({}));
    assert_eq!(dap.wait(), Some(0), "{}", dap.stderr());
}
