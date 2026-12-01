//! `ocdctl dap` with SWO: a scripted Tcl-RPC server takes the place of OpenOCD and sends
//! ITM packets as trace notifications.

use std::fmt::Write;

use serde_json::{Value, json};

use super::{Dap, gdb_port};
use crate::server::{Script, Server};

/// The commands of the SWO setup for `traceClock` 8 MHz and `pinFrequency` 2 MHz.
const SETUP: [&str; 4] = [
    r#""stm32f3x.tpiu" disable"#,
    r#""stm32f3x.tpiu" configure -protocol uart -output - -traceclk 8000000 -pin-freq 2000000"#,
    r#""stm32f3x.tpiu" enable"#,
    "itm port 0 on",
];

/// Returns the trace notification for the ITM packets of `text` on stimulus port `port`,
/// one byte for each packet, as the test firmware writes it.
fn trace(port: u8, text: &str) -> String {
    let mut frame = "type target_trace data ".to_owned();

    for byte in text.bytes() {
        write!(frame, "{:02x}{byte:02x}", (port << 3) | 1).unwrap();
    }

    frame.push_str("\r\n");
    frame
}

/// Attaches with SWO through the Tcl server `tcl`, with the arguments `swo`.
fn attach_with_swo(tcl: &Server, swo: &Value) -> Dap {
    let (_listener, address) = gdb_port();
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    dap.success(
        "attach",
        &json!({ "gdbAddress": address, "tclAddress": tcl.address(), "swo": swo }),
    );
    dap.event("initialized");

    dap
}

/// Collects the text of the `output` events of `category` until it contains `end`.
fn output(dap: &mut Dap, category: &str, end: &str) -> String {
    let mut text = String::new();

    while !text.contains(end) {
        let event = dap.event("output");

        if event["category"] == category {
            text.push_str(event["output"].as_str().unwrap());
        }
    }

    text
}

/// The writes to the configured ports arrive as `output` events, a character split
/// across two notifications stays whole, and another port is dropped. The end of the
/// debug run disables the TPIU.
#[test]
fn itm_writes_become_output() {
    let mut script = Script::new()
        .reply("tpiu names", "stm32f3x.tpiu")
        .notification(&trace(0, "f3-test: start\n"))
        .notification(&trace(2, "dropped\n"))
        .notification("type target_trace data 01e20182\r\n")
        .notification("type target_trace data 01ac010a\r\n")
        .notification(&trace(1, "port one\n"));
    for command in SETUP {
        script = script.reply(command, "");
    }
    script = script.reply("itm port 1 on", "");
    let tcl = Server::start(script);

    let mut dap = attach_with_swo(
        &tcl,
        &json!({ "traceClock": 8_000_000, "pinFrequency": 2_000_000,
                 "ports": [{ "port": 0 }, { "port": 1, "category": "itm1" }] }),
    );

    assert_eq!(output(&mut dap, "stdout", "€\n"), "f3-test: start\n€\n");
    assert_eq!(output(&mut dap, "itm1", "\n"), "port one\n");
    dap.success("configurationDone", &json!({}));
    assert_eq!(dap.success("disconnect", &json!({})), Value::Null);
    assert_eq!(dap.wait(), Some(0), "{}", dap.stderr());

    let requests = tcl.requests();
    for expected in SETUP.iter().copied().chain(["itm port 1 on", "tpiu names"]) {
        assert!(
            requests.iter().any(|request| request == expected),
            "{expected}: {requests:?}"
        );
    }
    let disables = requests
        .iter()
        .filter(|request| *request == SETUP[0])
        .count();
    assert_eq!(
        disables, 2,
        "the end did not disable the TPIU: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request == "raw: tcl_notifications on; tcl_trace on"),
        "{requests:?}"
    );
}

/// A refused setup reaches the debug console, and the debug run continues. SWO in
/// `attach` needs the Tcl port.
#[test]
fn swo_failure_is_reported() {
    let tcl = Server::start(Script::new().reply(SETUP[0], "").failure(
        r#""stm32f3x.tpiu" configure -protocol uart -output - -traceclk 8000000"#,
        1,
        "Cannot configure TPIU/SWO; stm32f3x.tpiu is enabled!",
    ));
    let mut dap = attach_with_swo(
        &tcl,
        &json!({ "tpiu": "stm32f3x.tpiu", "traceClock": 8_000_000 }),
    );

    let console = output(&mut dap, "console", "SWO:");
    let (_listener, address) = gdb_port();
    let mut other = Dap::fake(&[]);
    other.initialize();
    let missing = other.failure(
        "attach",
        &json!({ "gdbAddress": address, "swo": { "traceClock": 1 } }),
    );

    assert!(console.contains("is enabled"), "{console}");
    assert!(missing.contains("tclAddress"), "{missing}");
    dap.success("threads", &json!({}));
    assert_eq!(dap.close_input(), Some(0));
    assert_eq!(other.close_input(), Some(0));
}
