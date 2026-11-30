//! `ocdctl mcp`: the MCP server as a child process with piped standard input and output.
//!
//! The attach tests use the scripted server, so that they can check each Tcl command that
//! arrives. The session tests use the stand-in `fake-openocd`. Each line of the standard
//! output must be a JSON-RPC message: the helper fails a test on each other line.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use serde_json::{Value, json};

use super::server::{Script, Server};
use super::tool::{PATIENCE, accepts, command, tcl_port, wait_until, with_fake};

/// The tools of the scope `inspect`, in the sequence of `tools/list`.
pub const INSPECT_TOOLS: [&str; 11] = [
    "version",
    "status",
    "targets",
    "target_state",
    "read_memory",
    "read_registers",
    "flash_banks",
    "adapters",
    "transports",
    "configs",
    "capabilities",
];

/// The options that enable each scope.
pub const ALL_SCOPES: [&str; 8] = [
    "--allow",
    "control",
    "--allow",
    "memory-write",
    "--allow",
    "flash",
    "--allow",
    "raw-command",
];

/// For each opt-in scope: one of its tools and valid arguments for it.
pub fn one_tool_per_scope() -> [(&'static str, Value); 4] {
    [
        ("halt", json!({})),
        (
            "write_memory",
            json!({ "address": "0x20000000", "values": [1] }),
        ),
        ("program", json!({ "image": "fw.elf" })),
        ("rpc", json!({ "tcl": "version" })),
    ]
}

/// A running `ocdctl mcp` process.
pub struct Mcp {
    /// The process.
    child: Child,
    /// The standard input of the process. `None` after [`Mcp::close_input`].
    stdin: Option<ChildStdin>,
    /// The lines of the standard output, from a reader thread.
    lines: Receiver<String>,
    /// The text of the standard error, from a reader thread.
    stderr: Arc<Mutex<String>>,
    /// The id of the next request.
    next_id: u64,
}

impl Mcp {
    /// Starts `command` with piped standard streams.
    pub fn start(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });

        let stderr = Arc::new(Mutex::new(String::new()));
        let shared = Arc::clone(&stderr);
        let mut pipe = child.stderr.take().unwrap();
        thread::spawn(move || {
            let mut buffer = [0_u8; 1024];
            while let Ok(count @ 1..) = pipe.read(&mut buffer) {
                shared
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buffer[..count]));
            }
        });

        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            stderr,
            next_id: 1,
        }
    }

    /// Starts `ocdctl mcp` attached to `server`, with the extra arguments `arguments`.
    pub fn attach(server: &Server, arguments: &[&str]) -> Self {
        Self::start(
            command()
                .args(["--attach", &server.address(), "mcp"])
                .args(arguments),
        )
    }

    /// Writes one line to the standard input.
    pub fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    /// Reads the next message of the standard output. It must be JSON-RPC 2.0.
    pub fn receive(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("no message; stderr: {}", self.stderr()));
        let message: Value =
            serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON on stdout: {line}"));

        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        message
    }

    /// Sends the request `method` with `params` and returns the complete response.
    pub fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id = id.checked_add(1).unwrap();
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send_line(&request.to_string());

        let response = self.receive();
        assert_eq!(response["id"], id, "{response}");
        response
    }

    /// Runs the lifecycle start: `initialize`, then `notifications/initialized`.
    /// Returns the result of `initialize`.
    pub fn initialize(&mut self) -> Value {
        let response = self.request(
            "initialize",
            &json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0.0" },
            }),
        );
        self.send_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);

        response["result"].clone()
    }

    /// Returns the names of the tools in `tools/list`.
    pub fn tool_names(&mut self) -> Vec<String> {
        let response = self.request("tools/list", &json!({}));

        response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Calls the tool `name` and returns the complete response.
    pub fn call(&mut self, name: &str, arguments: &Value) -> Value {
        self.request(
            "tools/call",
            &json!({ "name": name, "arguments": arguments }),
        )
    }

    /// Returns the text of the standard error until now.
    pub fn stderr(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    /// Closes the standard input, waits for the end of the process and returns its exit
    /// code. The standard output must have no other line.
    pub fn close_input(&mut self) -> Option<i32> {
        drop(self.stdin.take());

        let code = self.wait();
        let rest: Vec<String> = self.lines.try_iter().collect();
        assert!(rest.is_empty(), "lines after the end: {rest:?}");

        code
    }

    /// Waits for the end of the process and returns its exit code. Kills the process
    /// and fails when it does not end in [`PATIENCE`].
    pub fn wait(&mut self) -> Option<i32> {
        let start = Instant::now();

        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }

            if start.elapsed() > PATIENCE {
                self.child.kill().unwrap();
                panic!("the server did not end; stderr: {}", self.stderr());
            }

            thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// Returns the text of the first content block of a tool result.
pub fn text_of(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text: {response}"))
        .to_owned()
}

/// Asserts that `response` refuses the call as a call to an unknown tool.
pub fn assert_unknown_tool(response: &Value, name: &str) {
    assert!(
        response.get("error").is_some() || response["result"]["isError"] == true,
        "{name} is not refused: {response}"
    );
    assert!(response.to_string().contains(name), "{response}");
}

/// `initialize` gives the server name, the tool capability and a protocol revision.
#[test]
fn initialize_describes_the_server() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);

    let result = mcp.initialize();

    assert_eq!(result["serverInfo"]["name"], "ocdctl", "{result}");
    assert!(result["capabilities"]["tools"].is_object(), "{result}");
    assert!(result["protocolVersion"].is_string(), "{result}");
    assert_eq!(mcp.request("ping", &json!({}))["result"], json!({}));
    assert_eq!(mcp.close_input(), Some(0));
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

/// Without `--allow`, only the tools of `inspect` exist. Each scope adds its tools.
#[test]
fn listing_follows_the_scopes() {
    let server = Server::start(Script::new());
    let mut default = Mcp::attach(&server, &[]);
    let mut all = Mcp::attach(&server, &ALL_SCOPES);
    let mut flash = Mcp::attach(&server, &["--allow", "flash"]);

    default.initialize();
    all.initialize();
    flash.initialize();

    let all_names = all.tool_names();
    let flash_names = flash.tool_names();

    assert_eq!(default.tool_names(), INSPECT_TOOLS);

    let listed = default.request("tools/list", &json!({}));
    let read_memory = &listed["result"]["tools"][4];
    assert_eq!(read_memory["name"], "read_memory");
    assert_eq!(
        read_memory["inputSchema"]["properties"]["count"]["maximum"],
        1024
    );
    assert_eq!(read_memory["annotations"]["readOnlyHint"], true);
    for (name, _) in one_tool_per_scope() {
        assert!(
            all_names.iter().any(|known| known == name),
            "{name} is absent"
        );
    }
    assert!(
        flash_names.iter().any(|name| name == "program"),
        "{flash_names:?}"
    );
    assert!(
        !flash_names.iter().any(|name| name == "halt"),
        "{flash_names:?}"
    );

    assert_eq!(default.close_input(), Some(0));
    assert_eq!(all.close_input(), Some(0));
    assert_eq!(flash.close_input(), Some(0));
}

/// A tool of each scope that is off is refused, and nothing reaches OpenOCD.
#[test]
fn denied_call_per_scope() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);
    mcp.initialize();

    for (name, arguments) in one_tool_per_scope() {
        assert_unknown_tool(&mcp.call(name, &arguments), name);
    }

    assert_eq!(mcp.close_input(), Some(0));
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

/// One tool of each scope runs the expected Tcl commands.
#[test]
fn one_call_per_scope() {
    let script = Script::new()
        .reply("version", "Open On-Chip Debugger 0.12.0")
        .reply(r#"targets "b.cpu""#, "")
        .reply("halt 2000", "")
        .reply("write_memory 0x20000000 32 {0x1 0xff}", "")
        .reply(r#"program "fw.elf" verify"#, "")
        .reply("set x 1", "1");
    let server = Server::start(script);
    let mut mcp = Mcp::attach(&server, &ALL_SCOPES);
    mcp.initialize();

    let version = mcp.call("version", &json!({}));
    let halt = mcp.call("halt", &json!({ "target": "b.cpu", "wait_seconds": 2 }));
    let write = mcp.call(
        "write_memory",
        &json!({ "address": "0x20000000", "values": [1, "0xff"] }),
    );
    let program = mcp.call("program", &json!({ "image": "fw.elf" }));
    let rpc = mcp.call("rpc", &json!({ "tcl": "set x 1" }));

    for response in [&version, &halt, &write, &program, &rpc] {
        assert_eq!(response["result"]["isError"], false, "{response}");
    }

    assert_eq!(
        version["result"]["structuredContent"]["version"],
        "Open On-Chip Debugger 0.12.0"
    );
    assert_eq!(rpc["result"]["structuredContent"]["reply"], "1");
    assert_eq!(program["result"]["structuredContent"]["verified"], true);
    assert_eq!(mcp.close_input(), Some(0));

    let requests = server.requests();
    for expected in [
        "version",
        r#"targets "b.cpu""#,
        "halt 2000",
        "write_memory 0x20000000 32 {0x1 0xff}",
        r#"program "fw.elf" verify"#,
        "set x 1",
    ] {
        assert!(
            requests.iter().any(|request| request == expected),
            "{expected} is absent: {requests:?}"
        );
    }
}

/// `read_memory` gives the values as hexadecimal text of the width.
#[test]
fn read_memory_gives_hexadecimal_text() {
    let script = Script::new().reply("read_memory 0x8000000 16 2", "0x1 0xabcd");
    let server = Server::start(script);
    let mut mcp = Mcp::attach(&server, &[]);
    mcp.initialize();

    let response = mcp.call(
        "read_memory",
        &json!({ "address": 134_217_728, "count": 2, "width": 16 }),
    );

    assert_eq!(
        response["result"]["structuredContent"]["values"],
        json!(["0x0001", "0xabcd"]),
        "{response}"
    );
    assert_eq!(mcp.close_input(), Some(0));
}

/// An argument out of its bounds is a tool error, and nothing reaches OpenOCD.
#[test]
fn out_of_bounds_argument_is_refused() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);
    mcp.initialize();

    let count = mcp.call("read_memory", &json!({ "address": 0, "count": 100_000 }));
    let address = mcp.call("read_memory", &json!({ "address": "0xZZ", "count": 1 }));
    let extra = mcp.call("version", &json!({ "verbose": true }));

    assert_eq!(count["result"]["isError"], true, "{count}");
    assert!(text_of(&count).contains("`count`"), "{count}");
    assert!(text_of(&address).contains("`address`"), "{address}");
    assert!(text_of(&extra).contains("`verbose`"), "{extra}");
    assert_eq!(mcp.close_input(), Some(0));
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

/// Tcl characters in an argument stay in one quoted word of one command.
#[test]
fn arguments_cannot_add_commands() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);
    mcp.initialize();

    let response = mcp.call("target_state", &json!({ "target": "x; shutdown\n[exit]" }));

    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_eq!(mcp.close_input(), Some(0));
    assert_eq!(server.requests(), [r#""x; shutdown\x0a\[exit\]" curstate"#]);
}

/// A failed command is a tool error with the text of OpenOCD.
#[test]
fn command_error_has_the_text_of_openocd() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &["--allow", "raw-command"]);
    mcp.initialize();

    let response = mcp.call("rpc", &json!({ "tcl": "bogus" }));

    assert_eq!(response["result"]["isError"], true, "{response}");
    assert!(
        text_of(&response).contains("invalid command name \"bogus\""),
        "{response}"
    );
    assert_eq!(mcp.close_input(), Some(0));
}

/// Text that is not JSON does not stop the server, and an unknown method gets an error.
#[test]
fn bad_messages_do_not_stop_the_server() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);
    mcp.initialize();

    mcp.send_line("this is not json");
    let unknown = mcp.request("no/such/method", &json!({}));

    assert!(unknown["error"].is_object(), "{unknown}");
    assert_eq!(mcp.request("ping", &json!({}))["result"], json!({}));
    assert_eq!(mcp.close_input(), Some(0));
}

/// In a session, the end of the input stops OpenOCD in a clean way, and the log goes to
/// the standard error only.
#[test]
fn end_of_input_stops_the_session() {
    let mut mcp = Mcp::start(with_fake().args(["-v", "-c", "init", "mcp"]));
    mcp.initialize();
    assert!(!mcp.tool_names().is_empty(), "no tools");

    assert_eq!(mcp.close_input(), Some(0), "{}", mcp.stderr());

    let stderr = mcp.stderr();
    assert!(
        stderr.contains("openocd: shutdown command invoked"),
        "{stderr}"
    );
    let port = tcl_port(&stderr);
    wait_until("the stand-in is gone", || !accepts(port));
}

/// The terminate signal stops the session while the input is open, with the exit code
/// 130.
#[cfg(unix)]
#[test]
fn terminate_signal_stops_the_session() {
    let mut mcp = Mcp::start(with_fake().args(["-v", "-c", "init", "mcp"]));
    mcp.initialize();
    wait_until("the session is ready", || {
        mcp.stderr().contains("Listening on port")
    });
    let port = tcl_port(&mcp.stderr());

    let kill = Command::new("kill")
        .args(["-TERM", &mcp.child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success(), "kill failed");

    assert_eq!(mcp.wait(), Some(130), "{}", mcp.stderr());
    wait_until("the stand-in is gone", || !accepts(port));
}

/// A client of the revision 2026-07-28 sends no `initialize`: each request names the
/// revision in `_meta`. The server lists the tools and refuses a tool of a scope that is
/// off.
#[test]
fn stateless_revision_needs_no_handshake() {
    let server = Server::start(Script::new());
    let mut mcp = Mcp::attach(&server, &[]);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1.0.0" },
    });

    let listed = mcp.request("tools/list", &json!({ "_meta": meta }));
    let denied = mcp.request(
        "tools/call",
        &json!({ "_meta": meta, "name": "halt", "arguments": {} }),
    );

    assert_eq!(
        listed["result"]["tools"].as_array().map(Vec::len),
        Some(INSPECT_TOOLS.len()),
        "{listed}"
    );
    assert_unknown_tool(&denied, "halt");
    assert_eq!(mcp.close_input(), Some(0));
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}
