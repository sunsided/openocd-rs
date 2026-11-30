//! The Job Object of a session on Windows.

use std::io;
use std::os::windows::io::AsRawHandle;

use async_process::Child;
use win32job::Job;

/// The Job Object that holds OpenOCD and each process that it starts.
///
/// The job has the limit `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Windows kills all
/// processes of the job when the last handle to the job closes. This also occurs when
/// the program that owns the session ends for any reason.
pub(super) struct Group {
    /// The job. `None` after the job was closed to kill its processes.
    job: Option<Job>,
}

impl Group {
    /// Does nothing: a process joins the job after its start.
    pub(super) fn prepare(_command: &mut std::process::Command) {}

    /// Makes a job that kills its processes on close and puts the process into it.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it refuses the job or the assignment.
    pub(super) fn attach(child: &Child) -> io::Result<Self> {
        let job = Job::create().map_err(io::Error::other)?;
        let mut limits = job.query_extended_limit_info().map_err(io::Error::other)?;
        limits.limit_kill_on_job_close();
        job.set_extended_limit_info(&limits)
            .map_err(io::Error::other)?;

        let handle = isize::try_from(child.as_raw_handle().addr())
            .map_err(|_| io::Error::other("the process handle is not a valid handle value"))?;
        job.assign_process(handle).map_err(io::Error::other)?;

        Ok(Self { job: Some(job) })
    }

    /// Returns `false`: Windows has no request that a process without a console obeys.
    #[expect(
        clippy::unused_self,
        reason = "the function has the same signature as on Unix, where it sends a signal"
    )]
    pub(super) fn terminate(&self) -> bool {
        false
    }

    /// Closes the job. Windows then kills all processes in it.
    pub(super) fn kill(&mut self) {
        drop(self.job.take());
    }
}
