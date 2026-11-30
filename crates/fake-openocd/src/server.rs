//! The Tcl-RPC side of the stand-in.
//!
//! Each request gets one reply. The reply is the text of the request, except for these
//! commands:
//!
//! | Command | Reply | Effect |
//! |---|---|---|
//! | `shutdown` | empty | the process ends with exit code 0 |
//! | `tcl_notifications ...`, `tcl_trace ...` | empty | |
//! | `fake args` | the arguments of the process, one for each line | |
//! | `fake cwd` | the working directory | |
//! | `fake env NAME` | the value of the environment variable `NAME` | |
//! | `fake log TEXT` | empty | writes `TEXT` as one line to the log |
//! | `fake grandchild` | the port of the new process | starts a process that never ends |
//! | `fake hang` | none | the request never gets a reply |

use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{self, Command, Stdio};
use std::sync::Arc;
use std::thread;

/// The byte at the end of each Tcl-RPC frame.
const TERMINATOR: u8 = 0x1a;

/// What the connections need to know about the process.
struct Context {
    /// The arguments of the process, without the program name.
    arguments: Vec<String>,
    /// `true` when the command `shutdown` does not end the process.
    ignore_shutdown: bool,
}

/// Accepts connections on `listener` for ever and serves each one on its own thread.
pub(crate) fn serve(listener: &TcpListener, arguments: Vec<String>, ignore_shutdown: bool) {
    let context = Arc::new(Context {
        arguments,
        ignore_shutdown,
    });

    for stream in listener.incoming().flatten() {
        let context = Arc::clone(&context);
        thread::spawn(move || connection(stream, &context));
    }
}

/// Replies to each request on `stream` until the peer closes the connection.
fn connection(mut stream: TcpStream, context: &Context) {
    let mut request = Vec::new();
    let mut byte = [0_u8; 1];

    while matches!(stream.read(&mut byte), Ok(1)) {
        let [value] = byte;
        if value != TERMINATOR {
            request.push(value);
            continue;
        }

        let command = String::from_utf8_lossy(&request).into_owned();
        request.clear();

        if command == "fake hang" {
            continue;
        }

        let mut reply = reply_to(&command, context).into_bytes();
        reply.push(TERMINATOR);

        if stream.write_all(&reply).is_err() {
            return;
        }

        if command == "shutdown" && !context.ignore_shutdown {
            eprintln!("shutdown command invoked");
            // OpenOCD closes the connection before it ends. The peer can be gone already.
            drop(stream.shutdown(Shutdown::Both));
            process::exit(0);
        }
    }
}

/// Builds the reply text for one command.
fn reply_to(command: &str, context: &Context) -> String {
    if let Some(name) = command.strip_prefix("fake env ") {
        return env::var(name).unwrap_or_default();
    }

    if let Some(text) = command.strip_prefix("fake log ") {
        eprintln!("{text}");
        return String::new();
    }

    match command {
        "shutdown" => String::new(),
        "fake args" => context.arguments.join("\n"),
        "fake cwd" => env::current_dir()
            .map(|directory| directory.display().to_string())
            .unwrap_or_default(),
        "fake grandchild" => start_grandchild().unwrap_or_else(|error| format!("error: {error}")),
        _ if command.starts_with("tcl_notifications") || command.starts_with("tcl_trace") => {
            String::new()
        }
        _ => command.to_owned(),
    }
}

/// Starts this program again as a process that never ends, and returns its port.
///
/// The new process inherits the standard error, as a descendant of OpenOCD does. This
/// process does not wait for it: the tests need a descendant that outlives this process.
///
/// # Errors
///
/// The error of the operating system when the process does not start or writes no port.
fn start_grandchild() -> io::Result<String> {
    let mut child = Command::new(env::current_exe()?)
        .arg("--linger")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("the new process has no output pipe"))?;

    let mut port = String::new();
    BufReader::new(stdout).read_line(&mut port)?;

    Ok(port.trim().to_owned())
}
