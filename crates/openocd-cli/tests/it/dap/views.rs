//! `ocdctl dap` with the stand-in GDB: breakpoints, scopes, variables and `evaluate`.

use serde_json::{Value, json};

use super::{Dap, attached};

/// Returns the reference of the variable `name` in `variables`.
fn reference(variables: &Value, name: &str) -> i64 {
    variables["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variable| variable["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {variables}"))["variablesReference"]
        .as_i64()
        .unwrap()
}

/// Returns the names of `variables`.
fn names(variables: &Value) -> Vec<String> {
    variables["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variable| variable["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Attaches and returns the references of the scopes `Locals` and `Registers` of frame 0.
fn scopes() -> (Dap, std::net::TcpListener, i64, i64) {
    let (mut dap, listener) = attached();
    dap.event("stopped");

    let frames = dap.success("stackTrace", &json!({ "threadId": 1 }));
    let frame = frames["stackFrames"][0]["id"].clone();
    let body = dap.success("scopes", &json!({ "frameId": frame }));

    assert_eq!(body["scopes"][0]["name"], "Locals", "{body}");
    assert_eq!(body["scopes"][1]["name"], "Registers", "{body}");

    let locals = body["scopes"][0]["variablesReference"].as_i64().unwrap();
    let registers = body["scopes"][1]["variablesReference"].as_i64().unwrap();

    (dap, listener, locals, registers)
}

/// Source breakpoints get the line of GDB, and an unknown file gives an unverified
/// breakpoint with the reason. The next request for the file deletes the old ones.
#[test]
fn source_breakpoints_follow_gdb() {
    let (mut dap, _listener) = attached();

    let body = dap.success(
        "setBreakpoints",
        &json!({ "source": { "path": "/src/main.c" }, "breakpoints": [{ "line": 3 }, { "line": 12 }] }),
    );
    let other = dap.success(
        "setBreakpoints",
        &json!({ "source": { "path": "/src/other.c" }, "breakpoints": [{ "line": 1 }] }),
    );
    let cleared = dap.success(
        "setBreakpoints",
        &json!({ "source": { "path": "/src/main.c" }, "breakpoints": [] }),
    );

    assert_eq!(
        body["breakpoints"][0],
        json!({ "id": 1, "verified": true, "line": 10, "instructionReference": "0x08000100",
                "source": { "name": "main.c", "path": "/src/main.c" } })
    );
    assert_eq!(body["breakpoints"][1]["line"], 12, "{body}");
    assert_eq!(other["breakpoints"][0]["verified"], false, "{other}");
    assert!(
        other["breakpoints"][0]["message"]
            .as_str()
            .unwrap()
            .contains("No source file named /src/other.c"),
        "{other}"
    );
    assert_eq!(cleared, json!({ "breakpoints": [] }));
    dap.wait_stderr(r#"-break-insert --source "/src/main.c" --line 3"#);
    dap.wait_stderr("-break-delete 1 2");
    assert_eq!(dap.close_input(), Some(0));
}

/// Function and instruction breakpoints, also with more than one location, and a stop at
/// a breakpoint names the DAP id.
#[test]
fn function_and_instruction_breakpoints() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let functions = dap.success(
        "setFunctionBreakpoints",
        &json!({ "breakpoints": [{ "name": "main" }, { "name": "nosuch" }, { "name": "dup" }] }),
    );
    let instructions = dap.success(
        "setInstructionBreakpoints",
        &json!({ "breakpoints": [{ "instructionReference": "0x08000100", "offset": 4 }] }),
    );
    dap.success("continue", &json!({ "threadId": 1 }));
    let stop = dap.event("stopped");

    assert_eq!(functions["breakpoints"][0]["line"], 10, "{functions}");
    assert_eq!(
        functions["breakpoints"][1]["verified"], false,
        "{functions}"
    );
    assert_eq!(functions["breakpoints"][2]["line"], 12, "{functions}");
    assert_eq!(
        instructions["breakpoints"][0],
        json!({ "id": 3, "verified": true, "instructionReference": "0x8000104" })
    );
    assert_eq!(stop["reason"], "breakpoint", "{stop}");
    assert_eq!(stop["hitBreakpointIds"], json!([1]), "{stop}");
    dap.wait_stderr(r#"-break-insert "nosuch""#);
    dap.wait_stderr(r#"-break-insert "*0x8000104""#);
    assert_eq!(dap.close_input(), Some(0));
}

/// While the target runs, the debug adapter halts it for the change, without a stop for
/// the DAP client, and lets it run again.
#[test]
fn breakpoints_while_running() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success("continue", &json!({ "threadId": 1 }));

    dap.success(
        "setFunctionBreakpoints",
        &json!({ "breakpoints": [{ "name": "main" }] }),
    );
    let stop = dap.event("stopped");

    assert_eq!(stop["reason"], "breakpoint", "{stop}");
    dap.wait_stderr("-exec-continue");
    let stderr = dap.stderr();
    let interrupt = stderr.find("-exec-interrupt").expect(&stderr);
    let insert = stderr.find("-break-insert").expect(&stderr);
    let resume = stderr.rfind("-exec-continue").expect(&stderr);
    assert!(interrupt < insert && insert < resume, "{stderr}");
    assert_eq!(dap.close_input(), Some(0));
}

/// With more locations than hardware breakpoints, GDB refuses to run after `^running`.
/// The DAP client gets the reason and a stop.
#[test]
fn too_many_hardware_breakpoints() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success(
        "setFunctionBreakpoints",
        &json!({ "breakpoints": [{ "name": "dup" }, { "name": "dup" }] }),
    );
    dap.success(
        "setInstructionBreakpoints",
        &json!({ "breakpoints": [{ "instructionReference": "0x08000104" }] }),
    );

    dap.success("continue", &json!({ "threadId": 1 }));
    let output = dap.event("output");
    let stop = dap.event("stopped");

    assert_eq!(output["category"], "important", "{output}");
    assert!(
        output["output"]
            .as_str()
            .unwrap()
            .contains("Command aborted"),
        "{output}"
    );
    assert_eq!(stop["reason"], "exception", "{stop}");
    assert_eq!(stop["text"], "Command aborted.", "{stop}");
    dap.success("stackTrace", &json!({ "threadId": 1 }));
    assert_eq!(dap.close_input(), Some(0));
}

/// With a breakpoint at the program counter, GDB steps over it, cannot insert the
/// breakpoints and stops without a reason. That is no `entry` stop for the DAP client.
#[test]
fn too_many_hardware_breakpoints_after_a_step() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success(
        "setFunctionBreakpoints",
        &json!({ "breakpoints": [{ "name": "dup" }, { "name": "dup" }, { "name": "main" }] }),
    );

    dap.success("continue", &json!({ "threadId": 1 }));
    let output = dap.event("output");
    let stop = dap.event("stopped");

    assert_eq!(output["category"], "stdout", "{output}");
    assert!(
        output["output"].as_str().unwrap().contains("FPB"),
        "{output}"
    );
    assert_eq!(stop["reason"], "exception", "{stop}");
    assert!(
        stop["text"].as_str().unwrap().contains("without a reason"),
        "{stop}"
    );
    assert_eq!(dap.close_input(), Some(0));
}

/// The members of a C++ access group take the place of the group.
#[test]
fn access_groups_are_flattened() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    let object = dap.success("evaluate", &json!({ "expression": "g_object" }));
    let reference = object["variablesReference"].clone();

    let members = dap.success("variables", &json!({ "variablesReference": reference }));
    let set = dap.success(
        "setVariable",
        &json!({ "variablesReference": reference, "name": "y", "value": "9" }),
    );

    assert_eq!(names(&members), ["x", "y"]);
    assert_eq!(set, json!({ "value": "9" }));
    dap.wait_stderr(r#"-var-assign "var1.public.y" "9""#);
    assert_eq!(dap.close_input(), Some(0));
}

/// The locals are variable objects with their children, and the registers skip the
/// gaps of GDB.
#[test]
fn locals_and_registers() {
    let (mut dap, _listener, locals, registers) = scopes();

    let variables = dap.success("variables", &json!({ "variablesReference": locals }));
    let state = dap.success(
        "variables",
        &json!({ "variablesReference": reference(&variables, "state") }),
    );
    let flags = dap.success(
        "variables",
        &json!({ "variablesReference": reference(&state, "flags") }),
    );
    let values = dap.success("variables", &json!({ "variablesReference": registers }));

    assert_eq!(names(&variables), ["count", "state", "node"]);
    assert_eq!(
        variables["variables"][0],
        json!({ "name": "count", "value": "42", "type": "int", "variablesReference": 0 })
    );
    assert_eq!(names(&state), ["loops", "flags"]);
    assert_eq!(names(&flags), ["0", "1", "2"]);
    assert_eq!(names(&values), ["r0", "r1", "sp", "lr", "pc", "xPSR"]);
    assert_eq!(values["variables"][2]["value"], "0x20001000", "{values}");
    for command in [
        "-stack-list-variables --thread 1 --frame 0 --no-values",
        r#"-var-create --thread 1 --frame 0 - * "count""#,
        r#"-var-list-children --all-values "var2" 0 1000"#,
        "-data-list-register-values --thread 1 --frame 0 --skip-unavailable x",
    ] {
        dap.wait_stderr(command);
    }
    assert_eq!(dap.close_input(), Some(0));
}

/// A value that contains itself ends at the depth limit.
#[test]
fn children_end_at_the_depth_limit() {
    let (mut dap, _listener, locals, _) = scopes();
    let variables = dap.success("variables", &json!({ "variablesReference": locals }));
    let mut next = reference(&variables, "node");
    let mut levels = 0;

    while next > 0 {
        let children = dap.success("variables", &json!({ "variablesReference": next }));
        next = reference(&children, "next");
        levels += 1;
        assert!(levels < 100, "no limit");
    }

    assert_eq!(levels, 16);
    assert_eq!(dap.close_input(), Some(0));
}

/// The references end when the target runs, and the next request deletes the old
/// variable objects.
#[test]
fn references_end_when_the_target_runs() {
    let (mut dap, _listener, locals, _) = scopes();
    dap.success("variables", &json!({ "variablesReference": locals }));
    dap.success("continue", &json!({ "threadId": 1 }));
    dap.success("pause", &json!({ "threadId": 1 }));
    dap.event("stopped");

    let message = dap.failure("variables", &json!({ "variablesReference": locals }));
    dap.success(
        "evaluate",
        &json!({ "expression": "count", "frameId": 1_000_000 }),
    );

    assert!(message.contains("unknown variables reference"), "{message}");
    dap.wait_stderr(r#"-var-delete "var1""#);
    assert_eq!(dap.close_input(), Some(0));
}

/// `setVariable` assigns to a local through its variable object and to a register
/// through an expression. A struct is not editable.
#[test]
fn set_variable_writes() {
    let (mut dap, _listener, locals, registers) = scopes();
    dap.success("variables", &json!({ "variablesReference": locals }));
    dap.success("variables", &json!({ "variablesReference": registers }));

    let local = dap.success(
        "setVariable",
        &json!({ "variablesReference": locals, "name": "count", "value": "5" }),
    );
    let register = dap.success(
        "setVariable",
        &json!({ "variablesReference": registers, "name": "r0", "value": "7" }),
    );
    let structure = dap.failure(
        "setVariable",
        &json!({ "variablesReference": locals, "name": "state", "value": "1" }),
    );
    let unknown = dap.failure(
        "setVariable",
        &json!({ "variablesReference": registers, "name": "r99", "value": "1" }),
    );

    assert_eq!(local, json!({ "value": "5" }));
    assert_eq!(register, json!({ "value": "7" }));
    assert!(structure.contains("not editable"), "{structure}");
    assert!(unknown.contains("unknown register"), "{unknown}");
    dap.wait_stderr(r#"-var-assign "var1" "5""#);
    dap.wait_stderr(r#"-data-evaluate-expression --thread 1 --frame 0 "$r0 = 7""#);
    assert_eq!(dap.close_input(), Some(0));
}

/// `evaluate` gives values with children, and GDB refuses an assignment because the
/// debug adapter turns the writes off for the evaluation.
#[test]
fn evaluate_is_read_only() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    let frame = json!(1_000_000);

    let sum = dap.success(
        "evaluate",
        &json!({ "expression": "count + 1", "frameId": frame, "context": "watch" }),
    );
    let state = dap.success(
        "evaluate",
        &json!({ "expression": "state", "context": "hover" }),
    );
    let assignment = dap.failure(
        "evaluate",
        &json!({ "expression": "count = 5", "frameId": frame }),
    );
    let register = dap.failure(
        "evaluate",
        &json!({ "expression": "$r0 = 5", "context": "repl" }),
    );
    let unknown = dap.failure("evaluate", &json!({ "expression": "nosuch" }));

    assert_eq!(
        sum,
        json!({ "result": "43", "type": "int", "variablesReference": 0 })
    );
    assert!(state["variablesReference"].as_i64().unwrap() > 0, "{state}");
    assert!(
        assignment.contains("Writing to memory is not allowed"),
        "{assignment}"
    );
    assert!(
        register.contains("Writing to registers is not allowed"),
        "{register}"
    );
    assert!(unknown.contains("No symbol \"nosuch\""), "{unknown}");
    for command in [
        "-gdb-set may-call-functions off",
        "-gdb-set may-write-memory off",
        "-gdb-set may-write-registers off",
        r#"-var-create --thread 1 --frame 0 - * "count + 1""#,
        "-gdb-set may-write-memory on",
    ] {
        dap.wait_stderr(command);
    }
    // Each evaluation sends "off" and then "on". A separate thread copies the log, so
    // wait until each "off" has its "on" before the order is checked.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stderr = loop {
        let stderr = dap.stderr();
        let off = stderr.matches("may-write-memory off").count();
        if stderr.matches("may-write-memory on").count() >= off
            || std::time::Instant::now() > deadline
        {
            break stderr;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(
        stderr.rfind("may-write-memory on") > stderr.rfind("may-write-memory off"),
        "{stderr}"
    );
    assert_eq!(dap.close_input(), Some(0));
}

/// The capabilities name the requests of this module.
#[test]
fn capabilities_of_the_views() {
    let mut dap = Dap::fake(&[]);

    let capabilities = dap.initialize();

    for capability in [
        "supportsRestartRequest",
        "supportsSteppingGranularity",
        "supportsFunctionBreakpoints",
        "supportsInstructionBreakpoints",
        "supportsSetVariable",
        "supportsEvaluateForHovers",
    ] {
        assert_eq!(capabilities[capability], true, "{capability}");
    }
    assert_eq!(dap.close_input(), Some(0));
}

/// A DAP client that counts lines from 0 sends line 11 for line 12 of GDB and gets the
/// line of GDB minus 1 back.
#[test]
fn breakpoint_lines_follow_the_client_base() {
    let (_listener, address) = super::gdb_port();
    let mut dap = Dap::fake(&[]);
    dap.success(
        "initialize",
        &json!({ "adapterID": "ocdctl", "linesStartAt1": false }),
    );
    dap.success("attach", &json!({ "gdbAddress": address }));

    let body = dap.success(
        "setBreakpoints",
        &json!({ "source": { "path": "/src/main.c" }, "breakpoints": [{ "line": 11 }] }),
    );

    assert_eq!(body["breakpoints"][0]["line"], 11, "{body}");
    dap.wait_stderr(r#"-break-insert --source "/src/main.c" --line 12"#);
    assert_eq!(dap.close_input(), Some(0));
}
