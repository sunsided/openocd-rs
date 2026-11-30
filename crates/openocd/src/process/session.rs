//! A running OpenOCD process that this crate started and must stop.

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::time::Duration;

use ::async_net::TcpStream;
use async_channel::Receiver;
use async_io::Timer;
use futures_lite::future;

use super::binary::start_error;
use super::builder::{Builder, Timeouts};
use super::child::OwnedChild;
use super::error::Error;
use super::log::{LogLine, LogLines, Pump, Shared};
use super::version::Version;
use crate::tcl::{Notifications, TclClient, async_net};

/// The time between two attempts to get a reply from the Tcl port of a new process.
const PROBE_PAUSE: Duration = Duration::from_millis(50);

/// The time that the reader thread has to read the last lines of a process that ended.
const DRAIN_GRACE: Duration = Duration::from_secs(5);

/// How the start of a process ended.
enum Startup {
    /// OpenOCD replied on this Tcl port.
    Ready(u16),
    /// OpenOCD ended with this status before it replied.
    Exited(ExitStatus),
}

/// An OpenOCD instance that this crate started and must stop.
///
/// A session is ready from the moment [`Builder::spawn`] returns it. Call
/// [`Session::shutdown`] to stop OpenOCD in a clean way. A session that is dropped kills
/// the OpenOCD process and all processes that OpenOCD started.
pub struct Session {
    /// The OpenOCD process and its group.
    child: OwnedChild,
    /// The state that the reader thread fills from the log.
    shared: Arc<Shared>,
    /// The read end of the queue of log lines.
    lines: Receiver<LogLine>,
    /// The Tcl port on which OpenOCD replied. `0` until the session is ready.
    tcl_port: u16,
    /// The time limits of the session.
    timeouts: Timeouts,
}

impl Session {
    /// Starts OpenOCD as `builder` describes it and waits until the session is ready.
    ///
    /// # Errors
    ///
    /// See [`Builder::spawn`].
    pub(super) async fn start(builder: &Builder) -> Result<Self, Error> {
        let binary = builder.binary_path();
        let command = command(builder, &binary)?;
        let (child, pipes) =
            OwnedChild::spawn(command).map_err(|source| start_error(&binary, source))?;

        let (pump, handles) = Pump::new();
        let mut session = Self {
            child,
            shared: handles.shared,
            lines: handles.lines,
            tcl_port: 0,
            timeouts: builder.timeouts(),
        };

        pump.start(pipes.stdout, pipes.stderr)?;
        session.tcl_port = session.await_ready(&handles.tcl_ports).await?;

        Ok(session)
    }

    /// Returns the process identifier of OpenOCD.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Returns the Tcl port of the session.
    #[must_use]
    pub fn tcl_port(&self) -> u16 {
        self.tcl_port
    }

    /// Returns the address of the Tcl port. The host is always `127.0.0.1`.
    #[must_use]
    pub fn tcl_address(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.tcl_port))
    }

    /// Returns the GDB port that OpenOCD reported last.
    ///
    /// The result is `None` when the port is off, and until OpenOCD writes the port to
    /// its log. OpenOCD opens the port only when a target exists, and this can occur
    /// after the session is ready.
    #[must_use]
    pub fn gdb_port(&self) -> Option<u16> {
        self.shared.ports().gdb
    }

    /// Returns the Telnet port that OpenOCD reported.
    ///
    /// The result is `None` when the port is off, and until OpenOCD writes the port to
    /// its log.
    #[must_use]
    pub fn telnet_port(&self) -> Option<u16> {
        self.shared.ports().telnet
    }

    /// Returns the version that OpenOCD wrote at the start of its log.
    ///
    /// The result is `None` when the log has no line with the product name.
    #[must_use]
    pub fn version(&self) -> Option<Version> {
        self.shared.version()
    }

    /// Returns a copy of the last log lines, the oldest first.
    ///
    /// The session keeps at most [`TAIL_LINES`](super::TAIL_LINES) lines and
    /// [`TAIL_BYTES`](super::TAIL_BYTES) bytes of text.
    #[must_use]
    pub fn log_tail(&self) -> Vec<LogLine> {
        self.shared.tail()
    }

    /// Returns a consumer for the log lines of the session.
    ///
    /// See [`LogLines`] for the size of the queue and for what occurs when it is full.
    #[must_use]
    pub fn log_lines(&self) -> LogLines {
        LogLines::new(self.lines.clone(), Arc::clone(&self.shared))
    }

    /// Opens a command connection to the Tcl port of the session.
    ///
    /// # Errors
    ///
    /// [`Error::Tcl`] when the connection fails.
    pub async fn tcl(&self) -> Result<TclClient<TcpStream>, Error> {
        Ok(async_net::connect(self.tcl_address()).await?)
    }

    /// Opens a notification connection to the Tcl port of the session.
    ///
    /// # Errors
    ///
    /// [`Error::Tcl`] when the connection fails or OpenOCD refuses the notifications.
    pub async fn notifications(&self) -> Result<Notifications<TcpStream>, Error> {
        Ok(async_net::subscribe(self.tcl_address()).await?)
    }

    /// Opens a notification connection that also receives trace data.
    ///
    /// # Errors
    ///
    /// [`Error::Tcl`] when the connection fails or OpenOCD refuses the notifications.
    pub async fn trace_notifications(&self) -> Result<Notifications<TcpStream>, Error> {
        Ok(async_net::subscribe_trace(self.tcl_address()).await?)
    }

    /// Waits until the OpenOCD process ends and returns its exit status.
    ///
    /// This call does not stop OpenOCD. Use it to see that OpenOCD ended by itself. The
    /// call can be dropped and started again.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the operating system cannot report the status.
    pub async fn wait(&mut self) -> Result<ExitStatus, Error> {
        Ok(self.child.wait().await?)
    }

    /// Returns the exit status if the OpenOCD process ended already.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the operating system cannot report the status.
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, Error> {
        Ok(self.child.try_wait()?)
    }

    /// Stops OpenOCD and returns its exit status.
    ///
    /// The steps are, each with its time limit from the [`Builder`]:
    ///
    /// 1. Send the raw command `shutdown` to the Tcl port and wait for the end.
    /// 2. On Unix, send `SIGTERM` to the process group and wait for the end. Windows has
    ///    no such step.
    /// 3. Kill the process and its descendants and wait for the end.
    ///
    /// The exit status shows which step ended OpenOCD. After step 1 it is the exit code
    /// `0`. After the other steps it is the signal on Unix, and the exit code `1` on
    /// Windows.
    ///
    /// # Errors
    ///
    /// - [`Error::Io`] when the operating system cannot report the status.
    /// - [`Error::StillRunning`] when the process is still there after step 3.
    pub async fn shutdown(mut self) -> Result<ExitStatus, Error> {
        if let Some(status) = self.request_shutdown().await? {
            return Ok(status);
        }

        if self.child.terminate() {
            let limit = self.timeouts.terminate;

            if let Some(status) = self.child.wait_for(limit).await? {
                return Ok(status);
            }
        }

        self.child.kill();
        let status = self.child.wait_for(self.timeouts.kill).await?;

        status.ok_or(Error::StillRunning { pid: self.pid() })
    }

    /// Sends the command `shutdown` and waits for the end of the process.
    ///
    /// Returns `None` when the process still runs after the time limit of the step.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it cannot report the status.
    async fn request_shutdown(&mut self) -> io::Result<Option<ExitStatus>> {
        // Another process can own the port when OpenOCD is gone. Send nothing then.
        if let Some(status) = self.child.try_wait()? {
            return Ok(Some(status));
        }

        let address = self.tcl_address();
        let limit = self.timeouts.shutdown;
        let expiry = async {
            Timer::after(limit).await;
            Ok(None)
        };
        let exit = async {
            send_shutdown(address).await;
            self.child.wait().await.map(Some)
        };

        future::or(exit, expiry).await
    }

    /// Waits until OpenOCD replies on its Tcl port and returns that port.
    ///
    /// # Errors
    ///
    /// The errors of [`Builder::spawn`] that can occur after the start of the process.
    async fn await_ready(&mut self, tcl_ports: &Receiver<u16>) -> Result<u16, Error> {
        let limit = self.timeouts.ready;
        let expiry = async {
            Timer::after(limit).await;
            None
        };
        let startup = future::or(async { Some(self.startup(tcl_ports).await) }, expiry).await;

        match startup {
            Some(Ok(Startup::Ready(port))) => Ok(port),
            Some(Ok(Startup::Exited(status))) => Err(self.exit_error(status)),
            Some(Err(source)) => Err(Error::Io(source)),
            None => Err(Error::ReadyTimeout {
                limit,
                log: self.log_tail(),
            }),
        }
    }

    /// Follows the start of the process until OpenOCD replies or ends.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it cannot report the exit status.
    async fn startup(&mut self, tcl_ports: &Receiver<u16>) -> io::Result<Startup> {
        let reported = {
            let port = async { Ok(tcl_ports.recv().await.ok()) };
            let exit = async { self.child.wait().await.map(|_| None) };

            future::or(port, exit).await?
        };

        if let Some(port) = reported {
            let ready = async {
                probe(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await;
                Ok(true)
            };
            let exit = async { self.child.wait().await.map(|_| false) };

            if future::or(ready, exit).await? {
                return Ok(Startup::Ready(port));
            }
        }

        // Without a port, the reader thread ended or the process ended.
        let status = self.child.wait().await?;
        drain(tcl_ports).await;

        Ok(Startup::Exited(status))
    }

    /// Builds the error for a process that ended before the session was ready.
    fn exit_error(&self, status: ExitStatus) -> Error {
        let log = self.log_tail();

        match self.shared.bind_failure() {
            Some((service, port)) => Error::PortUnavailable {
                service,
                port,
                status,
                log,
            },
            None => Error::ExitedBeforeReady { status, log },
        }
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.pid())
            .field("tcl_port", &self.tcl_port)
            .finish_non_exhaustive()
    }
}

/// Builds the command that starts OpenOCD.
///
/// # Errors
///
/// [`Error::Io`] when the working directory of the builder is not a directory. Without
/// this check, the operating system reports the same error as for a missing binary.
fn command(builder: &Builder, binary: &Path) -> Result<Command, Error> {
    let mut command = Command::new(binary);
    command
        .args(builder.arguments())
        .envs(builder.environment());

    if let Some(directory) = builder.working_dir() {
        if !directory.is_dir() {
            let text = format!("{} is not a directory", directory.display());
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, text)));
        }

        command.current_dir(directory);
    }

    Ok(command)
}

/// Sends an empty command to `address` again and again until OpenOCD replies.
///
/// OpenOCD opens its Tcl port before it runs `init`, and replies only after `init`. The
/// function never returns an error: the caller stops it when the process ends or the
/// time limit is over.
async fn probe(address: SocketAddr) {
    loop {
        if let Ok(mut client) = async_net::connect(address).await {
            if client.execute_raw("").await.is_ok() {
                return;
            }
        }

        Timer::after(PROBE_PAUSE).await;
    }
}

/// Sends the raw command `shutdown` to `address`.
///
/// Failures have no effect: the caller sees the result in the end of the process.
async fn send_shutdown(address: SocketAddr) {
    if let Ok(mut client) = async_net::connect(address).await {
        // OpenOCD sends an empty reply and closes the connection, or closes it at once.
        drop(client.execute_raw("shutdown").await);
    }
}

/// Waits until the reader thread read the pipes to their end, but not longer than
/// [`DRAIN_GRACE`].
///
/// The queue of Tcl ports closes when the reader thread ends. A descendant of OpenOCD
/// that keeps a pipe open is the reason for the time limit.
async fn drain(tcl_ports: &Receiver<u16>) {
    let closed = async { while tcl_ports.recv().await.is_ok() {} };
    let expiry = async {
        Timer::after(DRAIN_GRACE).await;
    };

    future::or(closed, expiry).await;
}
