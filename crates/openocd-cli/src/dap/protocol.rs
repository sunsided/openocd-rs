//! The base protocol of DAP: the framing of messages and the message types.
//!
//! Each message is a header with `Content-Length`, an empty line and a JSON body of that
//! length in bytes (<https://microsoft.github.io/debug-adapter-protocol/overview>). The
//! types here have only the fields that the debug adapter reads or writes.

use std::io::{self, BufRead, Read, Write};
use std::thread;

use async_channel::Sender;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Input;
use crate::failure::Failure;

/// The largest body that the debug adapter reads, in bytes.
///
/// The DAP requests of a DAP client are small. The limit stops a wrong header from a
/// large allocation.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// The largest header line that the debug adapter reads, in bytes.
const MAX_HEADER_LINE: u64 = 1024;

/// One DAP request from the DAP client.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// The sequence number of the request. The response repeats it.
    pub seq: i64,

    /// The name of the request, for example `launch`.
    pub command: String,

    /// The arguments. `Null` when the request has none.
    #[serde(default)]
    pub arguments: Value,
}

/// One message from the debug adapter to the DAP client, without its sequence number.
#[derive(Debug, Clone, PartialEq)]
pub enum Outgoing {
    /// The response to a request.
    Response(Response),
    /// An event.
    Event {
        /// The name of the event, for example `stopped`.
        event: &'static str,
        /// The body of the event. `Null` for an event without body.
        body: Value,
    },
}

/// The response to one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The sequence number of the request.
    pub request_seq: i64,
    /// The name of the request.
    pub command: String,
    /// The outcome: the body on success, the text for the user on failure.
    pub outcome: Result<Value, String>,
}

/// The JSON form of a response. DAP writes `request_seq` with an underscore.
#[derive(Debug, Serialize)]
struct ResponseMessage<'a> {
    /// The sequence number of this message.
    seq: u64,
    /// Always `response`.
    r#type: &'static str,
    /// The sequence number of the request.
    request_seq: i64,
    /// `true` when the request was successful.
    success: bool,
    /// The name of the request.
    command: &'a str,
    /// The text for the user when the request failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
    /// The body of a successful response.
    #[serde(skip_serializing_if = "Value::is_null")]
    body: &'a Value,
}

/// The JSON form of an event.
#[derive(Debug, Serialize)]
struct EventMessage<'a> {
    /// The sequence number of this message.
    seq: u64,
    /// Always `event`.
    r#type: &'static str,
    /// The name of the event.
    event: &'a str,
    /// The body of the event.
    #[serde(skip_serializing_if = "Value::is_null")]
    body: &'a Value,
}

/// The empty body, for a failed response.
const NO_BODY: Value = Value::Null;

impl Outgoing {
    /// Returns the JSON text of the message with the sequence number `seq`.
    ///
    /// # Errors
    ///
    /// The error of `serde_json`. It does not occur for these types.
    pub fn to_json(&self, seq: u64) -> serde_json::Result<String> {
        match self {
            Self::Response(response) => {
                let (body, message) = match &response.outcome {
                    Ok(body) => (body, None),
                    Err(text) => (&NO_BODY, Some(text.as_str())),
                };

                serde_json::to_string(&ResponseMessage {
                    seq,
                    r#type: "response",
                    request_seq: response.request_seq,
                    success: message.is_none(),
                    command: &response.command,
                    message,
                    body,
                })
            }
            Self::Event { event, body } => serde_json::to_string(&EventMessage {
                seq,
                r#type: "event",
                event,
                body,
            }),
        }
    }
}

/// Writes `json` as one DAP message to `out` and flushes it.
///
/// # Errors
///
/// The I/O error of `out`.
pub fn write_message(out: &mut impl Write, json: &str) -> io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n{json}", json.len())?;
    out.flush()
}

/// Reads one DAP message from `input`. Returns `None` at the end of the input.
///
/// Header fields other than `Content-Length` are ignored.
///
/// # Errors
///
/// An I/O error of kind `InvalidData` for a malformed header, a missing or too large
/// `Content-Length`, or an end of the input in a message. The other I/O errors of `input`.
pub fn read_message(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let Some(length) = read_header(input)? else {
        return Ok(None);
    };

    let mut body = vec![0; length];
    input.read_exact(&mut body).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            invalid("the input ended in a body")
        } else {
            error
        }
    })?;

    Ok(Some(body))
}

/// Reads the header lines up to the empty line and returns the body length.
///
/// # Errors
///
/// See [`read_message`].
fn read_header(input: &mut impl BufRead) -> io::Result<Option<usize>> {
    let mut length = None;
    let mut first = true;

    loop {
        let mut line = String::new();
        let count = input.by_ref().take(MAX_HEADER_LINE).read_line(&mut line)?;

        if count == 0 {
            return if first {
                Ok(None)
            } else {
                Err(invalid("the input ended in a header"))
            };
        }

        first = false;
        let line = line.trim_end_matches(['\r', '\n']);

        if line.is_empty() {
            return length.map(Some).ok_or_else(|| invalid("no Content-Length"));
        }

        if let Some(value) = header_value(line, "content-length") {
            length = Some(parse_length(value)?);
        }
    }
}

/// Returns the value of the header line `line` when its field name is `name`. The
/// comparison ignores the case.
fn header_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (field, value) = line.split_once(':')?;

    field
        .trim()
        .eq_ignore_ascii_case(name)
        .then_some(value.trim())
}

/// Reads the value of `Content-Length`.
///
/// # Errors
///
/// An `InvalidData` error when the value is not a number or is above [`MAX_BODY`].
fn parse_length(value: &str) -> io::Result<usize> {
    let length: usize = value
        .parse()
        .map_err(|_| invalid("Content-Length is not a number"))?;

    if length > MAX_BODY {
        return Err(invalid("Content-Length is too large"));
    }

    Ok(length)
}

/// Makes an `InvalidData` error with `text`.
fn invalid(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// Starts the thread that reads the DAP messages of the standard input and sends them
/// to `queue`.
///
/// The thread sends [`Input::ClientEnd`] at the end of the input, or after a message that
/// it cannot frame, and then ends.
///
/// # Errors
///
/// A [`Failure`] when the operating system cannot start the thread.
pub fn spawn_reader(queue: Sender<Input>) -> Result<(), Failure> {
    thread::Builder::new()
        .name("dap-input".to_owned())
        .spawn(move || read_input(&mut io::stdin().lock(), &queue))?;

    Ok(())
}

/// Reads DAP messages from `input` until its end and sends them to `queue`.
fn read_input(input: &mut impl BufRead, queue: &Sender<Input>) {
    loop {
        let item = match read_message(input) {
            Ok(Some(body)) => decode(&body),
            Ok(None) => break,
            Err(error) => {
                // No later message can be framed. The debug adapter ends.
                drop(queue.send_blocking(Input::Unreadable(format!(
                    "cannot read a DAP message: {error}"
                ))));
                break;
            }
        };

        if queue.send_blocking(item).is_err() {
            return;
        }
    }

    // The debug adapter can be gone already.
    drop(queue.send_blocking(Input::ClientEnd));
}

/// Converts the body of one DAP message to a request, or to a text for the log.
fn decode(body: &[u8]) -> Input {
    let value: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(error) => return Input::Unreadable(format!("a DAP message is not JSON: {error}")),
    };

    if value.get("type").and_then(Value::as_str) != Some("request") {
        return Input::Unreadable("a DAP message is not a request; it is ignored".to_owned());
    }

    serde_json::from_value(value).map_or_else(
        |error| Input::Unreadable(format!("a DAP request is malformed: {error}")),
        Input::Request,
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use super::*;

    /// Two messages in sequence give their bodies, then the end.
    #[test]
    fn read_two_messages() {
        let data = b"Content-Length: 2\r\n\r\n{}content-length:3\r\nX-Other: 1\r\n\r\n[1]";
        let mut input = Cursor::new(&data[..]);

        assert_eq!(read_message(&mut input).unwrap().unwrap(), b"{}");
        assert_eq!(read_message(&mut input).unwrap().unwrap(), b"[1]");
        assert!(read_message(&mut input).unwrap().is_none(), "no end");
    }

    /// Malformed headers and short bodies are errors.
    #[test]
    fn malformed_messages() {
        for data in [
            &b"\r\n{}"[..],
            b"Content-Length: x\r\n\r\n",
            b"Content-Length: 99999999999\r\n\r\n",
            b"Content-Length: 5\r\n\r\n{}",
            b"Content-Length: 2\r\n",
        ] {
            let error = read_message(&mut Cursor::new(data)).unwrap_err();

            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{data:?}");
        }
    }

    /// A written message has the header and the body.
    #[test]
    fn write_and_serialize() {
        let response = Outgoing::Response(Response {
            request_seq: 4,
            command: "threads".to_owned(),
            outcome: Err("no".to_owned()),
        });
        let json = response.to_json(9).unwrap();
        let mut out = Vec::new();

        write_message(&mut out, &json).unwrap();

        let text = String::from_utf8(out).unwrap();
        let (header, body) = text.split_once("\r\n\r\n").unwrap();
        let value: Value = serde_json::from_str(body).unwrap();
        assert_eq!(header, format!("Content-Length: {}", body.len()));
        assert_eq!(
            value,
            json!({ "seq": 9, "type": "response", "request_seq": 4, "success": false,
                    "command": "threads", "message": "no" })
        );
    }
}
