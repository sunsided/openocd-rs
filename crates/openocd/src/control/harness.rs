//! Helpers for hardware tests that start their own OpenOCD.
//!
//! This module is available with the feature `process`.
//!
//! - [`with_target`] gives each test its own session and stops OpenOCD in each case.
//! - [`OpenOcdTarget::flash_and_run`] writes an image and starts it. It needs no session
//!   and is available without the feature.
//! - [`wait_for_log_marker`] waits until the firmware reports through the OpenOCD log.
//!
//! ```no_run
//! # futures_lite::future::block_on(async {
//! use std::time::Duration;
//!
//! use openocd::control::harness::{wait_for_log_marker, with_target};
//! use openocd::process::OpenOcd;
//!
//! let builder = OpenOcd::builder().config("board/stm32f3discovery.cfg");
//!
//! let passed = with_target(&builder, async |target, session| {
//!     target.flash_and_run("target/firmware.elf").await?;
//!
//!     let marker = wait_for_log_marker(session, "TEST OK", Duration::from_secs(10)).await;
//!
//!     Ok::<bool, openocd::client::Error>(marker.is_ok())
//! })
//! .await?;
//! # Ok::<(), openocd::process::Error>(())
//! # });
//! ```
//!
//! # Where a marker comes from
//!
//! The marker wait reads the log of the session: the standard error and the standard
//! output of OpenOCD. Firmware output arrives there when OpenOCD prints it, for example
//! semihosting output after the command `arm semihosting enable`.
//!
//! The marker wait was tested with lines that a stand-in for OpenOCD wrote to its log.
//! It was not observed with semihosting output of a real target. Thus it is not known
//! if OpenOCD writes that output to a pipe without a delay.
//!
//! RTT data does not arrive in the log. OpenOCD serves each RTT channel on a TCP port
//! ([`Client::rtt_server_start`]). This module has no marker wait for that port. The
//! example `hil_stm32f3discovery` waits for a marker on RTT; it was run on an STM32F3
//! Discovery.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use async_io::Timer;
use async_net::TcpStream;
use futures_lite::future;

use super::OpenOcdTarget;
use crate::client::Client;
use crate::process::{Builder, Error, LogLine, Session, TAIL_LINES};

/// Starts a session, runs `test` with a target on it, and stops OpenOCD.
///
/// The steps are: start OpenOCD as `builder` describes it, wait until the session is
/// ready, open one command connection, run `test`, then call [`Session::shutdown`].
/// The result is the value that `test` returned.
///
/// OpenOCD is stopped in each case. After `test` returns, with a success or with an
/// error value, the session is shut down. When `test` panics, or when this future is
/// dropped, the session is dropped, and a dropped session kills OpenOCD and its
/// descendants.
///
/// `test` gets the session too, for the log ([`wait_for_log_marker`]) and for more
/// connections.
///
/// # Errors
///
/// The errors of [`Builder::spawn`], [`Session::tcl`] and [`Session::shutdown`]. After
/// an error of the first two, `test` did not run.
/// After an error of [`Session::shutdown`], the value that `test` returned is lost. That
/// error is rare: the session kills OpenOCD when the other steps fail.
pub async fn with_target<T>(
    builder: &Builder,
    test: impl AsyncFnOnce(&mut OpenOcdTarget<TcpStream>, &Session) -> T,
) -> Result<T, Error> {
    let session = builder.spawn().await?;
    let mut target = OpenOcdTarget::new(Client::new(session.tcl().await?));

    let result = test(&mut target, &session).await;

    drop(target);
    session.shutdown().await?;

    Ok(result)
}

/// The marker did not appear in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerNotFound {
    /// `true` when the log closed before the time limit, which usually means that
    /// OpenOCD ended. `false` when the time limit ended the wait.
    pub closed: bool,

    /// The lines that the wait read, the oldest first. At most the last
    /// [`TAIL_LINES`] of them.
    pub lines: Vec<LogLine>,
}

impl fmt::Display for MarkerNotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = if self.closed {
            "the log closed"
        } else {
            "the time limit ended"
        };

        write!(f, "{reason} before the marker appeared in the log")?;

        for line in &self.lines {
            write!(f, "\n  {line}")?;
        }

        Ok(())
    }
}

impl std::error::Error for MarkerNotFound {}

/// Waits until a log line of `session` contains `marker`, and returns that line.
///
/// The wait reads the queue of log lines of the session ([`Session::log_lines`]). The
/// queue starts at the start of OpenOCD, thus a marker that arrived before this call is
/// found too. The wait removes each line that it reads. A second wait sees only the
/// lines after the marker of the first one.
///
/// The queue has a size limit and loses its oldest lines when nobody reads it. A marker
/// can be lost in this way when the firmware writes more than
/// [`QUEUE_LINES`](crate::process::QUEUE_LINES) lines before the wait starts.
/// [`LogLines::dropped`](crate::process::LogLines::dropped) counts the lost lines.
///
/// The comparison is on the text of one line. A marker with a line end in it never
/// matches.
///
/// # Errors
///
/// [`MarkerNotFound`] when `timeout` ends or the log closes first. The error has the
/// lines that the wait read.
pub async fn wait_for_log_marker(
    session: &Session,
    marker: &str,
    timeout: Duration,
) -> Result<LogLine, MarkerNotFound> {
    let mut lines = session.log_lines();
    let mut seen = VecDeque::new();

    let search = async {
        while let Some(line) = lines.next().await {
            if line.text().contains(marker) {
                return Ok(line);
            }

            if seen.len() >= TAIL_LINES {
                seen.pop_front();
            }

            seen.push_back(line);
        }

        Err(true)
    };
    let expiry = async {
        Timer::after(timeout).await;

        Err(false)
    };

    future::or(search, expiry)
        .await
        .map_err(|closed| MarkerNotFound {
            closed,
            lines: seen.into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text names the reason and shows the lines.
    #[test]
    fn display_names_the_reason() {
        let timeout = MarkerNotFound {
            closed: false,
            lines: Vec::new(),
        };
        let closed = MarkerNotFound {
            closed: true,
            lines: Vec::new(),
        };

        assert_eq!(
            timeout.to_string(),
            "the time limit ended before the marker appeared in the log"
        );
        assert_eq!(
            closed.to_string(),
            "the log closed before the marker appeared in the log"
        );
    }
}
