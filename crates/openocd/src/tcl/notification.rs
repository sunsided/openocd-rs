//! Notification connection to OpenOCD.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::Error;
use super::frame::{DEFAULT_MAX_FRAME, FrameReader, write_frame};

/// An asynchronous message from OpenOCD.
///
/// The names are the text that OpenOCD sends. This type does not interpret them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notification {
    /// A target event occurred. The value is the event name, for example `gdb-halt`.
    TargetEvent(String),

    /// The target state changed. The value is the new state, for example `halted`.
    TargetState(String),

    /// The target was reset. The value is the reset mode, for example `run`.
    TargetReset(String),

    /// Trace data from the target, decoded from the hexadecimal text.
    Trace(Vec<u8>),

    /// A message that this version of the crate does not know. The value is the raw text.
    Unknown(String),
}

/// A connection that receives notifications from OpenOCD.
///
/// OpenOCD has a notification switch for each connection, and the switch has no effect on
/// other connections. Thus this type uses its
/// own connection and sends no commands after the subscription.
#[derive(Debug)]
pub struct Notifications<S> {
    /// The connection to the Tcl port of OpenOCD.
    stream: S,
    /// Splits the received bytes into notifications.
    reader: FrameReader,
}

impl<S> Notifications<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Enables target event, state and reset notifications on `stream`.
    ///
    /// # Errors
    ///
    /// - [`Error::Protocol`] when OpenOCD refuses the subscription. The value is its reply.
    /// - [`Error::Io`], [`Error::Disconnected`] or [`Error::InvalidUtf8`] when the
    ///   connection fails.
    /// - [`Error::FrameTooLarge`] when the reply is longer than [`DEFAULT_MAX_FRAME`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use futures_lite::io::{AsyncRead, AsyncWrite};
    /// use openocd::tcl::{Notification, Notifications};
    ///
    /// # async fn example<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> Result<(), openocd::tcl::Error> {
    /// // `stream` is a second connection to the Tcl port, not the command connection.
    /// let mut notifications = Notifications::subscribe(stream).await?;
    ///
    /// while let Some(notification) = notifications.next().await? {
    ///     if let Notification::TargetState(state) = notification {
    ///         println!("target state: {state}");
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn subscribe(stream: S) -> Result<Self, Error> {
        Self::enable(stream, "tcl_notifications on").await
    }

    /// Enables target notifications and trace data notifications on `stream`.
    ///
    /// # Errors
    ///
    /// The same errors as [`Notifications::subscribe`].
    pub async fn subscribe_trace(stream: S) -> Result<Self, Error> {
        // One frame gives one reply. A notification cannot arrive between two replies.
        Self::enable(stream, "tcl_notifications on; tcl_trace on").await
    }

    /// Waits for the next notification.
    ///
    /// Returns `None` when OpenOCD closes the connection.
    ///
    /// This method is cancel-safe. If the caller drops the future, a subsequent call
    /// continues with the same notification and loses no bytes.
    ///
    /// # Errors
    ///
    /// - [`Error::Disconnected`] when the stream ends in the middle of a notification.
    /// - [`Error::FrameTooLarge`] when a notification is longer than [`DEFAULT_MAX_FRAME`].
    /// - [`Error::InvalidUtf8`] when a notification is not valid UTF-8.
    /// - [`Error::Io`] when the stream fails.
    pub async fn next(&mut self) -> Result<Option<Notification>, Error> {
        let Some(frame) = self.reader.read_frame(&mut self.stream).await? else {
            return Ok(None);
        };

        let text = String::from_utf8(frame).map_err(Error::InvalidUtf8)?;

        Ok(Some(parse(&text)))
    }

    /// Sends `command` and makes sure that OpenOCD accepts it with an empty reply.
    ///
    /// # Errors
    ///
    /// See [`Notifications::subscribe`].
    async fn enable(mut stream: S, command: &str) -> Result<Self, Error> {
        let mut reader = FrameReader::new(DEFAULT_MAX_FRAME);

        write_frame(&mut stream, command.as_bytes()).await?;
        let reply = reader
            .read_frame(&mut stream)
            .await?
            .ok_or(Error::Disconnected)?;

        if !reply.is_empty() {
            let reply = String::from_utf8(reply).map_err(Error::InvalidUtf8)?;
            return Err(Error::Protocol(reply));
        }

        Ok(Self { stream, reader })
    }
}

/// Converts the text of one notification frame.
///
/// OpenOCD sends `type <type> <key> <value>` and a line end.
fn parse(text: &str) -> Notification {
    let tokens: Vec<&str> = text.split_whitespace().collect();

    match tokens.as_slice() {
        ["type", "target_event", "event", name] => Notification::TargetEvent((*name).to_owned()),
        ["type", "target_state", "state", name] => Notification::TargetState((*name).to_owned()),
        ["type", "target_reset", "mode", mode] => Notification::TargetReset((*mode).to_owned()),
        ["type", "target_trace", "data"] => Notification::Trace(Vec::new()),
        ["type", "target_trace", "data", hex] => decode_hex(hex).map_or_else(
            || Notification::Unknown(text.to_owned()),
            Notification::Trace,
        ),
        _ => Notification::Unknown(text.to_owned()),
    }
}

/// Decodes hexadecimal text of either letter case. Returns `None` for invalid text.
fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;

    if digits.len() % 2 != 0 {
        return None;
    }

    digits
        .chunks_exact(2)
        .map(|pair| match pair {
            [high, low] => high
                .checked_mul(16)
                .and_then(|value| value.checked_add(*low))
                .and_then(|value| u8::try_from(value).ok()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    use futures_lite::future::{block_on, poll_once};

    use super::*;
    use crate::tcl::script::ScriptedStream;

    /// Subscribes on a stream that accepts the subscription and then returns `data`.
    fn subscribed(data: &[&[u8]]) -> Notifications<ScriptedStream> {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"\x1a");
        for chunk in data {
            stream.push_data(chunk);
        }

        block_on(Notifications::subscribe(stream)).unwrap()
    }

    /// Each documented notification converts to its variant.
    #[test]
    fn parse_known_notifications() {
        assert_eq!(
            parse("type target_event event gdb-halt\r\n"),
            Notification::TargetEvent("gdb-halt".to_owned())
        );
        assert_eq!(
            parse("type target_state state halted\r\n"),
            Notification::TargetState("halted".to_owned())
        );
        assert_eq!(
            parse("type target_reset mode run\r\n"),
            Notification::TargetReset("run".to_owned())
        );
        assert_eq!(
            parse("type target_trace data 00fFa1\r\n"),
            Notification::Trace(vec![0x00, 0xff, 0xa1])
        );
        assert_eq!(
            parse("type target_trace data \r\n"),
            Notification::Trace(Vec::new())
        );
    }

    /// Other text and invalid trace data are kept as raw text.
    #[test]
    fn parse_unknown_notifications() {
        for text in [
            "type new_kind key value\r\n",
            "type target_trace data abc\r\n",
            "type target_trace data zz\r\n",
            "",
        ] {
            assert_eq!(parse(text), Notification::Unknown(text.to_owned()));
        }
    }

    /// The subscription sends one frame, also when trace data is enabled.
    #[test]
    fn subscription_is_one_frame() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"\x1a");

        let notifications = block_on(Notifications::subscribe_trace(stream)).unwrap();

        assert_eq!(
            notifications.stream.written,
            b"tcl_notifications on; tcl_trace on\x1a"
        );
    }

    /// A reply with text means that OpenOCD refused the subscription.
    #[test]
    fn refused_subscription() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"invalid command name \"tcl_notifications\"\x1a");

        assert!(matches!(
            block_on(Notifications::subscribe(stream)),
            Err(Error::Protocol(reply)) if reply.starts_with("invalid command")
        ));
    }

    /// Notifications arrive in order and the stream end gives `None`.
    #[test]
    fn next_returns_notifications_in_order() {
        let mut notifications = subscribed(&[
            b"type target_state state halted\r\n\x1atype target_reset mode halt\r\n\x1a",
        ]);

        assert_eq!(
            block_on(notifications.next()).unwrap(),
            Some(Notification::TargetState("halted".to_owned()))
        );
        assert_eq!(
            block_on(notifications.next()).unwrap(),
            Some(Notification::TargetReset("halt".to_owned()))
        );
        assert_eq!(block_on(notifications.next()).unwrap(), None);
    }

    /// A dropped call in the middle of a frame loses no bytes.
    #[test]
    fn next_is_cancel_safe() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"\x1a");
        stream.push_data(b"type target_st");
        stream.push_pending();
        stream.push_data(b"ate state running\r\n\x1a");
        let mut notifications = block_on(Notifications::subscribe(stream)).unwrap();

        assert!(block_on(poll_once(notifications.next())).is_none());

        assert_eq!(
            block_on(notifications.next()).unwrap(),
            Some(Notification::TargetState("running".to_owned()))
        );
    }
}
