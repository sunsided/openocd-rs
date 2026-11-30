//! RTT output: the data of RTT up-channels as DAP `output` events.
//!
//! The debug adapter tells OpenOCD where to search the control block (`rtt setup`) and
//! starts one RTT server of OpenOCD for each channel (`rtt server start <port>
//! <channel>`). A thread for each channel reads the TCP stream of its server and sends
//! the text to the queue. Another thread sends `rtt start` until OpenOCD has the control
//! block.
//!
//! OpenOCD 0.12.0 searches the control block once for each `rtt start`, and a search that
//! fails does not repeat (from `rtt_start` in `src/rtt/rtt.c`). After a reset the firmware
//! has not yet written the control block. Thus the thread sends `rtt start` again, at
//! most [`START_ATTEMPTS`] times, [`START_INTERVAL`] after the end of each search, and
//! not while the target is halted. A
//! failed search of 32 KiB took 4.6 s with a CMSIS-DAP adapter on a SAMD21 (observed),
//! thus a small search range is better.
//!
//! The end of the debug run stops RTT and the servers (`rtt stop`, `rtt server stop
//! <port>`), also for an attached OpenOCD instance.
//!
//! SWO is not part of this: OpenOCD 0.12.0 gives the TPIU data of `$tpiu_name` without the
//! decode of the ITM packets, and the decode needs the clock of the target. The test
//! board, a Cortex-M0+, has no SWO.

use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream, ToSocketAddrs};
use std::num::NonZeroU16;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use async_io::Timer;
use futures_lite::future;
use openocd::client::Client;
use openocd::tcl::async_net;
use serde_json::json;

use super::DebugAdapter;
use crate::dap::Input;
use crate::dap::config::{Rtt, RttChannel};
use crate::failure::{Failure, Kind};
use crate::instance::limited;

/// The largest number of RTT channels of one debug run.
pub const MAX_CHANNELS: usize = 16;

/// The largest number of `rtt start` commands.
pub const START_ATTEMPTS: u32 = 10;

/// The time between the end of one search and the next `rtt start`.
pub const START_INTERVAL: Duration = Duration::from_secs(1);

/// The size of one read from an RTT server, in bytes.
const CHUNK_BYTES: usize = 1024;

/// What the reader thread of one channel needs.
#[derive(Debug, Clone)]
struct Channel {
    /// The address of the RTT server, as `host:port`.
    address: String,
    /// The channel number, for messages.
    number: u32,
    /// The category of the `output` events.
    category: String,
    /// The time limit of the connection.
    limit: Duration,
}

impl DebugAdapter<'_> {
    /// Sets up RTT in the OpenOCD instance of the debug run and starts the threads.
    ///
    /// RTT is an addition to the debug run: a failure does not fail `launch` or `attach`.
    /// The reason goes to the debug console after the response.
    pub(super) async fn start_rtt(&mut self, rtt: &Rtt) {
        if let Err(failure) = self.setup_rtt(rtt).await {
            let text = format!("RTT: {}\n", failure.message);
            self.defer("output", json!({ "category": "console", "output": text }));
        }
    }

    /// Sets up RTT and starts the threads.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for more than [`MAX_CHANNELS`] channels, without an OpenOCD
    /// instance, when OpenOCD has no RTT, or when a command or a thread fails.
    async fn setup_rtt(&mut self, rtt: &Rtt) -> Result<(), Failure> {
        if rtt.channels.len() > MAX_CHANNELS {
            return Err(Failure::new(
                Kind::Usage,
                format!("rtt has more than {MAX_CHANNELS} channels"),
            ));
        }

        let limit = self.limit();
        let instance = self.instance.as_ref().ok_or_else(|| {
            Failure::new(Kind::Usage, "rtt needs an OpenOCD instance with a Tcl port")
        })?;
        let mut client = instance.client().await?;

        client.rtt_setup(rtt.address, rtt.size, &rtt.id).await?;
        let ports = rtt
            .channels
            .iter()
            .map(server_port)
            .collect::<Result<Vec<_>, _>>()?;

        // The server stops come before `rtt stop`: the end sends the commands in this
        // sequence and stops at the first failure. OpenOCD accepts
        // `rtt server stop` also for a port without a server (observed).
        for port in &ports {
            // The same command text as `Client::rtt_server_stop` sends.
            instance.at_close(format!("rtt server stop {port}"));
        }

        instance.at_close("rtt stop".to_owned());

        for (channel, port) in rtt.channels.iter().zip(ports) {
            client.rtt_server_start(port, channel.channel).await?;

            spawn_reader(
                Channel {
                    address: format!("{}:{port}", instance.host()),
                    number: channel.channel,
                    category: channel.category.clone(),
                    limit,
                },
                self.queue.clone(),
            )?;
        }

        spawn_starter(instance.address().to_owned(), limit, self.queue.clone())
    }
}

/// Returns the port of the RTT server of `channel`: the configured one, or a free port of
/// this computer.
///
/// # Errors
///
/// A [`Failure`] when the operating system gives no free port.
fn server_port(channel: &RttChannel) -> Result<NonZeroU16, Failure> {
    if let Some(port) = channel.port {
        return Ok(port);
    }

    // The port is free when the listener closes. OpenOCD binds it right after; another
    // process can take it in between.
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port();

    NonZeroU16::new(port).ok_or_else(|| Failure::new(Kind::Other, "no free TCP port"))
}

/// Starts the thread that reads the RTT server of `channel`.
///
/// # Errors
///
/// A [`Failure`] when the operating system cannot start the thread.
fn spawn_reader(channel: Channel, queue: Sender<Input>) -> Result<(), Failure> {
    thread::Builder::new()
        .name(format!("rtt-{}", channel.number))
        .spawn(move || read_channel(&channel, &queue))?;

    Ok(())
}

/// Reads the RTT server of `channel` until its end and sends the text to `queue`.
fn read_channel(channel: &Channel, queue: &Sender<Input>) {
    let mut stream = match connect(&channel.address, channel.limit) {
        Ok(stream) => stream,
        Err(source) => {
            let text = format!(
                "RTT channel {}: cannot connect to {}: {source}\n",
                channel.number, channel.address
            );
            drop(queue.send_blocking(console(text)));
            return;
        }
    };

    let mut decoder = Utf8Decoder::default();
    let mut buffer = [0_u8; CHUNK_BYTES];

    while let Ok(count @ 1..) = stream.read(&mut buffer) {
        let text = decoder.decode(buffer.get(..count).unwrap_or_default());

        if !text.is_empty() && send(queue, channel, text).is_err() {
            return;
        }
    }

    let rest = decoder.finish();

    if !rest.is_empty() {
        // The debug adapter can be gone already.
        drop(send(queue, channel, rest));
    }
}

/// Sends `text` of `channel` to `queue`.
///
/// # Errors
///
/// The error of the queue when the debug adapter is gone.
fn send(
    queue: &Sender<Input>,
    channel: &Channel,
    text: String,
) -> Result<(), async_channel::SendError<Input>> {
    queue.send_blocking(Input::Output {
        category: channel.category.clone(),
        text,
    })
}

/// Opens a TCP connection to `address` with the time limit `limit`.
///
/// # Errors
///
/// The I/O error of the connection, or of an address that does not resolve.
fn connect(address: &str, limit: Duration) -> io::Result<TcpStream> {
    let target = address
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::other("the address does not resolve"))?;

    TcpStream::connect_timeout(&target, limit)
}

/// Starts the thread that sends `rtt start` to the Tcl port at `address`.
///
/// # Errors
///
/// A [`Failure`] when the operating system cannot start the thread.
fn spawn_starter(address: String, limit: Duration, queue: Sender<Input>) -> Result<(), Failure> {
    thread::Builder::new()
        .name("rtt-start".to_owned())
        .spawn(move || {
            let text = match future::block_on(search(&address, limit)) {
                Ok(true) => "RTT: OpenOCD found the control block\n".to_owned(),
                Ok(false) => {
                    format!("RTT: OpenOCD found no control block after {START_ATTEMPTS} searches\n")
                }
                Err(failure) => format!("RTT: {}\n", failure.message),
            };

            // The debug adapter can be gone already.
            drop(queue.send_blocking(console(text)));
        })?;

    Ok(())
}

/// Sends `rtt start` until `rtt channellist` succeeds, at most [`START_ATTEMPTS`] times.
/// Returns `true` when OpenOCD has the control block.
///
/// A search after a failed one waits while the target is halted, because a halted
/// firmware does not write the control block: the DAP client can stay at the entry stop
/// for a long time. The wait ends when the connection ends.
///
/// # Errors
///
/// A [`Failure`] when the connection or `rtt start` fails, or a command takes longer
/// than `limit`.
async fn search(address: &str, limit: Duration) -> Result<bool, Failure> {
    let connection = async_net::timeout(limit, async_net::connect(address))
        .await
        .map_err(|source| Failure::connect(address, &source))?;
    let mut client = Client::new(connection);

    for attempt in 0..START_ATTEMPTS {
        if attempt > 0 {
            Timer::after(START_INTERVAL).await;
            wait_while_halted(&mut client, limit).await?;
        }

        limited(Some(limit), async { Ok(client.rtt_start().await?) }).await?;

        if client.rtt_channels().await.is_ok() {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Waits while `[target current] curstate` is `halted`. Another reply, also a failure of
/// the command, ends the wait.
///
/// # Errors
///
/// A [`Failure`] when the command takes longer than `limit`, or the connection fails.
async fn wait_while_halted<S>(client: &mut Client<S>, limit: Duration) -> Result<(), Failure>
where
    S: futures_lite::AsyncRead + futures_lite::AsyncWrite + Unpin,
{
    loop {
        let state = limited(Some(limit), async {
            Ok(client.tcl().execute("[target current] curstate").await)
        })
        .await?;

        match state {
            Ok(state) if state.trim() == "halted" => {
                Timer::after(START_INTERVAL).await;
            }
            Err(openocd::tcl::Error::Io(source)) => return Err(source.into()),
            Ok(_) | Err(_) => return Ok(()),
        }
    }
}

/// Makes the input for a message of the debug adapter in the debug console.
fn console(text: String) -> Input {
    Input::Output {
        category: "console".to_owned(),
        text,
    }
}

/// Decodes a byte stream as UTF-8 across the borders of the reads.
///
/// A character whose bytes arrive in two reads stays whole. A byte that is not UTF-8
/// becomes U+FFFD.
#[derive(Debug, Default)]
pub struct Utf8Decoder {
    /// The bytes of an incomplete character at the end of the last read. At most 3.
    pending: Vec<u8>,
}

impl Utf8Decoder {
    /// Returns the text of `bytes` and the pending bytes before them. Keeps an incomplete
    /// character at the end for the next call.
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);

        let mut text = String::new();
        let mut rest = input.as_slice();

        while let Err(error) = std::str::from_utf8(rest) {
            let (valid, after) = rest.split_at(error.valid_up_to());
            text.push_str(&String::from_utf8_lossy(valid));

            // No error length: the bytes at the end are the start of a character.
            let Some(length) = error.error_len() else {
                self.pending = after.to_vec();
                return text;
            };

            text.push(char::REPLACEMENT_CHARACTER);
            rest = after.get(length..).unwrap_or_default();
        }

        text.push_str(&String::from_utf8_lossy(rest));

        text
    }

    /// Returns the pending bytes at the end of the stream, as U+FFFD.
    pub fn finish(&mut self) -> String {
        let pending = std::mem::take(&mut self.pending);

        String::from_utf8_lossy(&pending).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A character split across two reads stays whole; a wrong byte becomes U+FFFD.
    #[test]
    fn utf8_across_reads() {
        let mut decoder = Utf8Decoder::default();
        let text = "a€b".as_bytes();

        assert_eq!(decoder.decode(&text[..2]), "a");
        assert_eq!(decoder.decode(&text[2..]), "€b");
        assert_eq!(decoder.decode(b"x\xffy"), "x\u{fffd}y");
        assert_eq!(decoder.decode(&text[1..3]), "");
        assert_eq!(decoder.finish(), "\u{fffd}");
        assert_eq!(decoder.finish(), "");
    }

    /// A configured port wins; else the port is a free one.
    #[test]
    fn server_ports() {
        let fixed = RttChannel {
            channel: 0,
            port: NonZeroU16::new(9090),
            category: "stdout".to_owned(),
        };
        let free = RttChannel {
            port: None,
            ..fixed.clone()
        };

        assert_eq!(server_port(&fixed).unwrap().get(), 9090);
        assert!(server_port(&free).unwrap().get() > 0, "port 0");
    }
}
