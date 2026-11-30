//! The OpenOCD instance of one run: a session that the tool started, or an attached one.

use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use ::async_net::TcpStream;
use async_io::Timer;
use futures_lite::future;
use openocd::client::Client;
use openocd::process::{Builder, LogLine, LogLines, OpenOcd, Session};
use openocd::tcl::{self, async_net};

use crate::cli::{Plan, Step};
use crate::failure::{Failure, Kind};

/// The time that the tool waits for the end of the log after it stopped a session.
const LOG_END_LIMIT: Duration = Duration::from_secs(2);

/// What a session needs besides its steps.
#[derive(Debug)]
pub struct Setup<'a> {
    /// The OpenOCD binary. `None` selects the discovery rules of the library.
    pub binary: Option<&'a PathBuf>,

    /// The `-s` directories, in the sequence of the command line.
    pub search: &'a [PathBuf],

    /// The time limit for the start of OpenOCD and for each connection.
    pub limit: Duration,
}

/// The OpenOCD instance that the commands of one run talk to.
#[derive(Debug)]
pub struct Instance {
    /// The address of the Tcl port, as `host:port`.
    address: String,

    /// The session, when the tool started OpenOCD itself. `None` for an attached instance.
    session: Option<Session>,

    /// The time limit for each connection.
    limit: Duration,
}

impl Instance {
    /// Gets the instance that `plan` describes. Starts OpenOCD for a session.
    ///
    /// An attached instance is not contacted here. The first connection shows if it is
    /// there.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] with the last log lines when OpenOCD does not start.
    pub async fn open(plan: &Plan, setup: &Setup<'_>) -> Result<Self, Failure> {
        let (address, session) = match plan {
            Plan::Attach(address) => (address.clone(), None),
            Plan::Spawn(steps) => {
                let session = builder(steps, setup).spawn().await?;

                (session.tcl_address().to_string(), Some(session))
            }
        };

        Ok(Self {
            address,
            session,
            limit: setup.limit,
        })
    }

    /// Returns the forwarder for the log of the session.
    ///
    /// The forwarder does nothing when `enabled` is `false` or the instance is attached.
    #[must_use]
    pub fn log(&self, enabled: bool) -> LogForward {
        LogForward {
            lines: self
                .session
                .as_ref()
                .filter(|_| enabled)
                .map(Session::log_lines),
        }
    }

    /// Opens a command connection and makes a typed client for it.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] when the connection fails or is not open in the time limit.
    pub async fn client(&self) -> Result<Client<TcpStream>, Failure> {
        let client = self
            .connect(async_net::connect(self.address.as_str()))
            .await?;

        Ok(Client::new(client))
    }

    /// Stops the session in a clean way. Does nothing for an attached instance.
    ///
    /// When this future is dropped before it is complete, the session kills OpenOCD.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the OpenOCD process cannot be stopped.
    pub async fn close(self) -> Result<(), Failure> {
        if let Some(session) = self.session {
            session.shutdown().await.map_err(|source| {
                Failure::new(Kind::Other, format!("cannot stop OpenOCD: {source}"))
            })?;
        }

        Ok(())
    }

    /// Runs the connection attempt `attempt` with the time limit of the instance.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] that names the address.
    async fn connect<T>(
        &self,
        attempt: impl Future<Output = Result<T, tcl::Error>>,
    ) -> Result<T, Failure> {
        match async_net::timeout(self.limit, attempt).await {
            Ok(connection) => Ok(connection),
            Err(tcl::Error::Timeout) => Err(Failure::connect_timeout(&self.address, self.limit)),
            Err(source) => Err(Failure::connect(&self.address, &source)),
        }
    }
}

/// Builds the description of the session for `steps`.
fn builder(steps: &[Step], setup: &Setup<'_>) -> Builder {
    let mut builder = OpenOcd::builder().ready_timeout(setup.limit);

    if let Some(binary) = setup.binary {
        builder = builder.binary(binary);
    }

    for directory in setup.search {
        builder = builder.search_dir(directory);
    }

    for step in steps {
        builder = match step {
            Step::File(script) => builder.config(script),
            Step::Command(command) => builder.command(command),
        };
    }

    builder
}

/// Writes the log lines of a session to the standard error.
#[derive(Debug)]
pub struct LogForward {
    /// The consumer of the log lines. `None` when there is nothing to forward.
    lines: Option<LogLines>,
}

impl LogForward {
    /// Runs `work` and writes each log line that arrives in that time.
    pub async fn during<T>(&mut self, work: impl Future<Output = T>) -> T {
        let forward = async {
            if let Some(lines) = &mut self.lines {
                while let Some(line) = lines.next().await {
                    write_line(&line);
                }
            }

            // The log is closed or off. Only `work` can end the wait.
            future::pending().await
        };

        future::or(work, forward).await
    }

    /// Writes the last log lines of a session that was stopped.
    ///
    /// The log ends when OpenOCD closed its output. A descendant of OpenOCD can keep the
    /// output open, thus the wait for the end is not longer than [`LOG_END_LIMIT`].
    pub async fn finish(&mut self) {
        let Some(lines) = &mut self.lines else {
            return;
        };

        let rest = async {
            while let Some(line) = lines.next().await {
                write_line(&line);
            }
        };
        let expiry = async {
            Timer::after(LOG_END_LIMIT).await;
        };

        future::or(rest, expiry).await;
    }
}

/// Writes one log line of OpenOCD to the standard error.
fn write_line(line: &LogLine) {
    // A closed standard error must not stop the command.
    drop(writeln!(io::stderr(), "openocd: {line}"));
}

/// Runs `work` and stops it when `limit` is over. `None` is no limit.
///
/// # Errors
///
/// The timeout [`Failure`] when the time is over, and the errors of `work`.
pub async fn limited<T>(
    limit: Option<Duration>,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let expiry = async {
        match limit {
            Some(limit) => {
                Timer::after(limit).await;
                Err(Failure::timeout(limit))
            }
            None => future::pending().await,
        }
    };

    future::or(work, expiry).await
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The builder gets the binary, the search directories and the steps in sequence.
    #[test]
    fn builder_keeps_the_sequence() {
        let binary = PathBuf::from("my-openocd");
        let search = [PathBuf::from("scripts")];
        let setup = Setup {
            binary: Some(&binary),
            search: &search,
            limit: Duration::from_secs(1),
        };
        let steps = [
            Step::Command("adapter driver dummy".to_owned()),
            Step::File(Path::new("board.cfg").to_owned()),
        ];

        let text = format!("{:?}", builder(&steps, &setup));
        let command = text.find("adapter driver dummy").unwrap();
        let file = text.find("board.cfg").unwrap();

        assert!(text.contains("my-openocd"), "{text}");
        assert!(text.contains("scripts"), "{text}");
        assert!(command < file, "{text}");
    }

    /// A limit ends work that does not end by itself, and no limit lets work complete.
    #[test]
    fn limit_ends_the_work() {
        let endless = limited(
            Some(Duration::from_millis(10)),
            future::pending::<Result<(), Failure>>(),
        );
        let done = limited(None, async { Ok(7) });

        assert_eq!(async_io::block_on(endless).unwrap_err().kind, Kind::Timeout);
        assert_eq!(async_io::block_on(done).unwrap(), 7);
    }
}
