//! The RTT commands: setup, start, stop, channels, the TCP servers of OpenOCD and `stream`.
//!
//! OpenOCD reads the RTT channels of a target and offers each channel on a TCP port of its
//! own. `rtt stream` starts such a server, reads the port and stops the server at the end.
//! It reads the direction from the target to the host only.

use std::io::{self, Write};
use std::num::NonZeroU16;

use clap::{Args, Subcommand};
use futures_lite::AsyncReadExt;
use openocd::client::{RttChannel, RttChannels};
use serde::Serialize;

use crate::cli::{number, number_u32};
use crate::failure::{Failure, Kind};
use crate::instance::Instance;
use crate::output::{Done, Output, Render, hex, table};

/// The number of bytes that `rtt stream` reads in one step.
const CHUNK_BYTES: usize = 4096;

/// The commands of `rtt`.
#[derive(Debug, Subcommand)]
pub enum RttCommand {
    /// Tell OpenOCD where to look for the RTT control block of the target
    Setup(SetupArgs),

    /// Start RTT: OpenOCD searches the control block and then polls the channels
    Start,

    /// Stop RTT
    Stop,

    /// List the RTT channels of the target. RTT must be started
    Channels,

    /// Start or stop a TCP server of OpenOCD that carries one RTT channel
    #[command(subcommand)]
    Server(ServerCommand),

    /// Print the data of one RTT channel until interrupted
    ///
    /// The command starts a TCP server of OpenOCD for the channel, prints the bytes that
    /// the target sends and stops the server at the end. RTT must be set up and started.
    /// With --json, each block of bytes is one JSON line with hexadecimal text.
    Stream(StreamArgs),
}

/// The arguments of `rtt setup`.
#[derive(Debug, Args)]
pub struct SetupArgs {
    /// The address at which the search for the control block starts
    ///
    /// Decimal, or hexadecimal with the prefix 0x. The start of the RAM is a usual value.
    #[arg(value_name = "ADDRESS", value_parser = number)]
    pub address: u64,

    /// The number of bytes to search
    ///
    /// Decimal, or hexadecimal with the prefix 0x.
    #[arg(value_name = "SIZE", value_parser = number_u32)]
    pub size: u32,

    /// The text that marks the control block in the firmware
    #[arg(long, value_name = "ID", default_value = "SEGGER RTT")]
    pub id: String,
}

/// The commands of `rtt server`.
#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// Start a TCP server of OpenOCD for one RTT channel
    Start(ServerArgs),

    /// Stop the TCP server of OpenOCD on a port
    Stop(PortArgs),
}

/// The arguments of `rtt server start`.
#[derive(Debug, Args)]
pub struct ServerArgs {
    /// The TCP port on which OpenOCD listens. OpenOCD does not select a port by itself
    #[arg(value_name = "PORT")]
    pub port: NonZeroU16,

    /// The number of the RTT channel
    #[arg(value_name = "CHANNEL", default_value_t = 0)]
    pub channel: u32,
}

/// The arguments of `rtt server stop`.
#[derive(Debug, Args)]
pub struct PortArgs {
    /// The TCP port of the server
    #[arg(value_name = "PORT")]
    pub port: NonZeroU16,
}

/// The arguments of `rtt stream`.
#[derive(Debug, Args)]
pub struct StreamArgs {
    /// A free TCP port on the computer of OpenOCD, for the server of the channel
    #[arg(value_name = "PORT")]
    pub port: NonZeroU16,

    /// The number of the RTT channel
    #[arg(long, value_name = "CHANNEL", default_value_t = 0)]
    pub channel: u32,
}

/// One RTT channel in the output of `rtt channels`.
#[derive(Debug, Serialize)]
struct ChannelRow {
    /// The name of the channel.
    name: String,
    /// The size of the channel buffer in bytes.
    size: u32,
    /// The flags of the channel.
    flags: u32,
}

impl From<RttChannel> for ChannelRow {
    fn from(channel: RttChannel) -> Self {
        Self {
            name: channel.name,
            size: channel.size,
            flags: channel.flags,
        }
    }
}

/// The result of `rtt channels`.
#[derive(Debug, Serialize)]
struct ChannelList {
    /// The channels from the target to the host.
    up: Vec<ChannelRow>,
    /// The channels from the host to the target.
    down: Vec<ChannelRow>,
}

impl From<RttChannels> for ChannelList {
    fn from(channels: RttChannels) -> Self {
        Self {
            up: channels.up.into_iter().map(ChannelRow::from).collect(),
            down: channels.down.into_iter().map(ChannelRow::from).collect(),
        }
    }
}

impl Render for ChannelList {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        let directions = [("up", &self.up), ("down", &self.down)];
        let rows: Vec<Vec<String>> = directions
            .iter()
            .flat_map(|(direction, channels)| {
                channels.iter().map(|channel| {
                    vec![
                        (*direction).to_owned(),
                        channel.name.clone(),
                        channel.size.to_string(),
                        channel.flags.to_string(),
                    ]
                })
            })
            .collect();

        if rows.is_empty() {
            return writeln!(out, "no RTT channels");
        }

        table(out, &["DIRECTION", "NAME", "SIZE", "FLAGS"], &rows)
    }
}

/// One block of bytes from an RTT channel.
#[derive(Debug, Serialize)]
struct Chunk<'a> {
    /// The bytes, for the text form.
    #[serde(skip)]
    raw: &'a [u8],
    /// The bytes as hexadecimal text, two digits for each byte.
    data: String,
}

impl Render for Chunk<'_> {
    /// Writes the bytes as they are, without a line end.
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(self.raw)
    }
}

/// Runs one command of `rtt`.
///
/// # Errors
///
/// The unsupported [`Failure`] when OpenOCD does not have the RTT commands, and the
/// failure of the connection or of a command.
pub async fn run(
    instance: &Instance,
    output: &Output,
    command: &RttCommand,
) -> Result<(), Failure> {
    if let RttCommand::Stream(arguments) = command {
        return stream(instance, output, arguments).await;
    }

    let mut client = instance.client().await?;

    let action = match command {
        RttCommand::Setup(arguments) => {
            client
                .rtt_setup(arguments.address, arguments.size, &arguments.id)
                .await?;
            "rtt setup"
        }
        RttCommand::Start => {
            client.rtt_start().await?;
            "rtt start"
        }
        RttCommand::Stop => {
            client.rtt_stop().await?;
            "rtt stop"
        }
        RttCommand::Server(ServerCommand::Start(arguments)) => {
            client
                .rtt_server_start(arguments.port, arguments.channel)
                .await?;
            "rtt server start"
        }
        RttCommand::Server(ServerCommand::Stop(arguments)) => {
            client.rtt_server_stop(arguments.port).await?;
            "rtt server stop"
        }
        RttCommand::Channels | RttCommand::Stream(_) => {
            let channels = client.rtt_channels().await?;
            return output.emit(&ChannelList::from(channels));
        }
    };

    output.emit(&Done { action })
}

/// Starts a server of OpenOCD for one RTT channel and prints the bytes from its port.
///
/// The command ends when OpenOCD closes the port. A signal ends it from the outside. The
/// instance stops the server when it closes, also after a signal.
///
/// # Errors
///
/// The unsupported [`Failure`] when OpenOCD has no RTT server, a connect failure when the
/// port of the server does not accept the connection or the connection breaks, and the
/// failure of the command or of the standard output.
async fn stream(
    instance: &Instance,
    output: &Output,
    arguments: &StreamArgs,
) -> Result<(), Failure> {
    let mut client = instance.client().await?;
    // The stop is registered before the start, so that a signal during the start cannot
    // leave a server behind. When the start fails, the stop fails too, and the failure of
    // the start is the one that the command reports.
    // The same command text as `Client::rtt_server_stop` sends.
    instance.at_close(format!("rtt server stop {}", arguments.port));
    client
        .rtt_server_start(arguments.port, arguments.channel)
        .await?;

    let mut data = instance.data_stream(arguments.port).await?;
    let mut buffer = [0_u8; CHUNK_BYTES];

    loop {
        let read = data.read(&mut buffer).await.map_err(|source| {
            Failure::new(
                Kind::Connect,
                format!("the RTT connection failed: {source}"),
            )
        })?;

        match buffer.get(..read) {
            Some(raw) if !raw.is_empty() => output.emit(&Chunk {
                raw,
                data: hex(raw),
            })?,
            _ => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders a value as text.
    fn text(value: &impl Render) -> String {
        let mut out = Vec::new();
        value.render(&mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    /// The channels of both directions are in one table.
    #[test]
    fn channels_are_a_table() {
        let row = |name: &str, size| ChannelRow {
            name: name.to_owned(),
            size,
            flags: 2,
        };
        let list = ChannelList {
            up: vec![row("Terminal", 1024)],
            down: vec![row("Terminal", 16)],
        };
        let none = ChannelList {
            up: vec![],
            down: vec![],
        };

        assert_eq!(
            text(&list),
            "DIRECTION  NAME      SIZE  FLAGS\n\
             up         Terminal  1024  2\n\
             down       Terminal  16    2\n"
        );
        assert_eq!(text(&none), "no RTT channels\n");
    }

    /// A block of bytes is raw in the text form and hexadecimal in JSON.
    #[test]
    fn chunk_has_two_forms() {
        let raw = b"hi\n";
        let chunk = Chunk {
            raw,
            data: hex(raw),
        };

        assert_eq!(text(&chunk), "hi\n");
        assert_eq!(
            serde_json::to_string(&chunk).unwrap(),
            r#"{"data":"68690a"}"#
        );
    }
}
