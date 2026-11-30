//! The feeds of an instance: the notifications, the log and RTT channel 0.
//!
//! [`Feeds::pump`] reads all three at the same time and sends each item to the UI. A
//! feed that ends or fails is closed, and the UI gets a note.

use std::future;
use std::io;

use async_channel::Sender;
use async_net::TcpStream;
use futures_lite::AsyncReadExt;
use futures_lite::future::or;
use openocd::client::{self, TypedNotification, TypedNotifications};
use openocd::process::LogLines;

use super::state::Message;
use super::worker::send;

/// The number of bytes that one read of RTT takes.
const RTT_CHUNK: usize = 1024;

/// The open feeds of the instance. Each one is `None` when it is closed.
#[derive(Debug, Default)]
pub struct Feeds {
    /// The notification connection.
    pub notifications: Option<TypedNotifications<TcpStream>>,
    /// The log of a session. An attached instance has none.
    pub log: Option<LogLines>,
    /// The connection to the TCP server of RTT channel 0.
    pub rtt: Option<TcpStream>,
}

/// One item from one feed.
#[derive(Debug)]
enum Item {
    /// The next notification, the end of the connection, or its error.
    Notification(Result<Option<TypedNotification>, client::Error>),
    /// The next log line, or the end of the log.
    Log(Option<String>),
    /// The bytes from RTT, zero at the end, or the error of the connection.
    Rtt(io::Result<Vec<u8>>),
}

impl Feeds {
    /// Reads the feeds and sends each item to the UI. Never ends; the caller drops it.
    ///
    /// Each read is cancel-safe, thus no item is lost when the caller drops the future.
    pub async fn pump<T>(&mut self, messages: &Sender<Message>) -> T {
        loop {
            let item = or(
                next_notification(&mut self.notifications),
                or(next_log(&mut self.log), next_rtt(&mut self.rtt)),
            )
            .await;

            self.forward(item, messages);
        }
    }

    /// Sends one item to the UI, and closes its feed at the end or after an error.
    fn forward(&mut self, item: Item, messages: &Sender<Message>) {
        let message = match item {
            Item::Notification(Ok(Some(notification))) => Message::Notification(notification),
            Item::Notification(result) => {
                self.notifications = None;
                let reason = result
                    .err()
                    .map_or_else(|| "closed".to_owned(), |error| error.to_string());
                Message::Note(format!("the notification connection ended: {reason}"))
            }
            Item::Log(Some(line)) => Message::Log(line),
            Item::Log(None) => {
                self.log = None;
                Message::Note("the OpenOCD log ended".to_owned())
            }
            Item::Rtt(Ok(bytes)) if !bytes.is_empty() => Message::Rtt(bytes),
            Item::Rtt(result) => {
                self.rtt = None;
                let reason = result
                    .err()
                    .map_or_else(|| "closed".to_owned(), |error| error.to_string());
                Message::Note(format!("the RTT connection ended: {reason}"))
            }
        };

        send(messages, message);
    }
}

/// Reads the next notification. Pending without a notification connection.
async fn next_notification(notifications: &mut Option<TypedNotifications<TcpStream>>) -> Item {
    match notifications {
        Some(notifications) => Item::Notification(notifications.next().await),
        None => future::pending().await,
    }
}

/// Reads the next log line. Pending without a log.
async fn next_log(log: &mut Option<LogLines>) -> Item {
    match log {
        Some(lines) => Item::Log(lines.next().await.map(|line| line.to_string())),
        None => future::pending().await,
    }
}

/// Reads the next bytes from RTT channel 0. Pending without RTT.
async fn next_rtt(rtt: &mut Option<TcpStream>) -> Item {
    let Some(stream) = rtt else {
        return future::pending().await;
    };

    let mut buffer = vec![0_u8; RTT_CHUNK];
    let read = stream.read(&mut buffer).await.map(|count| {
        buffer.truncate(count);
        buffer
    });

    Item::Rtt(read)
}
