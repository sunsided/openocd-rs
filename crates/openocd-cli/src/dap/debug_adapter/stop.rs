//! `disconnect` and the end of GDB and of the session.
//!
//! The DAP argument `terminateDebuggee` has no effect, and the debug adapter does not
//! declare `supportTerminateDebuggee`: a debug adapter cannot end the firmware. The
//! debug adapter detaches GDB. What the target does after that depends on OpenOCD and its
//! config scripts, for example a handler for the target event `gdb-detach`. A session
//! that `launch` started always stops; an attached OpenOCD instance never stops.

use serde_json::Value;

use super::{DebugAdapter, Link, report};
use crate::failure::Failure;

impl DebugAdapter<'_> {
    /// Answers `disconnect`: detaches and stops GDB, then stops the session.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when OpenOCD does not stop.
    pub(super) async fn disconnect(&mut self) -> Result<Value, Failure> {
        self.close().await.map(|()| Value::Null)
    }

    /// Detaches and stops GDB, then stops the session and writes the rest of its log.
    ///
    /// A second call does nothing. A failure of GDB goes to the standard error only,
    /// because it must not keep OpenOCD alive.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the OpenOCD of the session does not stop.
    pub async fn close(&mut self) -> Result<(), Failure> {
        self.end_gdb().await;

        let closed = match self.instance.take() {
            Some(instance) => Box::pin(instance.close()).await,
            None => Ok(()),
        };

        if let Some(log) = &mut self.log {
            log.finish().await;
        }

        self.log = None;

        closed
    }

    /// Detaches GDB from the target, sends `-gdb-exit` and waits for the end of GDB.
    async fn end_gdb(&mut self) {
        if self.gdb.is_none() {
            return;
        }

        // The halt before the detach is not a stop for the DAP client, which is at its end.
        self.target.configured = false;

        if self.target.connected()
            && let Err(failure) = self.detach().await
        {
            report(&format!("cannot detach GDB: {}", failure.message));
        }

        self.target.link = Link::Disconnected;

        if !self.gdb_ended
            && let Err(failure) = self.execute("-gdb-exit").await
        {
            report(&format!("GDB did not exit: {}", failure.message));
        }

        if let Some(gdb) = self.gdb.take() {
            gdb.finish().await;
        }
    }

    /// Detaches GDB from the target and lets the target run.
    ///
    /// GDB refuses `-target-detach` while the target runs (observed with GDB 17.1). The
    /// target is thus halted first. OpenOCD does not resume a target when GDB detaches
    /// (observed on OpenOCD 0.12.0 with a SAMD21). Thus `monitor resume` comes before the
    /// detach: GDB still sees a stopped target and accepts the detach.
    ///
    /// After a failed insert of a hardware breakpoint, GDB can leave the other hardware
    /// breakpoints in OpenOCD, and the target then halted after the detach (observed).
    /// Thus `monitor rbp all` removes the breakpoints of OpenOCD before the resume. A
    /// failure of it goes to the standard error only.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of a GDB command.
    async fn detach(&mut self) -> Result<(), Failure> {
        if self.target.running() {
            self.execute("-exec-interrupt").await?;
            self.wait_stop().await?;
        }

        if let Err(failure) = self.console("monitor rbp all").await {
            report(&format!(
                "cannot remove the breakpoints of OpenOCD: {}",
                failure.message
            ));
        }

        self.console("monitor resume").await?;
        self.execute("-target-detach").await.map(drop)
    }

    /// Waits until GDB reports `*stopped`, at most the time limit of one command.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when GDB ends or the time is over.
    pub(super) async fn wait_stop(&mut self) -> Result<(), Failure> {
        let limit = self.limit();
        let wait = async {
            while self.target.running() {
                let input = self.receive().await;
                self.absorb(input)?;
            }

            Ok(())
        };

        crate::instance::limited(Some(limit), wait).await
    }
}
