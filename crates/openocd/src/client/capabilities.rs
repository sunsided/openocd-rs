//! Capability probe: which commands an OpenOCD instance has.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::{Client, Error};
use crate::tcl::parse_list;

/// The commands that the probe asks for, in the order of the reply.
///
/// These names go into braces without quoting. Thus they must be constants of this crate,
/// without braces and without a backslash.
const PROBED: [&str; 8] = [
    "read_memory",
    "write_memory",
    "get_reg",
    "set_reg",
    "rtt setup",
    "rtt server start",
    "flash write_image",
    "services",
];

/// The commands that one OpenOCD instance has.
///
/// The client finds each value with the Jim Tcl command `exists -command <name>`. It does
/// not derive a value from the version of OpenOCD. The probe does not touch a target.
///
/// The probe does not use `info commands <name>`: from jimtcl 0.84 on (commit `08de803`),
/// `info commands` leaves out each command whose name has a space, for example
/// `rtt server start`. Observed with upstream OpenOCD built with its bundled jimtcl 0.84.
/// `exists -command` finds these commands in jimtcl 0.83 and 0.84. See
/// `docs/compatibility.md`.
///
/// OpenOCD registers some commands late. The target commands exist only after the first
/// target is made, and the `flash` commands that touch a flash bank exist only when a
/// flash bank is configured. Thus the values describe the instance at the time of the
/// probe. Use [`Client::probe_capabilities`] to ask again.
///
/// Observed on OpenOCD 0.12.0 with a `testee` target: `read_memory`, `write_memory`,
/// `get_reg`, `set_reg` and `rtt server start` are present. `rtt setup`,
/// `flash write_image` and `services` are absent. Upstream master (2026-11) and the
/// Espressif fork `v0.12.0-esp32-20260831` have `services` too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one independent fact, and no two fields make one state"
)]
pub struct Capabilities {
    /// The command `read_memory` exists.
    pub read_memory: bool,

    /// The command `write_memory` exists.
    pub write_memory: bool,

    /// The command `get_reg` exists.
    pub get_reg: bool,

    /// The command `set_reg` exists.
    pub set_reg: bool,

    /// The command `rtt setup` exists, and with it the RTT commands of a target.
    ///
    /// The command `rtt` alone does not show this: it also exists when OpenOCD has only
    /// `rtt server`.
    pub rtt_setup: bool,

    /// The command `rtt server start` exists.
    pub rtt_server: bool,

    /// The command `flash write_image` exists.
    ///
    /// From `src/flash/nor/tcl.c` of OpenOCD 0.12.0: OpenOCD registers it together with
    /// `flash erase_sector` and `flash erase_address`.
    pub flash_write_image: bool,

    /// The command `services` exists. OpenOCD 0.12.0 does not have it. Upstream added it
    /// after 0.12.0 (commit `43441cd83`). See [`Client::services`].
    pub services: bool,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Returns the capabilities of the OpenOCD instance.
    ///
    /// The first call sends the probe, see [`Client::probe_capabilities`]. Later calls
    /// return the stored result and send nothing.
    ///
    /// # Errors
    ///
    /// The errors of [`Client::probe_capabilities`].
    pub async fn capabilities(&mut self) -> Result<Capabilities, Error> {
        match self.capabilities {
            Some(capabilities) => Ok(capabilities),
            None => self.probe_capabilities().await,
        }
    }

    /// Asks the OpenOCD instance for its capabilities and stores the result.
    ///
    /// Sends one request. It contains `[exists -command {<name>}]` for each field of
    /// [`Capabilities`], in a Tcl `list` command:
    ///
    /// ```text
    /// list [exists -command {read_memory}] [exists -command {write_memory}] ...
    /// ```
    ///
    /// An element of the reply is `1` when the command exists and `0` when it is absent.
    /// Observed on OpenOCD 0.12.0, upstream master and the Espressif fork.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the reply is not a list of `0` and `1` with one
    /// element for each probed command. See [`Error`] for the other errors.
    pub async fn probe_capabilities(&mut self) -> Result<Capabilities, Error> {
        let command = probe_command();
        let reply = self.run(&command).await?;
        let capabilities =
            parse_probe(&reply).ok_or_else(|| Error::unexpected(&command, &reply))?;
        self.capabilities = Some(capabilities);

        Ok(capabilities)
    }

    /// Makes sure that the OpenOCD instance has `command`.
    ///
    /// `select` reads the field of [`Capabilities`] that belongs to `command`.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the command is absent, and the errors of
    /// [`Client::capabilities`].
    pub(crate) async fn require(
        &mut self,
        select: fn(&Capabilities) -> bool,
        command: &'static str,
    ) -> Result<(), Error> {
        if select(&self.capabilities().await?) {
            Ok(())
        } else {
            Err(Error::Unsupported { command })
        }
    }
}

/// Reads the reply of the probe: one list element for each name in [`PROBED`].
///
/// Returns `None` when the text is not a Tcl list of that length, or when an element is
/// not `0` or `1`.
fn parse_probe(reply: &str) -> Option<Capabilities> {
    let present: Vec<bool> = parse_list(reply)
        .ok()?
        .iter()
        .map(|element| match element.as_str() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        })
        .collect::<Option<_>>()?;

    let [
        read_memory,
        write_memory,
        get_reg,
        set_reg,
        rtt_setup,
        rtt_server,
        flash_write_image,
        services,
    ] = present.as_slice()
    else {
        return None;
    };

    Some(Capabilities {
        read_memory: *read_memory,
        write_memory: *write_memory,
        get_reg: *get_reg,
        set_reg: *set_reg,
        rtt_setup: *rtt_setup,
        rtt_server: *rtt_server,
        flash_write_image: *flash_write_image,
        services: *services,
    })
}

/// Builds the Tcl command that asks for each name in [`PROBED`].
fn probe_command() -> String {
    let mut command = String::from("list");

    for name in PROBED {
        command.push_str(" [exists -command {");
        command.push_str(name);
        command.push_str("}]");
    }

    command
}

#[cfg(test)]
mod tests {
    use super::super::testing::{PROBE, assert_sent, block_on, scripted};
    use super::*;

    /// The reply of OpenOCD 0.12.0 with a `testee` target, as observed.
    const WITH_TARGET: &str = "0 1 1 1 1 0 1 0 0";

    /// The reply of OpenOCD 0.12.0 without a target, as observed.
    const WITHOUT_TARGET: &str = "0 0 0 0 0 0 1 0 0";

    /// The observed reply with a target gives the documented values.
    #[test]
    fn probe_with_target() {
        let mut client = scripted(None, &[WITH_TARGET]);

        let capabilities = block_on(client.capabilities()).unwrap();

        assert_eq!(
            capabilities,
            Capabilities {
                read_memory: true,
                write_memory: true,
                get_reg: true,
                set_reg: true,
                rtt_setup: false,
                rtt_server: true,
                flash_write_image: false,
                services: false,
            }
        );
        assert_sent(client, &[PROBE]);
    }

    /// The observed reply without a target has only the RTT server.
    #[test]
    fn probe_without_target() {
        let mut client = scripted(None, &[WITHOUT_TARGET]);

        let capabilities = block_on(client.capabilities()).unwrap();

        assert!(!capabilities.read_memory);
        assert!(!capabilities.get_reg);
        assert!(capabilities.rtt_server);
        assert_sent(client, &[PROBE]);
    }

    /// Upstream master and the Espressif fork have `services`, and the probe finds the RTT
    /// server although its name has spaces. The replies are the observed fixtures.
    #[test]
    fn probe_of_newer_variants() {
        for reply in [
            include_str!("fixtures/master/probe.txt"),
            include_str!("fixtures/esp32/probe.txt"),
        ] {
            let mut client = scripted(None, &[&format!("0 {}", reply.trim_end())]);

            let capabilities = block_on(client.capabilities()).unwrap();

            assert!(capabilities.services, "{reply}");
            assert!(capabilities.rtt_server, "{reply}");
            assert!(capabilities.get_reg, "{reply}");
            assert!(!capabilities.rtt_setup, "{reply}");
            assert_sent(client, &[PROBE]);
        }
    }

    /// The second call sends nothing. An explicit probe sends the request again.
    #[test]
    fn probe_is_stored() {
        let mut client = scripted(None, &[WITHOUT_TARGET, WITH_TARGET]);

        let first = block_on(client.capabilities()).unwrap();
        assert_eq!(block_on(client.capabilities()).unwrap(), first);

        let second = block_on(client.probe_capabilities()).unwrap();
        assert!(second.read_memory);
        assert_eq!(block_on(client.capabilities()).unwrap(), second);

        assert_sent(client, &[PROBE, PROBE]);
    }

    /// A reply with the wrong number of elements, or that is not a list, is refused.
    #[test]
    fn malformed_probe_reply() {
        for reply in [
            "0 ",
            "0 1 1 1",
            "0 1 1 1 1 1 1 1 1 1",
            "0 {1",
            "0 1 1 1 1 1 1 1 2",
            "0 read_memory {} {} {} {} {} {} {}",
        ] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.capabilities()),
                    Err(Error::UnexpectedReply { .. })
                ),
                "{reply}"
            );
            assert!(client.capabilities.is_none());
            assert_sent(client, &[PROBE]);
        }
    }

    /// An absent command gives the typed error, and a present command passes.
    #[test]
    fn require_checks_the_field() {
        let mut client = scripted(None, &[WITH_TARGET]);

        assert!(block_on(client.require(|c| c.get_reg, "get_reg")).is_ok());
        assert!(matches!(
            block_on(client.require(|c| c.services, "services")),
            Err(Error::Unsupported {
                command: "services"
            })
        ));
        assert_sent(client, &[PROBE]);
    }

    /// No probed name can change the glob pattern or leave the braces.
    #[test]
    fn probed_names_are_plain() {
        for name in PROBED {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' '),
                "{name}"
            );
        }
    }
}
