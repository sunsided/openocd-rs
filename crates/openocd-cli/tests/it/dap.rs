//! `ocdctl dap`: the debug adapter as a child process with piped standard streams.
//!
//! The tests use the stand-in `fake-gdb` with `--gdb`, also where a real GDB is on
//! `PATH`. The launch tests use `fake-openocd` as OpenOCD. Each byte of the standard
//! output must be a DAP message: the reader fails a test on each other byte.
//!
//! The test client sends the requests in the sequence of VS Code: `initialize`, then
//! `launch` or `attach`, then the configuration after the `initialized` event, then
//! `configurationDone`.

mod rtt;
mod swo;
mod views;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::tool::{PATIENCE, accepts, command, fake_gdb, wait_until, with_fake};

/// A running `ocdctl dap` process.
pub struct Dap {
    /// The process.
    child: Child,
    /// The standard input. `None` after [`Dap::close_input`].
    stdin: Option<ChildStdin>,
    /// The messages of the standard output, from a reader thread.
    messages: Receiver<Value>,
    /// The events that arrived before the response of a request.
    events: VecDeque<Value>,
    /// The text of the standard error, from a reader thread.
    stderr: Arc<Mutex<String>>,
    /// The sequence number of the next request.
    next_seq: u64,
}

impl Dap {
    /// Starts `command` with piped standard streams.
    pub fn start(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || read_messages(stdout, &sender));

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
            messages,
            events: VecDeque::new(),
            stderr,
            next_seq: 1,
        }
    }

    /// Starts `ocdctl dap` with the stand-in GDB and the environment `environment`.
    pub fn fake(environment: &[(&str, &str)]) -> Self {
        let mut command = command();
        command.arg("dap").arg("--gdb").arg(fake_gdb());
        command.envs(environment.iter().copied());

        Self::start(&mut command)
    }

    /// Starts `ocdctl -v dap` with the stand-ins for OpenOCD and GDB.
    pub fn with_fake_openocd() -> Self {
        Self::start(with_fake().args(["-v", "dap", "--gdb"]).arg(fake_gdb()))
    }

    /// Sends the request `command` with `arguments`. Returns its sequence number.
    pub fn send(&mut self, command: &str, arguments: &Value) -> u64 {
        let seq = self.next_seq;
        self.next_seq = seq.checked_add(1).unwrap();
        let body =
            json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments })
                .to_string();
        self.write_raw(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));

        seq
    }

    /// Writes `text` to the standard input.
    pub fn write_raw(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Reads the next message of the standard output.
    fn receive(&self) -> Value {
        self.messages
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("no message; stderr: {}", self.stderr()))
    }

    /// Sends a request and returns its response. Keeps the events before it.
    pub fn request(&mut self, command: &str, arguments: &Value) -> Value {
        let seq = self.send(command, arguments);

        loop {
            let message = self.receive();

            if message["type"] == "event" {
                self.events.push_back(message);
                continue;
            }

            assert_eq!(message["type"], "response", "{message}");
            assert_eq!(message["request_seq"], seq, "{message}");
            assert_eq!(message["command"], command, "{message}");
            return message;
        }
    }

    /// Sends a request and returns the body of its response, which must be successful.
    pub fn success(&mut self, command: &str, arguments: &Value) -> Value {
        let response = self.request(command, arguments);
        assert_eq!(response["success"], true, "{response}");

        response.get("body").cloned().unwrap_or(Value::Null)
    }

    /// Sends a request and returns the message of its response, which must fail.
    pub fn failure(&mut self, command: &str, arguments: &Value) -> String {
        let response = self.request(command, arguments);
        assert_eq!(response["success"], false, "{response}");

        response["message"].as_str().unwrap().to_owned()
    }

    /// Returns the next event with the name `name`. Drops the events before it.
    pub fn event(&mut self, name: &str) -> Value {
        loop {
            let message = self.events.pop_front().unwrap_or_else(|| self.receive());

            assert_eq!(message["type"], "event", "{message}");
            if message["event"] == name {
                return message.get("body").cloned().unwrap_or(Value::Null);
            }
        }
    }

    /// Sends `initialize` and returns the capabilities.
    pub fn initialize(&mut self) -> Value {
        self.success(
            "initialize",
            &json!({ "clientID": "test", "adapterID": "ocdctl", "linesStartAt1": true }),
        )
    }

    /// Returns the text of the standard error until now.
    pub fn stderr(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    /// Waits until the standard error has `text`.
    pub fn wait_stderr(&self, text: &str) {
        wait_until(text, || self.stderr().contains(text));
    }

    /// Closes the standard input and returns the exit code. No message may follow.
    pub fn close_input(&mut self) -> Option<i32> {
        drop(self.stdin.take());

        let code = self.wait();
        let rest: Vec<Value> = self.messages.try_iter().collect();
        assert!(rest.is_empty(), "messages after the end: {rest:?}");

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
                panic!("the debug adapter did not end; stderr: {}", self.stderr());
            }

            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Reads DAP messages from `stdout` and sends them to `sender`. Panics on bytes that are
/// not a DAP message.
fn read_messages(mut stdout: impl BufRead, sender: &mpsc::Sender<Value>) {
    loop {
        let mut header = String::new();
        if stdout.read_line(&mut header).unwrap() == 0 {
            return;
        }

        let length: usize = header
            .strip_prefix("Content-Length: ")
            .and_then(|value| value.trim_end().parse().ok())
            .unwrap_or_else(|| panic!("not a DAP header: {header:?}"));
        let mut empty = String::new();
        stdout.read_line(&mut empty).unwrap();
        assert_eq!(empty, "\r\n", "no empty line after the header");

        let mut body = vec![0; length];
        stdout.read_exact(&mut body).unwrap();
        let message: Value = serde_json::from_slice(&body).unwrap();
        assert!(message["seq"].is_u64(), "{message}");

        if sender.send(message).is_err() {
            return;
        }
    }
}

/// A TCP port that accepts connections and does nothing else: the GDB port for the
/// stand-in GDB.
pub fn gdb_port() -> (TcpListener, String) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();

    (listener, address)
}

/// Finds the GDB port in the log of a session that the tool wrote with `-v`.
pub fn session_gdb_port(log: &str) -> u16 {
    let (before, _) = log
        .split_once(" for gdb connections")
        .unwrap_or_else(|| panic!("no GDB port line in: {log}"));
    let (_, port) = before.rsplit_once(' ').unwrap();

    port.parse().expect(port)
}

/// Starts the debug adapter with the stand-in GDB, attaches it to a fake GDB port and
/// sends `configurationDone`.
pub fn attached() -> (Dap, TcpListener) {
    let (listener, address) = gdb_port();
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    dap.success(
        "attach",
        &json!({ "gdbAddress": address, "program": "/src/fw.elf" }),
    );
    dap.event("initialized");
    dap.success("configurationDone", &json!({}));

    (dap, listener)
}

/// `initialize` starts GDB, checks its version and declares the capabilities.
#[test]
fn initialize_starts_gdb() {
    let mut dap = Dap::fake(&[]);

    let capabilities = dap.initialize();

    assert_eq!(capabilities["supportsConfigurationDoneRequest"], true);
    for capability in [
        "supportsReadMemoryRequest",
        "supportsWriteMemoryRequest",
        "supportsDisassembleRequest",
    ] {
        assert_eq!(capabilities[capability], true, "{capability}");
    }
    dap.wait_stderr("gdb: 1-gdb-version");
    dap.wait_stderr("gdb: 2-gdb-set mi-async on");
    assert_eq!(dap.success("threads", &json!({})), json!({ "threads": [] }));
    assert_eq!(dap.close_input(), Some(0));
    dap.wait_stderr("-gdb-exit");
}

/// A GDB before version 9 is refused with a clear message.
#[test]
fn old_gdb_is_refused() {
    for (behaviour, text) in [("old", "version 8.3"), ("no-mi3", "ended at the start")] {
        let mut dap = Dap::fake(&[("FAKE_GDB", behaviour)]);

        let message = dap.failure("initialize", &json!({}));

        assert!(message.contains(text), "{behaviour}: {message}");
        assert!(message.contains("GDB 9 or later"), "{behaviour}: {message}");
        assert!(
            dap.failure("attach", &json!({})).contains("initialize"),
            "{behaviour}: attach without GDB"
        );
        assert_eq!(dap.close_input(), Some(0), "{behaviour}");
    }
}

/// A missing GDB gives a failed `initialize`, with `--gdb` and with the search on PATH.
#[test]
fn missing_gdb_is_reported() {
    let empty = std::env::temp_dir().join(format!("ocdctl-dap-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();

    let mut named = Dap::start(command().args(["dap", "--gdb", "/no/such/gdb"]));
    let mut searched = Dap::start(command().arg("dap").env("PATH", &empty));

    let named_message = named.failure("initialize", &json!({}));
    let searched_message = searched.failure("initialize", &json!({}));

    assert!(named_message.contains("/no/such/gdb"), "{named_message}");
    assert!(
        searched_message.contains("no GDB found on PATH"),
        "{searched_message}"
    );
    assert!(
        searched_message.contains("gdb-multiarch"),
        "{searched_message}"
    );
    assert_eq!(named.close_input(), Some(0));
    assert_eq!(searched.close_input(), Some(0));
    std::fs::remove_dir_all(&empty).unwrap();
}

/// `attach` connects GDB to the GDB port and loads the program. `disconnect` detaches
/// and ends GDB.
#[test]
fn attach_and_disconnect() {
    let (mut dap, _listener) = attached();

    let threads = dap.success("threads", &json!({}));
    assert_eq!(
        threads,
        json!({ "threads": [{ "id": 1, "name": "Remote target" }] })
    );

    assert_eq!(dap.success("disconnect", &json!({})), Value::Null);
    assert_eq!(dap.wait(), Some(0));

    for expected in [
        r#"-file-exec-and-symbols "/src/fw.elf""#,
        "-target-select extended-remote",
        "-target-detach",
        "-gdb-exit",
    ] {
        dap.wait_stderr(expected);
    }
}

/// `attach` to a port without a listener fails, and the debug adapter continues.
#[test]
fn attach_to_a_closed_port_fails() {
    let (listener, address) = gdb_port();
    drop(listener);
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    let message = dap.failure("attach", &json!({ "gdbAddress": address }));

    assert!(message.contains(&address), "{message}");
    assert_eq!(dap.success("threads", &json!({})), json!({ "threads": [] }));
    assert_eq!(dap.close_input(), Some(0));
}

/// An address with characters outside host:port is refused before GDB gets it, so it
/// cannot add a second GDB command.
#[test]
fn attach_refuses_a_bad_address() {
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    for address in [
        "\"127.0.0.1:3333\"",
        "127.0.0.1:3333\n-gdb-exit",
        "host port",
        "",
    ] {
        let message = dap.failure("attach", &json!({ "gdbAddress": address }));

        assert!(message.contains("host:port"), "{message}");
    }

    assert_eq!(dap.close_input(), Some(0));
}

/// An unknown request and a message that is not JSON give no end of the debug adapter.
#[test]
fn bad_requests_do_not_stop_the_debug_adapter() {
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    dap.write_raw("Content-Length: 8\r\n\r\nnot json");
    let message = dap.failure("completions", &json!({ "text": "x" }));
    let launch = dap.failure("launch", &json!({ "openocdArgs": ["-x", "1"] }));
    let flash = dap.failure(
        "launch",
        &json!({ "openocdArgs": ["-c", "init"], "flash": true }),
    );

    assert!(message.contains("completions"), "{message}");
    assert!(launch.contains("-x"), "{launch}");
    assert!(flash.contains("flash needs program"), "{flash}");
    dap.wait_stderr("not JSON");
    assert_eq!(dap.close_input(), Some(0));
}

/// `-f`, `-c` and `--attach` on the command line are a usage error for `dap`.
#[test]
fn session_options_are_refused() {
    let run = super::tool::ocdctl(&["-c", "init", "dap"]);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("launch"), "{}", run.stderr);
}

/// `launch` starts a session with a GDB port and connects GDB to that port. `disconnect`
/// stops GDB and OpenOCD.
#[test]
fn launch_starts_a_session_for_gdb() {
    let mut dap = Dap::with_fake_openocd();
    dap.initialize();

    dap.success(
        "launch",
        &json!({ "openocdArgs": ["-c", "init"], "program": "fw.elf" }),
    );
    dap.event("initialized");
    dap.success("configurationDone", &json!({}));

    dap.wait_stderr(" for gdb connections");
    let port = session_gdb_port(&dap.stderr());
    dap.wait_stderr(&format!("-target-select extended-remote 127.0.0.1:{port}"));

    dap.success("disconnect", &json!({ "terminateDebuggee": true }));
    assert_eq!(dap.wait(), Some(0));
    dap.wait_stderr("openocd: shutdown command invoked");
    wait_until("the stand-in is gone", || !accepts(port));
}

/// The end of the input stops the session that `launch` started.
#[test]
fn end_of_input_stops_the_session() {
    let mut dap = Dap::with_fake_openocd();
    dap.initialize();
    dap.success("launch", &json!({ "openocdArgs": ["-c", "init"] }));
    dap.event("initialized");
    dap.wait_stderr(" for gdb connections");
    let port = session_gdb_port(&dap.stderr());

    assert_eq!(dap.close_input(), Some(0), "{}", dap.stderr());
    dap.wait_stderr("openocd: shutdown command invoked");
    wait_until("the stand-in is gone", || !accepts(port));
}

/// The terminate signal stops the session with the exit code 130.
#[cfg(unix)]
#[test]
fn terminate_signal_stops_the_session() {
    let mut dap = Dap::with_fake_openocd();
    dap.initialize();
    dap.success("launch", &json!({ "openocdArgs": ["-c", "init"] }));
    dap.wait_stderr(" for gdb connections");
    let port = session_gdb_port(&dap.stderr());

    let kill = Command::new("kill")
        .args(["-TERM", &dap.child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success(), "kill failed");

    assert_eq!(dap.wait(), Some(130), "{}", dap.stderr());
    wait_until("the stand-in is gone", || !accepts(port));
}

/// After `configurationDone`, the target that GDB halted at the connection is reported
/// as a stop with the reason `entry`.
#[test]
fn configuration_done_reports_the_entry_stop() {
    let (mut dap, _listener) = attached();

    let stop = dap.event("stopped");

    assert_eq!(
        stop,
        json!({ "reason": "entry", "threadId": 1, "allThreadsStopped": true })
    );
    assert_eq!(dap.close_input(), Some(0));
}

/// `continue` lets the target run without a `continued` event. `pause` halts it, and a
/// `stopped` event with the reason `pause` follows.
#[test]
fn continue_and_pause() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let resumed = dap.success("continue", &json!({ "threadId": 1 }));
    dap.success("pause", &json!({ "threadId": 1 }));
    let stop = dap.event("stopped");

    assert_eq!(resumed, json!({ "allThreadsContinued": true }));
    assert_eq!(stop["reason"], "pause", "{stop}");
    assert_eq!(stop["threadId"], 1, "{stop}");
    assert!(
        !dap.events.iter().any(|event| event["event"] == "continued"),
        "{:?}",
        dap.events
    );
    assert_eq!(dap.close_input(), Some(0));
}

/// `next`, `stepIn` and `stepOut` send their GDB commands for the thread, and each step
/// gives a `stopped` event with the reason `step`.
#[test]
fn steps_give_stops() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    for (request, granularity, command) in [
        ("next", "statement", "-exec-next --thread 1"),
        ("stepIn", "statement", "-exec-step --thread 1"),
        ("next", "instruction", "-exec-next-instruction --thread 1"),
        ("stepIn", "instruction", "-exec-step-instruction --thread 1"),
        ("stepOut", "statement", "-exec-finish --thread 1"),
    ] {
        dap.success(
            request,
            &json!({ "threadId": 1, "granularity": granularity }),
        );
        let stop = dap.event("stopped");

        assert_eq!(stop["reason"], "step", "{request}: {stop}");
        dap.wait_stderr(command);
    }

    assert_eq!(dap.close_input(), Some(0));
}

/// `stackTrace` gives the frames with the source of GDB.
#[test]
fn stack_trace_has_the_source() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let body = dap.success(
        "stackTrace",
        &json!({ "threadId": 1, "startFrame": 0, "levels": 20 }),
    );
    let frames = body["stackFrames"].as_array().unwrap();

    assert_eq!(frames.len(), 2, "{body}");
    assert_eq!(frames[0]["name"], "main");
    assert_eq!(frames[0]["line"], 10);
    assert_eq!(frames[0]["source"]["path"], "/src/main.c");
    assert_eq!(frames[1]["line"], 0);
    dap.wait_stderr("-stack-list-frames --thread 1 0 19");
    assert_eq!(dap.close_input(), Some(0));
}

/// `restart` resets the target through GDB while it runs, then reports the stop.
#[test]
fn restart_resets_the_target() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success("continue", &json!({ "threadId": 1 }));

    dap.success("restart", &json!({}));
    let stop = dap.event("stopped");
    let stop = if stop["reason"] == "pause" {
        dap.event("stopped")
    } else {
        stop
    };

    assert_eq!(stop["reason"], "entry", "{stop}");
    for expected in [
        "-exec-interrupt",
        r#"-interpreter-exec console "monitor reset halt""#,
        r#"-interpreter-exec console "maintenance flush register-cache""#,
    ] {
        dap.wait_stderr(expected);
    }
    assert_eq!(dap.close_input(), Some(0));
}

/// `disconnect` while the target runs halts it first, because GDB refuses the detach of
/// a running target.
#[test]
fn disconnect_halts_a_running_target() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success("continue", &json!({ "threadId": 1 }));

    dap.success("disconnect", &json!({}));

    assert_eq!(dap.wait(), Some(0));
    dap.wait_stderr("-gdb-exit");
    let stderr = dap.stderr();
    let interrupt = stderr.find("-exec-interrupt").expect(&stderr);
    let detach = stderr.find("-target-detach").expect(&stderr);
    assert!(interrupt < detach, "{stderr}");
    assert!(!stderr.contains("cannot detach"), "{stderr}");
}

/// While the target runs, GDB refuses `-thread-info`. `threads` then gives the list of
/// the last stop.
#[test]
fn threads_while_running_come_from_the_last_stop() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    let halted = dap.success("threads", &json!({}));

    dap.success("continue", &json!({ "threadId": 1 }));
    let running = dap.success("threads", &json!({}));

    assert_eq!(running, halted);
    assert_eq!(dap.close_input(), Some(0));
}

/// A page of `stackTrace` after the last frame is empty, as a DAP client expects.
#[test]
fn stack_trace_after_the_last_frame_is_empty() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let body = dap.success(
        "stackTrace",
        &json!({ "threadId": 1, "startFrame": 20, "levels": 20 }),
    );

    assert_eq!(body, json!({ "stackFrames": [] }));
    assert_eq!(dap.close_input(), Some(0));
}

/// `launch` with `flash` asks OpenOCD to write the program. The stand-in gives no valid
/// reply to the capability check of `program`, so the request fails after the session
/// started. `disconnect` still stops the session.
#[test]
fn failed_flash_still_stops_the_session() {
    let mut dap = Dap::with_fake_openocd();
    dap.initialize();

    let message = dap.failure(
        "launch",
        &json!({ "openocdArgs": ["-c", "init"], "program": "fw.elf", "flash": true }),
    );
    dap.wait_stderr(" for gdb connections");
    let port = session_gdb_port(&dap.stderr());

    assert!(message.contains("flash"), "{message}");
    assert!(!dap.stderr().contains("-target-select"), "{}", dap.stderr());
    dap.success("disconnect", &json!({}));
    assert_eq!(dap.wait(), Some(0));
    dap.wait_stderr("openocd: shutdown command invoked");
    wait_until("the stand-in is gone", || !accepts(port));
}

/// Run control before `attach` is refused, and nothing reaches GDB.
#[test]
fn run_control_needs_a_target() {
    let mut dap = Dap::fake(&[]);
    dap.initialize();

    for request in [
        "continue",
        "pause",
        "next",
        "stepIn",
        "stepOut",
        "restart",
        "stackTrace",
    ] {
        let message = dap.failure(request, &json!({ "threadId": 1 }));

        assert!(message.contains("launch or attach"), "{request}: {message}");
    }

    assert!(!dap.stderr().contains("-exec"), "{}", dap.stderr());
    assert_eq!(dap.close_input(), Some(0));
}

/// With a real GDB on `PATH`, `initialize` passes the version check. No target is
/// necessary: the dummy adapter of OpenOCD opens no GDB port.
#[test]
#[ignore = "needs gdb-multiarch, arm-none-eabi-gdb or gdb on PATH"]
fn live_gdb_initialize() {
    let mut dap = Dap::start(Command::new(env!("CARGO_BIN_EXE_ocdctl")).arg("dap"));

    dap.initialize();

    assert_eq!(dap.success("disconnect", &json!({})), Value::Null);
    assert_eq!(dap.wait(), Some(0), "{}", dap.stderr());
}

/// `readMemory` gives the readable bytes from the start in base64 and counts the rest.
/// A start that GDB cannot read gives only unreadable bytes.
#[test]
fn read_memory_gives_the_readable_part() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let edge = dap.success(
        "readMemory",
        &json!({ "memoryReference": "0x20000ff0", "offset": 12, "count": 8 }),
    );
    let outside = dap.success(
        "readMemory",
        &json!({ "memoryReference": "0x40000000", "count": 4 }),
    );
    let too_large = dap.failure(
        "readMemory",
        &json!({ "memoryReference": "0x20000000", "count": 1_000_000 }),
    );

    assert_eq!(
        edge,
        json!({ "address": "0x20000ffc", "data": "/P3+/w==", "unreadableBytes": 4 })
    );
    assert_eq!(
        outside,
        json!({ "address": "0x40000000", "data": "", "unreadableBytes": 4 })
    );
    assert!(too_large.contains("limit"), "{too_large}");
    dap.wait_stderr("-data-read-memory-bytes 0x20000ffc 8");
    assert_eq!(dap.close_input(), Some(0));
}

/// `writeMemory` writes the decoded bytes, and a read gives them back. GDB refuses a write
/// to flash, and the debug adapter refuses data that is not base64.
#[test]
fn write_memory_writes_ram_only() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let written = dap.success(
        "writeMemory",
        &json!({ "memoryReference": "0x20000010", "data": "AQID" }),
    );
    let read = dap.success(
        "readMemory",
        &json!({ "memoryReference": "0x20000010", "count": 3 }),
    );
    let flash = dap.failure(
        "writeMemory",
        &json!({ "memoryReference": "0x08000000", "data": "AQID" }),
    );
    let garbage = dap.failure(
        "writeMemory",
        &json!({ "memoryReference": "0x20000010", "data": "not base64!" }),
    );

    assert_eq!(written, json!({ "bytesWritten": 3 }));
    assert_eq!(read["data"], "AQID");
    assert!(flash.contains("flash memory"), "{flash}");
    assert!(garbage.contains("base64"), "{garbage}");
    dap.wait_stderr("-data-write-memory-bytes 0x20000010 010203");
    assert_eq!(dap.close_input(), Some(0));
}

/// Memory requests need a halted target, as GDB does.
#[test]
fn memory_needs_a_halted_target() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");
    dap.success("continue", &json!({ "threadId": 1 }));

    for (request, arguments) in [
        (
            "readMemory",
            json!({ "memoryReference": "0x20000000", "count": 4 }),
        ),
        (
            "writeMemory",
            json!({ "memoryReference": "0x20000000", "data": "AA==" }),
        ),
        (
            "disassemble",
            json!({ "memoryReference": "0x08000100", "instructionCount": 1 }),
        ),
    ] {
        let message = dap.failure(request, &arguments);

        assert!(message.contains("pause"), "{request}: {message}");
    }

    assert!(!dap.stderr().contains("-data-"), "{}", dap.stderr());
    assert_eq!(dap.close_input(), Some(0));
}

/// `disassemble` gives exactly `instructionCount` instructions around the address, with
/// the source lines of GDB. Positions that GDB cannot read are invalid instructions.
#[test]
fn disassemble_gives_the_window() {
    let (mut dap, _listener) = attached();
    dap.event("stopped");

    let body = dap.success(
        "disassemble",
        &json!({ "memoryReference": "0x08000100", "instructionOffset": -2, "instructionCount": 6 }),
    );
    let outside = dap.success(
        "disassemble",
        &json!({ "memoryReference": "0x40000000", "instructionCount": 2 }),
    );
    let instructions = body["instructions"].as_array().unwrap();
    let addresses: Vec<&str> = instructions
        .iter()
        .map(|instruction| instruction["address"].as_str().unwrap())
        .collect();

    assert_eq!(
        addresses,
        [
            "0x080000fc",
            "0x080000fe",
            "0x08000100",
            "0x08000102",
            "0x08000104",
            "0x08000106"
        ]
    );
    assert_eq!(instructions[0].get("line"), None, "{body}");
    assert_eq!(instructions[2]["line"], 10, "{body}");
    assert_eq!(instructions[2]["location"]["path"], "/src/main.c", "{body}");
    assert_eq!(instructions[2]["instructionBytes"], "00 00", "{body}");
    assert_eq!(outside["instructions"][1]["presentationHint"], "invalid");
    dap.wait_stderr("-data-disassemble -s 0x80000f8 -e 0x8000100 -- 5");
    dap.wait_stderr("-data-disassemble -s 0x8000100 -e 0x8000110 -- 5");
    assert_eq!(dap.close_input(), Some(0));
}

/// A DAP client that counts lines from 0 gets the lines of GDB minus 1.
#[test]
fn lines_follow_the_client_base() {
    let (_listener, address) = gdb_port();
    let mut dap = Dap::fake(&[]);
    dap.success(
        "initialize",
        &json!({ "adapterID": "ocdctl", "linesStartAt1": false, "columnsStartAt1": false }),
    );
    dap.success("attach", &json!({ "gdbAddress": address }));
    dap.success("configurationDone", &json!({}));
    dap.event("stopped");

    let body = dap.success("stackTrace", &json!({ "threadId": 1 }));

    assert_eq!(body["stackFrames"][0]["line"], 9, "{body}");
    assert_eq!(body["stackFrames"][0]["column"], 0, "{body}");
    assert_eq!(dap.close_input(), Some(0));
}
