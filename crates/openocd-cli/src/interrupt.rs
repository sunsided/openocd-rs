//! Ctrl-C and the terminate signal, so that a session is stopped before the tool ends.
//!
//! On Unix, OpenOCD runs in its own process group and does not get the Ctrl-C of the
//! terminal. The tool thus takes the signal itself, drops the work in progress and stops
//! the session. The crate `async-signal` does this without unsafe code in this crate. It
//! takes `SIGINT` and `SIGTERM` on Unix and Ctrl-C on Windows.

use std::future::Future;

use async_signal::{Signal, Signals};
use futures_lite::{StreamExt, future};

use crate::failure::Failure;

/// The signals that stop the tool.
#[cfg(unix)]
const SIGNALS: [Signal; 2] = [Signal::Int, Signal::Term];

/// The signals that stop the tool. Windows has Ctrl-C only.
#[cfg(not(unix))]
const SIGNALS: [Signal; 1] = [Signal::Int];

/// The registration for the signals that stop the tool.
///
/// While this value exists, a signal does not end the process. It ends the work that
/// [`Interrupt::guard`] runs.
#[derive(Debug)]
pub struct Interrupt {
    /// The stream of received signals.
    signals: Signals,
}

impl Interrupt {
    /// Registers for the signals.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the operating system refuses the registration.
    pub fn install() -> Result<Self, Failure> {
        Ok(Self {
            signals: Signals::new(SIGNALS)?,
        })
    }

    /// Runs `work` until it is complete or a signal arrives.
    ///
    /// A signal drops `work`. A second call waits for a new signal.
    ///
    /// # Errors
    ///
    /// The interrupted [`Failure`] after a signal, and the errors of `work`.
    pub async fn guard<T>(
        &mut self,
        work: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let signal = async {
            if self.signals.next().await.is_none() {
                // Without a signal source, nothing can interrupt the work.
                future::pending::<()>().await;
            }

            Err(Failure::interrupted())
        };

        future::or(work, signal).await
    }
}
