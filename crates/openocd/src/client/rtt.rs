//! SEGGER RTT: setup, channels and the TCP servers of OpenOCD.
//!
//! OpenOCD 0.12.0 has two groups of RTT commands, and it registers them apart:
//!
//! - `rtt server start` and `rtt server stop` always exist.
//! - `rtt setup`, `rtt start`, `rtt stop` and `rtt channellist` exist only when a target
//!   type with RTT support is configured.
//!
//! Observed on OpenOCD 0.12.0: with a `testee` target, only the first group exists. The
//! formats of the second group are from the source (`src/rtt/tcl.c`), not observed.
//!
//! This module does not open the TCP connection to an RTT server. It starts and stops
//! the server in OpenOCD.

use std::num::NonZeroU16;

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::parse::{field, number};
use super::quote::word;
use super::{Client, Error};
use crate::tcl::{parse_dict, parse_list};

/// One RTT channel, as the target describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RttChannel {
    /// The name of the RTT channel, for example `Terminal`.
    pub name: String,

    /// The size of the channel buffer in bytes.
    pub size: u32,

    /// The flags of the channel. The low bits are the mode of SEGGER RTT.
    pub flags: u32,
}

/// The RTT channels of the current target.
///
/// OpenOCD leaves out a channel whose buffer size is zero and does not give the channel
/// numbers. Thus the position in a list is the channel number only if no channel with
/// the size zero comes before it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct RttChannels {
    /// The channels from the target to the host.
    pub up: Vec<RttChannel>,

    /// The channels from the host to the target.
    pub down: Vec<RttChannel>,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Tells OpenOCD where to look for the RTT control block of the current target.
    ///
    /// Sends `rtt setup <address> <size> <id>`. OpenOCD searches `size` bytes from
    /// `address` for the text `id`, which is `SEGGER RTT` unless the firmware changes it.
    /// The command does not start RTT. From `handle_rtt_setup_command` in `src/rtt/tcl.c`
    /// of OpenOCD 0.12.0, not observed: the reply is empty.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `rtt setup`.
    /// - [`Error::InvalidArgument`] when the ID contains the byte `0x00` or `0x1a`.
    /// - See [`Error`] for the other errors.
    pub async fn rtt_setup(&mut self, address: u64, size: u32, id: &str) -> Result<(), Error> {
        let id = word(id)?;
        self.require_rtt().await?;

        let command = format!("rtt setup {address:#x} {size} {id}");
        self.run(&command).await?;

        Ok(())
    }

    /// Starts RTT: OpenOCD searches the control block and then polls the channels.
    ///
    /// Sends `rtt start`. From `handle_rtt_start_command` in `src/rtt/tcl.c` of OpenOCD
    /// 0.12.0, not observed: the reply is empty on success. Without a setup, the return
    /// code is `-4` and the text is `RTT is not configured`, which gives
    /// [`Error::Command`]. When OpenOCD does not find the control block, the text is
    /// empty and the OpenOCD log has the reason.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the OpenOCD instance has no `rtt setup`. See [`Error`]
    /// for the other errors.
    pub async fn rtt_start(&mut self) -> Result<(), Error> {
        self.require_rtt().await?;
        self.run("rtt start").await?;

        Ok(())
    }

    /// Stops RTT.
    ///
    /// Sends `rtt stop`. From `handle_rtt_stop_command` in `src/rtt/tcl.c` of OpenOCD
    /// 0.12.0, not observed: the reply is empty.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the OpenOCD instance has no `rtt setup`. See [`Error`]
    /// for the other errors.
    pub async fn rtt_stop(&mut self) -> Result<(), Error> {
        self.require_rtt().await?;
        self.run("rtt stop").await?;

        Ok(())
    }

    /// Lists the RTT channels of the current target. RTT must be started.
    ///
    /// Sends `rtt channellist`. The reply is a Tcl list of two lists: the up-channels and
    /// the down-channels. Each channel is a Tcl dict with the keys `name`, `size` and
    /// `flags`:
    ///
    /// ```text
    /// {{name Terminal size 1024 flags 0}} {{name Terminal size 16 flags 0}}
    /// ```
    ///
    /// From `jim_channel_list` in `src/rtt/tcl.c` of OpenOCD 0.12.0, not observed. Before
    /// OpenOCD has the control block, the return code is `-4` and the text is
    /// `rtt: Control block not available`, which gives [`Error::Command`].
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `rtt setup`.
    /// - [`Error::UnexpectedReply`] when the reply does not have this shape.
    /// - See [`Error`] for the other errors.
    pub async fn rtt_channels(&mut self) -> Result<RttChannels, Error> {
        self.require_rtt().await?;

        let command = "rtt channellist";
        let reply = self.run(command).await?;

        parse_channels(&reply).ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Starts a TCP server in OpenOCD that carries the data of one RTT channel.
    ///
    /// Sends `rtt server start <port> <channel>`. The server carries the raw bytes of the
    /// up-channel and the down-channel with the number `channel`. It listens on the
    /// address that the OpenOCD option `bindto` gives.
    ///
    /// Observed on OpenOCD 0.12.0: the reply is empty. OpenOCD does not report the port,
    /// thus the caller selects it. Port `0` would make OpenOCD select a free port and
    /// write it only to its log. The parameter type prevents that.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `rtt server start`.
    /// - [`Error::NoDetail`] when OpenOCD cannot open the port. From the source
    ///   (`handle_rtt_start_command` in `src/server/rtt_server.c`), not observed.
    /// - See [`Error`] for the other errors.
    pub async fn rtt_server_start(&mut self, port: NonZeroU16, channel: u32) -> Result<(), Error> {
        self.require_rtt_server().await?;

        let command = format!("rtt server start {port} {channel}");
        self.run(&command).await?;

        Ok(())
    }

    /// Stops the RTT server on `port`.
    ///
    /// Sends `rtt server stop <port>`. Observed on OpenOCD 0.12.0: the reply is empty,
    /// also when no server uses the port.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the OpenOCD instance has no `rtt server start`. See
    /// [`Error`] for the other errors.
    pub async fn rtt_server_stop(&mut self, port: NonZeroU16) -> Result<(), Error> {
        self.require_rtt_server().await?;

        let command = format!("rtt server stop {port}");
        self.run(&command).await?;

        Ok(())
    }

    /// Makes sure that the RTT commands of a target exist.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when they are absent, and the errors of
    /// [`Client::capabilities`].
    async fn require_rtt(&mut self) -> Result<(), Error> {
        self.require(|capabilities| capabilities.rtt_setup, "rtt setup")
            .await
    }

    /// Makes sure that the RTT server commands exist.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when they are absent, and the errors of
    /// [`Client::capabilities`].
    async fn require_rtt_server(&mut self) -> Result<(), Error> {
        self.require(|capabilities| capabilities.rtt_server, "rtt server start")
            .await
    }
}

/// Reads the reply of `rtt channellist`: a list of the up-list and the down-list.
fn parse_channels(reply: &str) -> Option<RttChannels> {
    let directions = parse_list(reply).ok()?;
    let [up, down] = directions.as_slice() else {
        return None;
    };

    Some(RttChannels {
        up: parse_channel_list(up)?,
        down: parse_channel_list(down)?,
    })
}

/// Reads the channels of one direction: a list of dicts.
fn parse_channel_list(text: &str) -> Option<Vec<RttChannel>> {
    parse_list(text)
        .ok()?
        .iter()
        .map(|entry| parse_channel(entry))
        .collect()
}

/// Reads one channel: a dict with the keys `name`, `size` and `flags`.
fn parse_channel(entry: &str) -> Option<RttChannel> {
    let pairs = parse_dict(entry).ok()?;
    let value = |key| {
        field(&pairs, key)
            .and_then(number)
            .and_then(|value| u32::try_from(value).ok())
    };

    Some(RttChannel {
        name: field(&pairs, "name")?.to_owned(),
        size: value("size")?,
        flags: value("flags")?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{PROBE, all, assert_sent, block_on, none, scripted};
    use super::*;

    /// A port for the tests.
    const PORT: NonZeroU16 = NonZeroU16::new(9090).unwrap();

    /// The setup, start and stop commands, with the ID as a quoted word.
    #[test]
    fn setup_start_stop() {
        let mut client = scripted(all(), &["0 ", "0 ", "0 ", "0 "]);

        block_on(client.rtt_setup(0x2000_0000, 4096, "SEGGER RTT")).unwrap();
        block_on(client.rtt_setup(0, 16, "x\"; shutdown; \"")).unwrap();
        block_on(client.rtt_start()).unwrap();
        block_on(client.rtt_stop()).unwrap();

        assert_sent(
            client,
            &[
                "rtt setup 0x20000000 4096 \"SEGGER RTT\"",
                r#"rtt setup 0x0 16 "x\"; shutdown; \"""#,
                "rtt start",
                "rtt stop",
            ],
        );
    }

    /// A channel list as `jim_channel_list` builds it, with a name that has a space.
    #[test]
    fn channel_list() {
        let reply = "0 {{name Terminal size 1024 flags 0} {name {Log data} size 512 flags 2}} \
                     {{name Terminal size 16 flags 0}}";
        let mut client = scripted(all(), &[reply, "0 {} {}"]);

        let channels = block_on(client.rtt_channels()).unwrap();

        assert_eq!(
            channels.up,
            [
                RttChannel {
                    name: "Terminal".to_owned(),
                    size: 1024,
                    flags: 0,
                },
                RttChannel {
                    name: "Log data".to_owned(),
                    size: 512,
                    flags: 2,
                },
            ]
        );
        assert_eq!(channels.down.len(), 1);
        assert_eq!(channels.down[0].size, 16);

        assert_eq!(
            block_on(client.rtt_channels()).unwrap(),
            RttChannels::default()
        );
        assert_sent(client, &["rtt channellist", "rtt channellist"]);
    }

    /// Replies in another shape are refused.
    #[test]
    fn channel_list_refuses_malformed_replies() {
        for reply in [
            "0 ",
            "0 {}",
            "0 {} {} {}",
            "0 {{name a size 1}} {}",
            "0 {{name a size x flags 0}} {}",
            "0 {{name a size 1 flags 4294967296}} {}",
            "0 {{name a size}} {}",
            "0 {{name} {}",
        ] {
            let mut client = scripted(all(), &[reply]);

            assert!(
                matches!(
                    block_on(client.rtt_channels()),
                    Err(Error::UnexpectedReply { command, .. }) if command == "rtt channellist"
                ),
                "{reply}"
            );
            assert_sent(client, &["rtt channellist"]);
        }
    }

    /// The failure texts of the source stay as they are.
    #[test]
    fn rtt_failures_keep_the_text() {
        let mut client = scripted(
            all(),
            &[
                "-4 RTT is not configured\n",
                "-4 rtt: Control block not available",
            ],
        );

        assert!(matches!(
            block_on(client.rtt_start()),
            Err(Error::Command { code: -4, message }) if message.starts_with("RTT is not configured")
        ));
        assert!(matches!(
            block_on(client.rtt_channels()),
            Err(Error::Command { code: -4, .. })
        ));
        assert_sent(client, &["rtt start", "rtt channellist"]);
    }

    /// The server commands carry the port and the channel number. Observed replies.
    #[test]
    fn server_start_and_stop() {
        let mut client = scripted(all(), &["0 ", "0 "]);

        block_on(client.rtt_server_start(PORT, 0)).unwrap();
        block_on(client.rtt_server_stop(PORT)).unwrap();

        assert_sent(client, &["rtt server start 9090 0", "rtt server stop 9090"]);
    }

    /// Without the commands, each method gives the typed error and sends nothing.
    #[test]
    fn unsupported_setups() {
        let mut client = scripted(none(), &[]);

        assert!(matches!(
            block_on(client.rtt_setup(0, 16, "SEGGER RTT")),
            Err(Error::Unsupported {
                command: "rtt setup"
            })
        ));
        assert!(matches!(
            block_on(client.rtt_start()),
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            block_on(client.rtt_stop()),
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            block_on(client.rtt_channels()),
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            block_on(client.rtt_server_start(PORT, 0)),
            Err(Error::Unsupported {
                command: "rtt server start"
            })
        ));
        assert!(matches!(
            block_on(client.rtt_server_stop(PORT)),
            Err(Error::Unsupported { .. })
        ));
        assert_sent(client, &[]);
    }

    /// The instance that was observed has the server but not the target commands.
    #[test]
    fn observed_instance_has_only_the_server() {
        let mut client = scripted(
            None,
            &[
                "0 read_memory write_memory get_reg set_reg {} {{rtt server start}} {} {}",
                "0 ",
            ],
        );

        assert!(matches!(
            block_on(client.rtt_start()),
            Err(Error::Unsupported { .. })
        ));
        block_on(client.rtt_server_start(PORT, 1)).unwrap();
        assert_sent(client, &[PROBE, "rtt server start 9090 1"]);
    }
}
