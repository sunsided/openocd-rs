//! The process group of a session on Unix.

use std::io;
use std::os::unix::process::CommandExt;

use async_process::Child;
use rustix::process::{Pid, Signal, kill_process_group};

/// The process group that OpenOCD leads.
///
/// OpenOCD starts as the leader of a new group, and each process that it starts joins
/// that group. A signal to the group thus reaches all of them.
pub(super) struct Group {
    /// The identifier of the group, which is the process identifier of OpenOCD.
    ///
    /// `None` when the identifier does not fit the type of the operating system. No
    /// signal is sent then.
    id: Option<Pid>,
}

impl Group {
    /// Makes the new process the leader of a new process group.
    pub(super) fn prepare(command: &mut std::process::Command) {
        command.process_group(0);
    }

    /// Takes the group of a process that was started with [`Group::prepare`].
    ///
    /// # Errors
    ///
    /// Never on this platform.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the function has the same signature as on Windows, where it can fail"
    )]
    pub(super) fn attach(child: &Child) -> io::Result<Self> {
        let id = i32::try_from(child.id()).ok().and_then(Pid::from_raw);

        Ok(Self { id })
    }

    /// Sends `SIGTERM` to all members of the group. Returns `true`: the request exists.
    pub(super) fn terminate(&self) -> bool {
        self.signal(Signal::TERM);

        true
    }

    /// Sends `SIGKILL` to all members of the group.
    pub(super) fn kill(&mut self) {
        self.signal(Signal::KILL);
    }

    /// Sends a signal to all members of the group.
    fn signal(&self, signal: Signal) {
        if let Some(id) = self.id {
            // The call fails when the group has no members, and then nothing is left to do.
            kill_process_group(id, signal).unwrap_or_default();
        }
    }
}
