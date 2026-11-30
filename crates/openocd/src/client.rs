//! Typed commands for OpenOCD.
//!
//! [`Client`] is a thin layer over [`TclClient`]. Each method sends
//! one or more Tcl commands and changes the reply into a Rust value. The docs of each
//! method give the exact command text.
//!
//! This module does not open connections and does not start tasks. It has no Cargo
//! feature and needs no runtime.
//!
//! ```
//! # use openocd::client::{Client, Error};
//! # use openocd::tcl::TclClient;
//! # use futures_lite::io::{AsyncRead, AsyncWrite};
//! # async fn example<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> Result<(), Error> {
//! // `stream` is a connection to the Tcl port of OpenOCD.
//! let mut client = Client::new(TclClient::new(stream));
//!
//! for name in client.target_names().await? {
//!     println!("{name}: {:?}", client.target_state(&name).await?);
//! }
//!
//! // Commands that this module does not know stay available.
//! let speed = client.tcl().execute("adapter speed").await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Rules of this module
//!
//! - **Parseable replies first.** A method uses a command whose reply is a Tcl list, a Tcl
//!   dict or one value, if OpenOCD has one. Some commands give only text for persons. The
//!   docs of the method then say so, and the parser accepts no more than the format in the
//!   source of OpenOCD.
//! - **Capabilities, not versions.** [`Client::capabilities`] asks the OpenOCD instance
//!   which commands it has. A method that needs an absent command returns
//!   [`Error::Unsupported`] and sends nothing.
//! - **Destructive operations are explicit.** A write to memory, to a register or to flash
//!   has its own method. No other method writes as a side effect.
//! - **Caller text is quoted.** A target name, a register name or a file path cannot add a
//!   second command. See the private module `quote` for the rule.
//! - **The raw client stays reachable.** [`Client::tcl`] and [`Client::into_inner`] give
//!   the [`TclClient`], thus a vendor fork or a new command is never out of reach.
//!
//! # Current target
//!
//! Run control, memory, register and flash commands of OpenOCD act on the current target.
//! [`Client::select_target`] changes it. From the source of OpenOCD 0.12.0
//! (`add_connection` in `src/server/server.c` copies the command context): each
//! connection has its own current target.
//!
//! OpenOCD registers the target commands when the first target is made. Without a target,
//! the commands do not exist and a method gives [`Error::Unsupported`] or
//! [`Error::UnknownCommand`]. Observed on OpenOCD 0.12.0.
//!
//! # Notifications
//!
//! [`TypedNotifications`] is the same kind of layer for a notification connection. It
//! changes the names in a [`Notification`](crate::tcl::Notification) into enums.
//!
//! # What the docs are based on
//!
//! The docs of each parser say "observed" for a reply that a real OpenOCD 0.12.0 gave, and
//! "from the source" for a format that is taken from the source at the tag `v0.12.0` and
//! was not seen. Many replies that need a target with memory, registers or flash are from
//! the source. The integration tests `board::hardware_stm32f3discovery_*` check the
//! methods that they use on an STM32F3 Discovery board.
//!
//! CI runs the live tests against upstream master and the Espressif fork too. Where their
//! replies differ, the docs of the method say so. `docs/compatibility.md` in the
//! repository has the full comparison.
//!
//! # Requests block the command connection
//!
//! Tcl-RPC handles one request at a time. A command with a timeout, for example
//! [`Client::wait_for_state`], holds the command connection for that time. A flash
//! operation can take much longer. OpenOCD runs commands from all connections one after
//! the other, thus other connections wait too.

mod capabilities;
mod discovery;
mod error;
mod flash;
mod memory;
mod notifications;
mod parse;
mod quote;
mod registers;
mod rtt;
mod swo;
mod targets;
#[cfg(test)]
pub(crate) mod testing;

use futures_lite::io::{AsyncRead, AsyncWrite};

use crate::tcl::{TclClient, parse_list};

pub use capabilities::Capabilities;
pub use discovery::RunningService;
pub use error::Error;
pub use flash::{FlashBank, ProgramOptions};
pub use memory::{MAX_MEMORY_ELEMENTS, Width};
pub use notifications::{TargetEvent, TypedNotification, TypedNotifications};
pub use registers::{Register, RegisterInfo};
pub use rtt::{RttChannel, RttChannels};
pub use targets::{Endian, ResetMode, TargetProperties, TargetState};

/// Typed commands on one command connection.
///
/// The methods are in groups: capabilities, targets and run control, memory, registers,
/// flash, discovery and RTT. See the [module docs](self) for the rules that all methods
/// follow.
///
/// A dropped request and a poisoned connection behave as [`TclClient`] documents.
#[derive(Debug)]
pub struct Client<S> {
    /// The command connection.
    tcl: TclClient<S>,
    /// The result of the capability probe. `None` until the first probe.
    capabilities: Option<Capabilities>,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Makes a typed client for a command connection. Sends nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// # use futures_lite::io::{AsyncRead, AsyncWrite};
    /// use openocd::client::Client;
    /// use openocd::tcl::TclClient;
    ///
    /// # async fn example<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> Result<(), openocd::client::Error> {
    /// // `stream` is a connection to the Tcl port of OpenOCD.
    /// let mut client = Client::new(TclClient::new(stream));
    /// let names = client.target_names().await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn new(tcl: TclClient<S>) -> Self {
        Self {
            tcl,
            capabilities: None,
        }
    }

    /// Returns the Tcl client, for commands that this type does not have.
    ///
    /// Errors of the Tcl client convert to [`Error`] with `?`.
    pub fn tcl(&mut self) -> &mut TclClient<S> {
        &mut self.tcl
    }

    /// Returns the Tcl client and drops the result of the capability probe.
    #[must_use]
    pub fn into_inner(self) -> TclClient<S> {
        self.tcl
    }

    /// Returns the version line of OpenOCD.
    ///
    /// Sends `version`. Observed on OpenOCD 0.12.0: `Open On-Chip Debugger 0.12.0`. Do not
    /// derive features from this text. Use [`Client::capabilities`].
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn version(&mut self) -> Result<String, Error> {
        self.run("version").await
    }

    /// Runs `command` and returns the result text. Classifies a command error.
    ///
    /// # Errors
    ///
    /// Each [`Error`] variant but [`Error::Unsupported`], [`Error::UnexpectedReply`] and
    /// [`Error::InvalidArgument`].
    pub(crate) async fn run(&mut self, command: &str) -> Result<String, Error> {
        Ok(self.tcl.execute(command).await?)
    }

    /// Runs `command` and splits the result text as a Tcl list.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the text is not a Tcl list, and the errors of
    /// [`Client::run`].
    pub(crate) async fn run_list(&mut self, command: &str) -> Result<Vec<String>, Error> {
        let reply = self.run(command).await?;

        parse_list(&reply).map_err(|_| Error::unexpected(command, &reply))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{assert_sent, block_on, scripted};
    use super::*;

    /// `version` sends the command and returns the text.
    #[test]
    fn version_round_trip() {
        let mut client = scripted(None, &["0 Open On-Chip Debugger 0.12.0"]);

        assert_eq!(
            block_on(client.version()).unwrap(),
            "Open On-Chip Debugger 0.12.0"
        );
        assert_sent(client, &["version"]);
    }

    /// The raw client is reachable, and its command errors convert with `?`.
    #[test]
    fn raw_client_is_reachable() {
        /// Runs a raw command through the typed error.
        async fn raw(
            client: &mut Client<crate::tcl::script::ScriptedStream>,
        ) -> Result<String, Error> {
            Ok(client.tcl().execute("adapter speed").await?)
        }

        let mut client = scripted(None, &["0 adapter speed: 100 kHz\n", "-4 NONE "]);

        assert_eq!(
            block_on(raw(&mut client)).unwrap(),
            "adapter speed: 100 kHz\n"
        );
        assert!(matches!(
            block_on(raw(&mut client)),
            Err(Error::NoDetail { code: -4 })
        ));
        assert!(!client.tcl().is_poisoned());
        assert_sent(client, &["adapter speed", "adapter speed"]);
    }

    /// A reply that is not a Tcl list gives the unexpected-reply error with the raw text.
    #[test]
    fn run_list_refuses_malformed_text() {
        let mut client = scripted(None, &["0 {open"]);

        assert!(matches!(
            block_on(client.run_list("target names")),
            Err(Error::UnexpectedReply { command, reply })
                if command == "target names" && reply == "{open"
        ));
        assert_sent(client, &["target names"]);
    }

    /// A connection failure is wrapped and not classified.
    #[test]
    fn connection_failure_is_wrapped() {
        let mut client = scripted(None, &[]);

        assert!(matches!(
            block_on(client.version()),
            Err(Error::Tcl(crate::tcl::Error::Disconnected))
        ));
        assert_sent(client, &["version"]);
    }
}
