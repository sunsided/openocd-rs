//! Error type of the process lifecycle.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use super::log::LogLine;
use super::ports::Service;
use crate::tcl;

/// The number of log lines that the text of an error shows.
const SHOWN_LINES: usize = 10;

/// A failure in the lifecycle of an OpenOCD process.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The operating system did not find the OpenOCD binary.
    BinaryNotFound {
        /// The path or the program name that was used.
        path: PathBuf,
        /// The error of the operating system.
        source: io::Error,
    },

    /// The operating system reported an error for the process, its pipes or the reader
    /// thread.
    Io(io::Error),

    /// The output of `openocd --version` does not contain the product name.
    UnknownVersion {
        /// The text that the binary wrote, standard error first.
        output: String,
    },

    /// OpenOCD ended before the session was ready.
    ExitedBeforeReady {
        /// The exit status of OpenOCD.
        status: ExitStatus,
        /// The last log lines of OpenOCD, the oldest first.
        log: Vec<LogLine>,
    },

    /// OpenOCD ended because it could not bind a port. Usually another process uses the
    /// port.
    PortUnavailable {
        /// The interface for which OpenOCD wanted the port.
        service: Service,
        /// The port that OpenOCD could not bind.
        port: u16,
        /// The exit status of OpenOCD.
        status: ExitStatus,
        /// The last log lines of OpenOCD, the oldest first.
        log: Vec<LogLine>,
    },

    /// The session was not ready in the permitted time. The OpenOCD process was killed.
    ReadyTimeout {
        /// The permitted time.
        limit: Duration,
        /// The last log lines of OpenOCD, the oldest first.
        log: Vec<LogLine>,
    },

    /// A connection to the Tcl port of the session failed.
    Tcl(tcl::Error),

    /// The OpenOCD process did not end in the permitted time after the kill request.
    StillRunning {
        /// The process identifier of OpenOCD.
        pid: u32,
    },
}

impl Error {
    /// Returns the log lines that the error carries, the oldest first.
    ///
    /// The result is empty for the errors that have no log.
    #[must_use]
    pub fn log(&self) -> &[LogLine] {
        match self {
            Self::ExitedBeforeReady { log, .. }
            | Self::PortUnavailable { log, .. }
            | Self::ReadyTimeout { log, .. } => log,
            _ => &[],
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BinaryNotFound { path, .. } => {
                write!(f, "the OpenOCD binary {} was not found", path.display())
            }
            Self::Io(source) => write!(f, "I/O error: {source}"),
            Self::UnknownVersion { output } => {
                write!(f, "the version text is not from OpenOCD: {output:?}")
            }
            Self::ExitedBeforeReady { status, .. } => {
                write!(f, "OpenOCD ended before it was ready ({status})")
            }
            Self::PortUnavailable {
                service,
                port,
                status,
                ..
            } => write!(
                f,
                "OpenOCD could not bind port {port} for {service} connections ({status})"
            ),
            Self::ReadyTimeout { limit, .. } => {
                write!(f, "OpenOCD was not ready after {limit:?}")
            }
            Self::Tcl(source) => write!(f, "Tcl-RPC error: {source}"),
            Self::StillRunning { pid } => {
                write!(f, "the OpenOCD process {pid} did not end after the kill")
            }
        }?;

        write_log(f, self.log())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BinaryNotFound { source, .. } | Self::Io(source) => Some(source),
            Self::Tcl(source) => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}

impl From<tcl::Error> for Error {
    fn from(source: tcl::Error) -> Self {
        Self::Tcl(source)
    }
}

/// Writes the last [`SHOWN_LINES`] lines of `log`, each on its own line.
fn write_log(f: &mut fmt::Formatter<'_>, log: &[LogLine]) -> fmt::Result {
    if log.is_empty() {
        return Ok(());
    }

    f.write_str("; last log lines:")?;
    let skipped = log.len().saturating_sub(SHOWN_LINES);

    for line in log.iter().skip(skipped) {
        write!(f, "\n  {line}")?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;
    use crate::process::log::{LogStream, Pump};

    /// Returns the tail of a log with `count` numbered lines.
    fn log(count: usize) -> Vec<LogLine> {
        let (pump, handles) = Pump::new();

        for index in 0..count {
            pump.record_text(LogStream::Stderr, format!("line {index}"));
        }

        handles.shared.tail()
    }

    /// The text of an error with a log shows the last lines of the log only.
    #[test]
    fn display_shows_the_last_lines() {
        let error = Error::ReadyTimeout {
            limit: Duration::from_secs(10),
            log: log(SHOWN_LINES + 2),
        };
        let text = error.to_string();

        assert!(text.starts_with("OpenOCD was not ready after 10s; last log lines:"));
        assert!(!text.contains("line 1\n"), "{text}");
        assert!(text.contains("\n  line 2\n"), "{text}");
        assert!(text.ends_with("\n  line 11"), "{text}");
        assert_eq!(error.log().len(), SHOWN_LINES + 2);
        assert!(error.source().is_none());
    }

    /// Errors without a log have a text without log lines, and the wrapped errors are
    /// the sources.
    #[test]
    fn display_and_sources() {
        let io = Error::from(io::Error::other("no thread"));
        assert_eq!(io.to_string(), "I/O error: no thread");
        assert!(io.source().is_some());
        assert_eq!(io.log(), []);

        let tcl = Error::from(tcl::Error::Timeout);
        assert!(tcl.to_string().starts_with("Tcl-RPC error: "), "{tcl}");
        assert!(tcl.source().is_some());

        let version = Error::UnknownVersion {
            output: "hello".to_owned(),
        };
        assert_eq!(
            version.to_string(),
            "the version text is not from OpenOCD: \"hello\""
        );

        let running = Error::StillRunning { pid: 7 };
        assert_eq!(
            running.to_string(),
            "the OpenOCD process 7 did not end after the kill"
        );
    }
}
