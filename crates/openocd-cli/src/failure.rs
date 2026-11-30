//! The failure type of the tool and the exit code of each kind of failure.

use std::io;
use std::time::Duration;

use openocd::{client, config, process, tcl};

/// The text that the library puts between a start error and its log lines.
const LOG_MARKER: &str = "; last log lines:";

/// The part of a timeout text that tells what OpenOCD does after the timeout.
///
/// The tool stops to wait for the reply, but OpenOCD does not stop the command.
const STILL_RUNNING: &str = "OpenOCD can continue to run it";

/// The kind of a failure. Each kind has one exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A failure that has no other kind, for example a file that cannot be read.
    Other,

    /// An argument that the tool or the library refused.
    Usage,

    /// No usable OpenOCD instance: the connection failed or OpenOCD did not start.
    Connect,

    /// OpenOCD ran a command and the command failed.
    Command,

    /// A command did not complete in the permitted time.
    Timeout,

    /// The OpenOCD instance does not have a command that the operation needs.
    Unsupported,

    /// A signal stopped the tool.
    Interrupted,

    /// The reader of the standard output went away. This is not an error.
    ClosedOutput,
}

impl Kind {
    /// Returns the exit code of the process for this kind.
    #[must_use]
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::ClosedOutput => 0,
            Self::Other => 1,
            Self::Usage => 2,
            Self::Connect => 3,
            Self::Command => 4,
            Self::Timeout => 5,
            Self::Unsupported => 6,
            Self::Interrupted => 130,
        }
    }

    /// Returns the name of the kind in the JSON error object.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Other | Self::ClosedOutput => "failure",
            Self::Usage => "usage",
            Self::Connect => "connect",
            Self::Command => "command",
            Self::Timeout => "timeout",
            Self::Unsupported => "unsupported",
            Self::Interrupted => "interrupted",
        }
    }
}

/// A failure of the tool: what the user reads and what the process returns.
#[derive(Debug)]
pub struct Failure {
    /// The kind, which gives the exit code.
    pub kind: Kind,

    /// One line of text for the user.
    pub message: String,

    /// The last log lines of an OpenOCD that did not start, the oldest first.
    pub log: Vec<String>,
}

impl Failure {
    /// Makes a failure of `kind` with the text `message` and no log.
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            log: Vec::new(),
        }
    }

    /// Makes the failure for a connection to `address` that failed with `source`.
    pub fn connect(address: &str, source: &dyn std::fmt::Display) -> Self {
        Self::new(
            Kind::Connect,
            format!("cannot connect to OpenOCD at {address}: {source}"),
        )
    }

    /// Makes the failure for a connection to `address` that was not open after `limit`.
    pub fn connect_timeout(address: &str, limit: Duration) -> Self {
        Self::new(
            Kind::Connect,
            format!("cannot connect to OpenOCD at {address}: no connection after {limit:?}"),
        )
    }

    /// Makes the failure for a command that did not complete in `limit`.
    ///
    /// The text tells that OpenOCD can continue to run the command.
    pub fn timeout(limit: Duration) -> Self {
        Self::new(
            Kind::Timeout,
            format!("the command did not complete in {limit:?}; {STILL_RUNNING}"),
        )
    }

    /// Makes the failure for a signal that stopped the tool.
    pub fn interrupted() -> Self {
        Self::new(Kind::Interrupted, "interrupted")
    }
}

impl From<io::Error> for Failure {
    /// A closed pipe on the output is a quiet end. Each other error is a failure.
    fn from(source: io::Error) -> Self {
        if source.kind() == io::ErrorKind::BrokenPipe {
            return Self::new(Kind::ClosedOutput, "the output is closed");
        }

        Self::new(Kind::Other, format!("I/O error: {source}"))
    }
}

impl From<tcl::Error> for Failure {
    /// A timeout also tells that OpenOCD can continue to run the command.
    fn from(source: tcl::Error) -> Self {
        let kind = match &source {
            tcl::Error::Io(_) | tcl::Error::Disconnected => Kind::Connect,
            tcl::Error::Command { .. } => Kind::Command,
            tcl::Error::Timeout => Kind::Timeout,
            tcl::Error::InvalidCommand | tcl::Error::RequestTooLarge { .. } => Kind::Usage,
            _ => Kind::Other,
        };

        if kind == Kind::Timeout {
            return Self::new(kind, format!("{source}; {STILL_RUNNING}"));
        }

        Self::new(kind, source.to_string())
    }
}

impl From<client::Error> for Failure {
    fn from(source: client::Error) -> Self {
        let kind = match source {
            client::Error::Tcl(source) => return source.into(),
            client::Error::Unsupported { .. } => Kind::Unsupported,
            client::Error::InvalidArgument { .. } => Kind::Usage,
            client::Error::UnknownCommand { .. }
            | client::Error::TargetNotHalted { .. }
            | client::Error::TargetNotExamined { .. }
            | client::Error::StateNotReached { .. }
            | client::Error::NoDetail { .. }
            | client::Error::Command { .. } => Kind::Command,
            _ => Kind::Other,
        };

        Self::new(kind, source.to_string())
    }
}

impl From<process::Error> for Failure {
    /// A session that did not start is a connect failure and keeps its log lines.
    fn from(source: process::Error) -> Self {
        let kind = match &source {
            process::Error::Tcl(_) | process::Error::StillRunning { .. } => Kind::Other,
            _ => Kind::Connect,
        };

        let text = source.to_string();
        let first = text.lines().next().unwrap_or_default();

        Self {
            kind,
            message: first.strip_suffix(LOG_MARKER).unwrap_or(first).to_owned(),
            log: source.log().iter().map(ToString::to_string).collect(),
        }
    }
}

impl From<config::Error> for Failure {
    fn from(source: config::Error) -> Self {
        Self::new(Kind::Other, source.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind that is an error has its own exit code, and none is zero.
    #[test]
    fn exit_codes_are_distinct() {
        let kinds = [
            Kind::Other,
            Kind::Usage,
            Kind::Connect,
            Kind::Command,
            Kind::Timeout,
            Kind::Unsupported,
            Kind::Interrupted,
        ];
        let mut codes: Vec<u8> = kinds.iter().map(|kind| kind.exit_code()).collect();
        codes.sort_unstable();
        codes.dedup();

        assert_eq!(codes.len(), kinds.len(), "two kinds have one exit code");
        assert!(!codes.contains(&0), "an error kind has the exit code 0");
        assert_eq!(Kind::ClosedOutput.exit_code(), 0);
    }

    /// The errors of the typed client go to the kind that the exit code table gives.
    #[test]
    fn client_errors_have_kinds() {
        let kind = |error: client::Error| Failure::from(error).kind;

        assert_eq!(
            kind(client::Error::Unsupported { command: "x" }),
            Kind::Unsupported
        );
        assert_eq!(kind(client::Error::NoDetail { code: -4 }), Kind::Command);
        assert_eq!(
            kind(client::Error::InvalidArgument { reason: "x" }),
            Kind::Usage
        );
        assert_eq!(kind(client::Error::Tcl(tcl::Error::Timeout)), Kind::Timeout);
        assert_eq!(
            kind(client::Error::Tcl(tcl::Error::Disconnected)),
            Kind::Connect
        );
        assert_eq!(
            kind(client::Error::Tcl(tcl::Error::Protocol(String::new()))),
            Kind::Other
        );
    }

    /// A closed pipe is not an error. Other I/O errors are.
    #[test]
    fn closed_pipe_is_quiet() {
        let closed = Failure::from(io::Error::from(io::ErrorKind::BrokenPipe));
        let other = Failure::from(io::Error::from(io::ErrorKind::PermissionDenied));

        assert_eq!(closed.kind, Kind::ClosedOutput);
        assert_eq!(other.kind, Kind::Other);
    }

    /// A start error keeps the first line as the message and has no log marker in it.
    #[test]
    fn start_error_has_one_line() {
        let source = io::Error::from(io::ErrorKind::NotFound);
        let failure = Failure::from(process::Error::BinaryNotFound {
            path: "nowhere/openocd".into(),
            source,
        });

        assert_eq!(failure.kind, Kind::Connect);
        assert!(failure.message.contains("nowhere/openocd"), "{failure:?}");
        assert!(failure.log.is_empty(), "{failure:?}");
    }
}
