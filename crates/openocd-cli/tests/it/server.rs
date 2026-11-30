//! A scripted Tcl-RPC server on localhost that takes the place of OpenOCD.
//!
//! The server knows the wrapper with which the library reads the return code of a command.
//! A test gives the reply for each command, and reads the commands that arrived afterwards.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The byte at the end of each Tcl-RPC frame.
const TERMINATOR: u8 = 0x1a;

/// The start of a request that the library wrapped to get the return code.
const WRAP_START: &str = "set ::errorCode NONE; set ::openocd_rs_rc [catch \"";

/// The text that follows the command in a wrapped request.
const WRAP_END: &str = "\" ::openocd_rs_out]; ";

/// The start of the capability probe of the typed client.
pub const PROBE_START: &str = "list [exists -command";

/// The probe reply of an OpenOCD instance that has each probed command.
const ALL_CAPABILITIES: &str = "1 1 1 1 1 1 1 1";

/// The probe reply of an OpenOCD instance that has no probed command.
pub const NO_CAPABILITIES: &str = "0 0 0 0 0 0 0 0";

/// What the server does with one command.
#[derive(Debug, Clone)]
enum Reply {
    /// The command is successful and has this result text.
    Text(String),
    /// The command fails with this return code, this `errorCode` word and this text.
    Failure(i32, String, String),
    /// The server never replies.
    Silence,
    /// The command is successful and has this result text, but the reply comes only
    /// after this delay.
    Late(Duration, String),
}

/// The behaviour of a server: the reply for each command, and the notifications.
#[derive(Debug, Clone)]
pub struct Script {
    /// The commands with their replies. A command that is not here fails as an unknown
    /// command.
    replies: Vec<(String, Reply)>,
    /// The reply to the capability probe.
    capabilities: String,
    /// The notification frames that a notification connection gets.
    notifications: Vec<String>,
    /// `true` when the server closes a notification connection after the last frame.
    close_after_notifications: bool,
}

impl Script {
    /// Makes a script without commands. The capability probe finds each command.
    pub fn new() -> Self {
        Self {
            replies: Vec::new(),
            capabilities: ALL_CAPABILITIES.to_owned(),
            notifications: Vec::new(),
            close_after_notifications: false,
        }
    }

    /// Adds a command that is successful with the result text `text`.
    pub fn reply(mut self, command: &str, text: &str) -> Self {
        self.replies
            .push((command.to_owned(), Reply::Text(text.to_owned())));
        self
    }

    /// Adds a command that fails with the return code `code` and the text `text`.
    ///
    /// The reply has the form of OpenOCD 0.12.0: `errorCode` is `NONE`.
    pub fn failure(mut self, command: &str, code: i32, text: &str) -> Self {
        let reply = Reply::Failure(code, "NONE".to_owned(), text.to_owned());
        self.replies.push((command.to_owned(), reply));
        self
    }

    /// Adds a command that fails with the OpenOCD error code `code` and the text `text`.
    ///
    /// The reply has the form of upstream master: the return code `1` and `errorCode`
    /// `OpenOCD <code>`.
    pub fn failure_in_error_code(mut self, command: &str, code: i32, text: &str) -> Self {
        let reply = Reply::Failure(1, format!("{{OpenOCD {code}}}"), text.to_owned());
        self.replies.push((command.to_owned(), reply));
        self
    }

    /// Adds a command that is successful with the result text `text` after `delay`.
    pub fn late_reply(mut self, command: &str, delay: Duration, text: &str) -> Self {
        self.replies
            .push((command.to_owned(), Reply::Late(delay, text.to_owned())));
        self
    }

    /// Adds a command that never gets a reply.
    pub fn silence(mut self, command: &str) -> Self {
        self.replies.push((command.to_owned(), Reply::Silence));
        self
    }

    /// Sets the reply to the capability probe.
    pub fn capabilities(mut self, reply: &str) -> Self {
        reply.clone_into(&mut self.capabilities);
        self
    }

    /// Adds a notification frame for each notification connection.
    pub fn notification(mut self, frame: &str) -> Self {
        self.notifications.push(frame.to_owned());
        self
    }

    /// Makes the server close a notification connection after the last frame.
    pub fn close_after_notifications(mut self) -> Self {
        self.close_after_notifications = true;
        self
    }

    /// Returns the reply for `command`.
    fn reply_to(&self, command: &str) -> Reply {
        if command.starts_with(PROBE_START) {
            return Reply::Text(self.capabilities.clone());
        }

        self.replies
            .iter()
            .find(|(known, _)| known == command)
            .map_or_else(
                || {
                    Reply::Failure(
                        1,
                        "NONE".to_owned(),
                        format!("invalid command name \"{command}\""),
                    )
                },
                |(_, reply)| reply.clone(),
            )
    }
}

/// A running server. Its threads end with the test process.
pub struct Server {
    /// The address on which the server listens.
    address: SocketAddr,
    /// The commands that arrived, in sequence. A raw command has the prefix `raw: `.
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Starts a server on a free port of localhost.
    pub fn start(script: Script) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&requests);

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let script = script.clone();
                let requests = Arc::clone(&shared);
                thread::spawn(move || connection(stream, &script, &requests));
            }
        });

        Self { address, requests }
    }

    /// Returns the address of the server as `host:port`.
    pub fn address(&self) -> String {
        self.address.to_string()
    }

    /// Returns the commands that arrived until now, in sequence.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// Replies to each request on `stream` until the peer closes the connection.
fn connection(mut stream: TcpStream, script: &Script, requests: &Mutex<Vec<String>>) {
    let mut request = Vec::new();
    let mut byte = [0_u8; 1];

    while matches!(stream.read(&mut byte), Ok(1)) {
        let [value] = byte;
        if value != TERMINATOR {
            request.push(value);
            continue;
        }

        let text = String::from_utf8_lossy(&request).into_owned();
        request.clear();

        if !serve(&mut stream, &text, script, requests) {
            return;
        }
    }
}

/// Handles one request. Returns `false` when the connection is at its end.
fn serve(
    stream: &mut TcpStream,
    request: &str,
    script: &Script,
    requests: &Mutex<Vec<String>>,
) -> bool {
    if request.starts_with("tcl_notifications") {
        requests.lock().unwrap().push(format!("raw: {request}"));
        return notify(stream, script);
    }

    let (command, wrapped) = match unwrap(request) {
        Some(command) => (command, true),
        None => (request.to_owned(), false),
    };
    let record = if wrapped {
        command.clone()
    } else {
        format!("raw: {command}")
    };
    requests.lock().unwrap().push(record);

    let text = match (script.reply_to(&command), wrapped) {
        (Reply::Silence, _) => return park(),
        (Reply::Late(delay, text), wrapped) => {
            thread::sleep(delay);
            if wrapped { format!("0 {text}") } else { text }
        }
        (Reply::Text(text), true) => format!("0 {text}"),
        (Reply::Failure(code, error_code, text), true) => format!("{code} {error_code} {text}"),
        (Reply::Text(text) | Reply::Failure(_, _, text), false) => text,
    };

    send(stream, &text)
}

/// Accepts the subscription and sends the notification frames of the script.
fn notify(stream: &mut TcpStream, script: &Script) -> bool {
    let sent = send(stream, "") && script.notifications.iter().all(|frame| send(stream, frame));

    if script.close_after_notifications {
        drop(stream.shutdown(Shutdown::Both));
        return false;
    }

    sent
}

/// Writes one frame. Returns `false` when the peer is gone.
fn send(stream: &mut TcpStream, text: &str) -> bool {
    let mut frame = text.as_bytes().to_vec();
    frame.push(TERMINATOR);

    stream.write_all(&frame).is_ok()
}

/// Blocks the thread of a connection that must not get a reply.
fn park() -> bool {
    loop {
        thread::park();
    }
}

/// Returns the command inside a wrapped request, or `None` for a raw command.
fn unwrap(request: &str) -> Option<String> {
    let rest = request.strip_prefix(WRAP_START)?;
    let (escaped, _) = rest.rsplit_once(WRAP_END)?;
    let mut command = String::new();
    let mut characters = escaped.chars();

    while let Some(character) = characters.next() {
        if character == '\\' {
            command.extend(characters.next());
        } else {
            command.push(character);
        }
    }

    Some(command)
}
