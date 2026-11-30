//! Command connection to OpenOCD.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::Error;
use super::frame::{DEFAULT_MAX_FRAME, FrameReader, MAX_REQUEST, TERMINATOR, write_frame};
use super::wrap::{unwrap_reply, wrap};

/// A Tcl-RPC command connection.
///
/// The client sends one command at a time and reads one reply. Do not enable
/// notifications on this connection. Use [`Notifications`](super::Notifications) with a
/// second connection.
///
/// # Dropped requests
///
/// The caller can drop a request, for example with a timeout. If the request was fully
/// written, its reply becomes an orphan reply: the client discards it before it reads the
/// reply of the subsequent request. OpenOCD still runs the dropped command, and the
/// subsequent request waits until that command is complete.
///
/// # Poisoning
///
/// The client becomes poisoned when the position in the stream is unknown: a request
/// that is dropped during the write, an I/O error, the end of the stream, or a reply
/// above the frame limit. A poisoned client refuses all requests with [`Error::Poisoned`].
///
/// # Examples
///
/// ```
/// # use futures_lite::io::Cursor;
/// # futures_lite::future::block_on(async {
/// use openocd::tcl::TclClient;
///
/// // A real program supplies a TCP stream that is connected to the Tcl port.
/// let stream = Cursor::new(b"Open On-Chip Debugger 0.12.0\x1a".to_vec());
/// # // A cursor writes at its position, so use it only for the reply here.
/// # let stream = futures_lite::io::BufReader::new(stream);
/// # let stream = Duplex(stream);
/// let mut client = TclClient::new(stream);
///
/// let version = client.execute_raw("version").await?;
/// assert_eq!(version, "Open On-Chip Debugger 0.12.0");
/// # Ok::<(), openocd::tcl::Error>(())
/// # }).unwrap();
/// # use std::{io, pin::Pin, task::{Context, Poll}};
/// # use futures_lite::io::{AsyncRead, AsyncWrite, BufReader};
/// # struct Duplex(BufReader<Cursor<Vec<u8>>>);
/// # impl AsyncRead for Duplex {
/// #     fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<io::Result<usize>> {
/// #         Pin::new(&mut self.0).poll_read(cx, buf)
/// #     }
/// # }
/// # impl AsyncWrite for Duplex {
/// #     fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> { Poll::Ready(Ok(buf.len())) }
/// #     fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> { Poll::Ready(Ok(())) }
/// #     fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> { Poll::Ready(Ok(())) }
/// # }
/// ```
#[derive(Debug)]
pub struct TclClient<S> {
    /// The connection to the Tcl port of OpenOCD.
    stream: S,
    /// Splits the received bytes into replies.
    reader: FrameReader,
    /// `true` while a write is in progress and after a failure that loses the position.
    poisoned: bool,
    /// Number of requests that are fully written and whose reply is not yet read.
    ///
    /// OpenOCD replies in request order. Thus the client can discard the replies of
    /// requests that the caller dropped, and then read the reply of the current request.
    owed: usize,
}

impl<S> TclClient<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Makes a client with the default reply limit [`DEFAULT_MAX_FRAME`].
    ///
    /// The stream must be connected to the Tcl port of OpenOCD.
    ///
    /// # Examples
    ///
    /// ```
    /// # use futures_lite::io::{AsyncRead, AsyncWrite};
    /// use openocd::tcl::TclClient;
    ///
    /// # async fn example<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> Result<(), openocd::tcl::Error> {
    /// // `stream` is a connection to the Tcl port of OpenOCD.
    /// let mut client = TclClient::new(stream);
    /// let version = client.execute("version").await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn new(stream: S) -> Self {
        Self::with_max_frame(stream, DEFAULT_MAX_FRAME)
    }

    /// Makes a client that refuses replies longer than `max_frame` bytes.
    #[must_use]
    pub fn with_max_frame(stream: S, max_frame: usize) -> Self {
        Self {
            stream,
            reader: FrameReader::new(max_frame),
            poisoned: false,
            owed: 0,
        }
    }

    /// Runs a Tcl command and returns its result text.
    ///
    /// The client runs the command with Tcl `catch`, thus a failed command is an error.
    /// The command can be a script of more than one command, for example `halt; reg pc`.
    /// The result text is then the result of the last command, and the first failure
    /// stops the script.
    /// The command leaves the global variables `::openocd_rs_rc` and `::openocd_rs_out`
    /// in the interpreter, and sets `::errorCode` to `NONE` before it runs. See the
    /// [wire format](super#wire-format-of-execute).
    ///
    /// The command `shutdown` stops OpenOCD, but reports the return code `-600`. Thus this
    /// method returns [`Error::Command`] for it. Use [`TclClient::execute_raw`] to shut
    /// down: it returns an empty reply. OpenOCD closes the connection in both cases.
    ///
    /// # Errors
    ///
    /// - [`Error::Command`] when OpenOCD reports a failure. The client stays usable.
    /// - [`Error::InvalidCommand`] or [`Error::RequestTooLarge`] when the client refuses
    ///   the command. Nothing is sent and the client stays usable.
    /// - [`Error::InvalidUtf8`] or [`Error::Protocol`] when the reply is not usable. The
    ///   client stays usable.
    /// - [`Error::Io`], [`Error::Disconnected`] or [`Error::FrameTooLarge`] when the
    ///   connection fails. The client becomes poisoned.
    /// - [`Error::Poisoned`] when the client is poisoned.
    ///
    /// # Examples
    ///
    /// ```
    /// # use futures_lite::io::{AsyncRead, AsyncWrite};
    /// use openocd::tcl::{Error, TclClient};
    ///
    /// # async fn example<S: AsyncRead + AsyncWrite + Unpin>(client: &mut TclClient<S>) -> Result<(), Error> {
    /// match client.execute("halt; reg pc").await {
    ///     Ok(pc) => println!("{pc}"),
    ///     // The client stays usable after a command error.
    ///     Err(Error::Command { message, .. }) => eprintln!("OpenOCD: {message}"),
    ///     Err(other) => return Err(other),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn execute(&mut self, command: &str) -> Result<String, Error> {
        validate(command)?;
        let reply = self.execute_raw(&wrap(command)).await?;

        unwrap_reply(reply)
    }

    /// Sends a Tcl command without changes and returns the reply text.
    ///
    /// A failed command is not an error here: the reply is then the error text.
    ///
    /// # Errors
    ///
    /// The same errors as [`TclClient::execute`], but never [`Error::Command`] or
    /// [`Error::Protocol`].
    pub async fn execute_raw(&mut self, command: &str) -> Result<String, Error> {
        validate(command)?;
        let reply = self.exchange(command.as_bytes()).await?;

        String::from_utf8(reply).map_err(Error::InvalidUtf8)
    }

    /// Reports if the client refuses all requests.
    #[must_use]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Returns the stream. Bytes that the client received but did not return are lost.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.stream
    }

    /// Sends one request frame and reads its reply frame.
    ///
    /// The poison flag is set before the first write and cleared after the complete
    /// write. Thus a call that is dropped or fails during the write leaves the client
    /// poisoned: OpenOCD has then a part of a request. After the write, the client first
    /// discards the replies of earlier requests that the caller dropped.
    ///
    /// # Errors
    ///
    /// [`Error::Poisoned`], [`Error::RequestTooLarge`], [`Error::Io`],
    /// [`Error::Disconnected`], [`Error::FrameTooLarge`].
    async fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }

        let len = request.len().saturating_add(1);
        if len >= MAX_REQUEST {
            return Err(Error::RequestTooLarge { len });
        }

        self.poisoned = true;
        write_frame(&mut self.stream, request).await?;
        self.owed = self.owed.saturating_add(1);
        self.poisoned = false;

        while self.owed > 1 {
            self.read_owed_reply().await?;
        }

        self.read_owed_reply().await
    }

    /// Reads the oldest reply that OpenOCD owes and returns it.
    ///
    /// A dropped call loses no bytes, and the count of owed replies stays correct. A
    /// failure poisons the client, because the position in the stream is then unknown.
    ///
    /// # Errors
    ///
    /// [`Error::Io`], [`Error::Disconnected`], [`Error::FrameTooLarge`].
    async fn read_owed_reply(&mut self) -> Result<Vec<u8>, Error> {
        let reply = match self.reader.read_frame(&mut self.stream).await {
            Ok(Some(reply)) => reply,
            Ok(None) => {
                self.poisoned = true;
                return Err(Error::Disconnected);
            }
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };

        self.owed = self.owed.saturating_sub(1);

        Ok(reply)
    }
}

/// Makes sure that OpenOCD reads `command` as one complete command.
///
/// # Errors
///
/// [`Error::InvalidCommand`] when the command contains the byte `0x1a` or `0x00`.
fn validate(command: &str) -> Result<(), Error> {
    if command.bytes().any(|byte| byte == TERMINATOR || byte == 0) {
        return Err(Error::InvalidCommand);
    }

    Ok(())
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    use futures_lite::future::{block_on, poll_once};

    use super::*;
    use crate::tcl::script::ScriptedStream;

    /// Makes a client whose stream returns `replies` in one read each.
    fn client_with(replies: &[&[u8]]) -> TclClient<ScriptedStream> {
        let mut stream = ScriptedStream::default();
        for reply in replies {
            stream.push_data(reply);
        }

        TclClient::new(stream)
    }

    /// The raw command is sent unchanged and the reply is returned.
    #[test]
    fn execute_raw_round_trip() {
        let mut client = client_with(&[b"0.12.0\x1a", b"\x1a"]);

        assert_eq!(block_on(client.execute_raw("version")).unwrap(), "0.12.0");
        assert_eq!(block_on(client.execute_raw("target names")).unwrap(), "");
        assert_eq!(client.into_inner().written, b"version\x1atarget names\x1a");
    }

    /// A wrapped command returns the text on success and an error on failure.
    #[test]
    fn execute_reports_command_errors() {
        let mut client = client_with(&[b"1 NONE boom\x1a", b"0 fine\x1a"]);

        assert!(matches!(
            block_on(client.execute("error boom")),
            Err(Error::Command { code: 1, error_code, message }) if error_code == "NONE" && message == "boom"
        ));
        assert_eq!(block_on(client.execute("version")).unwrap(), "fine");
    }

    /// `execute` writes the wrapped command one time, and the terminator.
    #[test]
    fn execute_wraps_one_time() {
        let mut client = client_with(&[b"0 ok\x1a"]);

        assert_eq!(block_on(client.execute(r"a\b")).unwrap(), "ok");

        let mut expected = wrap(r"a\b").into_bytes();
        expected.push(TERMINATOR);
        assert_eq!(client.into_inner().written, expected);
    }

    /// A command with a terminator or a NUL byte is refused and nothing is written.
    #[test]
    fn invalid_command_is_not_sent() {
        let mut client = client_with(&[b"ok\x1a"]);

        assert!(matches!(
            block_on(client.execute_raw("a\u{1a}b")),
            Err(Error::InvalidCommand)
        ));
        assert!(matches!(
            block_on(client.execute("a\0b")),
            Err(Error::InvalidCommand)
        ));
        assert!(!client.is_poisoned());
        assert_eq!(client.into_inner().written, b"");
    }

    /// A request above the server limit is refused and nothing is written.
    #[test]
    fn oversize_request_is_not_sent() {
        let mut client = client_with(&[]);
        let command = "x".repeat(MAX_REQUEST - 1);

        assert!(matches!(
            block_on(client.execute_raw(&command)),
            Err(Error::RequestTooLarge { len: MAX_REQUEST })
        ));
        assert!(matches!(
            block_on(client.execute(&command)),
            Err(Error::RequestTooLarge { .. })
        ));
        assert!(!client.is_poisoned());
        assert_eq!(client.into_inner().written, b"");
    }

    /// The longest permitted request is sent complete.
    #[test]
    fn largest_request_is_sent() {
        let mut client = client_with(&[b"ok\x1a"]);
        let command = "x".repeat(MAX_REQUEST - 2);

        assert_eq!(block_on(client.execute_raw(&command)).unwrap(), "ok");
        assert_eq!(client.into_inner().written.len(), MAX_REQUEST - 1);
    }

    /// A reply that is not UTF-8 is an error, and the client stays usable.
    #[test]
    fn invalid_utf8_does_not_poison() {
        let mut client = client_with(&[b"\xff\x1a", b"ok\x1a"]);

        assert!(matches!(
            block_on(client.execute_raw("a")),
            Err(Error::InvalidUtf8(_))
        ));
        assert_eq!(block_on(client.execute_raw("b")).unwrap(), "ok");
    }

    /// The reply of a request that the caller dropped is discarded, also when the caller
    /// dropped it in the middle of the reply.
    #[test]
    fn orphan_replies_are_discarded() {
        let mut stream = ScriptedStream::default();
        stream.push_pending();
        stream.push_data(b"la");
        stream.push_pending();
        stream.push_data(b"te\x1a");
        stream.push_pending();
        stream.push_data(b"second\x1athird\x1afourth\x1a");
        let mut client = TclClient::new(stream);

        assert!(block_on(poll_once(client.execute_raw("slow"))).is_none());
        assert!(block_on(poll_once(client.execute_raw("slower"))).is_none());
        assert!(block_on(poll_once(client.execute_raw("slowest"))).is_none());
        assert!(!client.is_poisoned());

        assert_eq!(block_on(client.execute_raw("next")).unwrap(), "fourth");
    }

    /// An orphan reply that is longer than one read is discarded complete, also when the
    /// caller drops requests while parts of it arrive.
    #[test]
    fn long_orphan_reply_is_discarded() {
        let mut stream = ScriptedStream::default();
        stream.push_data(&[b'x'; 5000]);
        stream.push_pending();
        stream.push_data(&[b'y'; 5000]);
        stream.push_pending();
        stream.push_data(b"z\x1asecond\x1athird\x1a");
        let mut client = TclClient::new(stream);

        assert!(block_on(poll_once(client.execute_raw("big"))).is_none());
        assert!(block_on(poll_once(client.execute_raw("second"))).is_none());
        assert!(!client.is_poisoned());

        assert_eq!(block_on(client.execute_raw("third")).unwrap(), "third");
        assert!(!client.is_poisoned());
    }

    /// A request that the caller drops during the write poisons the client.
    #[test]
    fn dropped_write_poisons() {
        let mut stream = ScriptedStream::default();
        stream.block_next_write();
        stream.push_data(b"reply\x1a");
        let mut client = TclClient::new(stream);

        assert!(block_on(poll_once(client.execute_raw("partial"))).is_none());

        assert!(client.is_poisoned());
        assert!(matches!(
            block_on(client.execute_raw("next")),
            Err(Error::Poisoned)
        ));
    }

    /// A failure while the client discards an orphan reply poisons the client.
    #[test]
    fn failure_in_orphan_reply_poisons() {
        let mut stream = ScriptedStream::default();
        stream.push_pending();
        stream.push_data(b"cut");
        let mut client = TclClient::new(stream);

        assert!(block_on(poll_once(client.execute_raw("slow"))).is_none());

        assert!(matches!(
            block_on(client.execute_raw("next")),
            Err(Error::Disconnected)
        ));
        assert!(client.is_poisoned());
    }

    /// The end of the stream, an I/O error and an oversize reply poison the client.
    #[test]
    fn connection_failures_poison() {
        let mut eof = client_with(&[b"partial"]);
        assert!(matches!(
            block_on(eof.execute_raw("a")),
            Err(Error::Disconnected)
        ));
        assert!(eof.is_poisoned());

        let mut closed = client_with(&[]);
        assert!(matches!(
            block_on(closed.execute_raw("a")),
            Err(Error::Disconnected)
        ));
        assert!(closed.is_poisoned());

        let mut stream = ScriptedStream::default();
        stream.push_fail();
        let mut failed = TclClient::new(stream);
        assert!(matches!(
            block_on(failed.execute_raw("a")),
            Err(Error::Io(_))
        ));
        assert!(failed.is_poisoned());

        let mut stream = ScriptedStream::default();
        stream.push_data(b"too long\x1a");
        let mut oversize = TclClient::with_max_frame(stream, 4);
        assert!(matches!(
            block_on(oversize.execute_raw("a")),
            Err(Error::FrameTooLarge { limit: 4 })
        ));
        assert!(oversize.is_poisoned());
    }
}
