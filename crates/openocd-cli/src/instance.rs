//! The OpenOCD instance of one run: a session that the tool started, or an attached one.

use std::cell::RefCell;
use std::future::Future;
use std::io::{self, Write};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::time::Duration;

use ::async_net::TcpStream;
use async_io::Timer;
use futures_lite::future;
use openocd::client::Client;
use openocd::process::{Builder, LogLine, LogLines, OpenOcd, Port, Session};
use openocd::tcl::{self, Notifications, async_net};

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

    /// The port setting of the GDB interface. Only `ocdctl dap` opens it.
    pub gdb: Port,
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

    /// The Tcl commands that [`Instance::close`] sends before it stops the session.
    at_close: RefCell<Vec<String>>,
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
            at_close: RefCell::new(Vec::new()),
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

    /// Returns the address of the Tcl port, as `host:port`.
    #[cfg(feature = "tui")]
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Returns a consumer for the log lines of the session. `None` for an attached
    /// instance, which has no log here.
    #[cfg(feature = "tui")]
    #[must_use]
    pub fn log_lines(&self) -> Option<LogLines> {
        self.session.as_ref().map(Session::log_lines)
    }

    /// Returns at most `count` of the last log lines of the session, the oldest first.
    ///
    /// An attached instance has no log, and the result is then empty.
    #[cfg(feature = "mcp")]
    #[must_use]
    pub fn log_tail(&self, count: usize) -> Vec<String> {
        let tail = self.session.as_ref().map(Session::log_tail);
        let lines = tail.unwrap_or_default();
        let skip = lines.len().saturating_sub(count);

        lines.iter().skip(skip).map(ToString::to_string).collect()
    }

    /// Waits until the session reports its GDB port, at most the time limit, and returns
    /// the port.
    ///
    /// OpenOCD opens the GDB port only when a target exists, and possibly after the
    /// session is ready. With more than one target, the port is the one that OpenOCD
    /// reported last.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] when the instance is attached, or when no GDB port is open
    /// after the time limit.
    #[cfg(feature = "dap")]
    pub async fn wait_gdb_port(&self) -> Result<u16, Failure> {
        let Some(session) = &self.session else {
            return Err(Failure::new(
                Kind::Connect,
                "an attached OpenOCD has no known GDB port",
            ));
        };

        let poll = async {
            loop {
                if let Some(port) = session.gdb_port() {
                    return Ok(port);
                }

                Timer::after(Duration::from_millis(20)).await;
            }
        };
        let expiry = async {
            Timer::after(self.limit).await;
            Err(Failure::new(
                Kind::Connect,
                format!(
                    "OpenOCD opened no GDB port after {:?}; the config scripts must create a target",
                    self.limit
                ),
            ))
        };

        future::or(poll, expiry).await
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

    /// Opens a notification connection, with trace data when `trace` is `true`.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] when the connection fails, is not open in the time limit or
    /// OpenOCD refuses the notifications.
    pub async fn notifications(&self, trace: bool) -> Result<Notifications<TcpStream>, Failure> {
        let address = self.address.as_str();

        if trace {
            self.connect(async_net::subscribe_trace(address)).await
        } else {
            self.connect(async_net::subscribe(address)).await
        }
    }

    /// Opens a TCP connection to another port of the computer of OpenOCD.
    ///
    /// # Errors
    ///
    /// A connect [`Failure`] when the connection fails or is not open in the time limit.
    pub async fn data_stream(&self, port: NonZeroU16) -> Result<TcpStream, Failure> {
        let address = format!("{}:{port}", self.host());
        let attempt = async {
            TcpStream::connect(address.as_str())
                .await
                .map_err(|source| Failure::connect(&address, &source))
        };
        let expiry = async {
            Timer::after(self.limit).await;
            Err(Failure::connect_timeout(&address, self.limit))
        };

        future::or(attempt, expiry).await
    }

    /// Returns the address of the Tcl port, as `host:port`.
    #[cfg(feature = "dap")]
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Returns the host part of the address of the Tcl port.
    #[must_use]
    pub fn host(&self) -> &str {
        self.address
            .rsplit_once(':')
            .map_or(self.address.as_str(), |(host, _port)| host)
    }

    /// Adds a Tcl command that [`Instance::close`] sends.
    ///
    /// A command that changes OpenOCD for the time of one run registers its reverse
    /// here. The reverse is then sent also after an error and after a signal.
    pub fn at_close(&self, command: String) {
        self.at_close.borrow_mut().push(command);
    }

    /// Sends the commands of [`Instance::at_close`], then stops the session in a clean way.
    ///
    /// An attached instance gets the commands only. It is never stopped.
    ///
    /// When this future is dropped before it is complete, the session kills OpenOCD.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when a command fails or the OpenOCD process cannot be stopped.
    pub async fn close(self) -> Result<(), Failure> {
        let commands = self.at_close.take();
        let cleaned = limited(Some(self.limit), self.send_all(&commands)).await;

        if let Some(session) = self.session {
            session.shutdown().await.map_err(|source| {
                Failure::new(Kind::Other, format!("cannot stop OpenOCD: {source}"))
            })?;
        }

        cleaned
    }

    /// Sends each Tcl command of `commands` on a new connection.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the connection or of the first command that fails.
    async fn send_all(&self, commands: &[String]) -> Result<(), Failure> {
        if commands.is_empty() {
            return Ok(());
        }

        let mut client = self.client().await?;

        for command in commands {
            client.tcl().execute(command).await?;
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
    let mut builder = OpenOcd::builder()
        .ready_timeout(setup.limit)
        .gdb_port(setup.gdb);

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
            gdb: Port::Any,
        };
        let steps = [
            Step::Command("adapter driver dummy".to_owned()),
            Step::File(Path::new("board.cfg").to_owned()),
        ];

        let text = format!("{:?}", builder(&steps, &setup));
        let command = text.find("adapter driver dummy").unwrap();
        let file = text.find("board.cfg").unwrap();

        assert!(text.contains("my-openocd"), "{text}");
        assert!(text.contains("Any"), "{text}");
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

    /// Makes an attached instance for `address`.
    fn attached(address: &str) -> Instance {
        Instance {
            address: address.to_owned(),
            session: None,
            limit: Duration::from_secs(1),
            at_close: RefCell::new(Vec::new()),
        }
    }

    /// The host is the text before the last colon, for names and for both IP versions.
    #[test]
    fn host_is_before_the_port() {
        assert_eq!(attached("127.0.0.1:6666").host(), "127.0.0.1");
        assert_eq!(attached("probe.local:7000").host(), "probe.local");
        assert_eq!(attached("[::1]:6666").host(), "[::1]");
        assert_eq!(attached("no-port").host(), "no-port");
    }

    /// An instance with nothing to send closes without a connection.
    #[test]
    fn close_without_commands_needs_no_openocd() {
        let instance = attached("127.0.0.1:1");

        assert!(async_io::block_on(instance.close()).is_ok());
    }
}
