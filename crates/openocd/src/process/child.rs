//! The OpenOCD process of a session, together with all processes that it starts.

use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use async_io::Timer;
use async_process::{Child, ChildStderr, ChildStdout, Command};
use futures_lite::future;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix::Group;
#[cfg(windows)]
use windows::Group;

/// The pipes from which the session reads the log of a new process.
pub(super) struct Pipes {
    /// The standard output of the process.
    pub(super) stdout: ChildStdout,
    /// The standard error of the process.
    pub(super) stderr: ChildStderr,
}

/// A process that does not outlive this value, and neither do its descendants.
///
/// When the value is dropped and the process still runs, the value kills the process
/// and all members of its group.
pub(super) struct OwnedChild {
    /// The handle of the process.
    child: Child,
    /// The process group or the Job Object that holds the process and its descendants.
    group: Group,
    /// The exit status. `None` until a call sees the end of the process.
    status: Option<ExitStatus>,
}

impl OwnedChild {
    /// Starts `command` in its own group, with a closed input and with pipes for its output.
    ///
    /// # Errors
    ///
    /// The error of the operating system when the process does not start or the group
    /// cannot take it. In the second case the process is killed.
    pub(super) fn spawn(mut command: std::process::Command) -> io::Result<(Self, Pipes)> {
        Group::prepare(&mut command);

        let mut child = Command::from(command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let group = match Group::attach(&child) {
            Ok(group) => group,
            Err(error) => {
                // The process has no group yet, so only the process itself can be killed.
                drop(child.kill());
                return Err(error);
            }
        };

        let pipes = child.stdout.take().zip(child.stderr.take());
        let mut owned = Self {
            child,
            group,
            status: None,
        };

        let Some((stdout, stderr)) = pipes else {
            owned.kill();
            return Err(io::Error::other("the new process has no output pipes"));
        };

        Ok((owned, Pipes { stdout, stderr }))
    }

    /// Returns the process identifier that the operating system gave to the process.
    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    /// Waits until the process ends and returns its exit status.
    ///
    /// When the process is gone, the remaining members of its group are killed.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it cannot report the status.
    pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }

        let status = self.child.status().await?;

        Ok(self.record_exit(status))
    }

    /// Waits for the end of the process, but not longer than `limit`.
    ///
    /// Returns `None` when the process still runs after `limit`.
    ///
    /// # Errors
    ///
    /// The errors of [`OwnedChild::wait`].
    pub(super) async fn wait_for(&mut self, limit: Duration) -> io::Result<Option<ExitStatus>> {
        let expiry = async {
            Timer::after(limit).await;
            Ok(None)
        };

        future::or(async { self.wait().await.map(Some) }, expiry).await
    }

    /// Returns the exit status if the process ended already.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it cannot report the status.
    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.status.is_some() {
            return Ok(self.status);
        }

        let status = self.child.try_status()?;

        Ok(status.map(|status| self.record_exit(status)))
    }

    /// Asks the process and its descendants to stop.
    ///
    /// Returns `false` on a platform that has no such request. Nothing occurs then.
    pub(super) fn terminate(&mut self) -> bool {
        self.status.is_none() && self.group.terminate()
    }

    /// Kills the process and its descendants. The process cannot refuse this.
    pub(super) fn kill(&mut self) {
        if self.status.is_some() {
            return;
        }

        // The process is killed first, so that its exit status comes from this call and
        // not from the group. The process is not reaped yet, so the group still exists.
        drop(self.child.kill());
        self.group.kill();
    }

    /// Stores the exit status and kills the descendants that are still there.
    fn record_exit(&mut self, status: ExitStatus) -> ExitStatus {
        self.group.kill();
        self.status = Some(status);

        status
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.kill();
    }
}
