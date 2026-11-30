//! Error type of the Tcl-RPC client.

use std::fmt;
use std::io;
use std::string::FromUtf8Error;

use super::ListError;

/// A failure of a Tcl-RPC operation.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The stream reported an I/O error.
    Io(io::Error),

    /// The stream ended before a frame was complete.
    Disconnected,

    /// A received frame is longer than the configured limit.
    FrameTooLarge {
        /// The configured limit in bytes.
        limit: usize,
    },

    /// The request is too long for OpenOCD. Nothing was sent.
    RequestTooLarge {
        /// The length of the request in bytes, the terminator included.
        len: usize,
    },

    /// The command contains the byte `0x1a` or the byte `0x00`. Nothing was sent.
    ///
    /// The byte `0x1a` would end the request early. The byte `0x00` would cut the command.
    InvalidCommand,

    /// A received frame is not valid UTF-8. The source error holds the raw bytes.
    InvalidUtf8(FromUtf8Error),

    /// OpenOCD ran the command and the command failed.
    ///
    /// OpenOCD 0.12.0 gives the OpenOCD error code (for example `-4`) as the return code
    /// and `NONE` as `error_code`. Upstream master and the Espressif fork give the return
    /// code `1` and an `error_code` of the form `OpenOCD <code>`, for example
    /// `OpenOCD -304`. [`client::Error`](crate::client::Error) reads both forms.
    Command {
        /// The Tcl return code. `1` is a usual Tcl error.
        code: i32,
        /// The value of the Tcl variable `errorCode` after the failure, as a plain string.
        ///
        /// `NONE` when neither the command nor an earlier caught failure in the same request
        /// set a code. A script that caught an earlier failure can leave the code of that
        /// failure here.
        error_code: String,
        /// The error text from OpenOCD.
        message: String,
    },

    /// The reply does not have the expected shape. The value is the raw reply.
    Protocol(String),

    /// The text of a reply is not a valid Tcl list or dict.
    InvalidList(ListError),

    /// The operation did not complete in the permitted time.
    ///
    /// OpenOCD can still run the command. See the module docs of [`tcl`](super) for the
    /// effect on the client.
    Timeout,

    /// An earlier request left the stream in an unknown position.
    ///
    /// Open a new connection.
    Poisoned,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(source) => write!(f, "I/O error: {source}"),
            Self::Disconnected => f.write_str("the stream ended before a frame was complete"),
            Self::FrameTooLarge { limit } => {
                write!(f, "the frame is longer than the limit of {limit} bytes")
            }
            Self::RequestTooLarge { len } => {
                write!(f, "the request of {len} bytes is too long for OpenOCD")
            }
            Self::InvalidCommand => f.write_str("the command contains the byte 0x1a or 0x00"),
            Self::InvalidUtf8(_) => f.write_str("the frame is not valid UTF-8"),
            Self::Command {
                code,
                error_code,
                message,
            } if error_code == "NONE" => {
                write!(f, "the command failed with code {code}: {message}")
            }
            Self::Command {
                code,
                error_code,
                message,
            } => write!(
                f,
                "the command failed with code {code} ({error_code}): {message}"
            ),
            Self::Protocol(reply) => write!(f, "unexpected reply: {reply:?}"),
            Self::InvalidList(source) => write!(f, "invalid Tcl list: {source}"),
            Self::Timeout => f.write_str("the operation did not complete in the permitted time"),
            Self::Poisoned => f.write_str("the client is poisoned; open a new connection"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) => Some(source),
            Self::InvalidUtf8(source) => Some(source),
            Self::InvalidList(source) => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}

impl From<ListError> for Error {
    fn from(source: ListError) -> Self {
        Self::InvalidList(source)
    }
}
