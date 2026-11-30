//! Frame layer: byte sequences that end with the byte `0x1a`.

use std::io;

use futures_lite::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::Error;

/// The byte that ends each request, reply and notification.
pub(crate) const TERMINATOR: u8 = 0x1a;

/// Default limit for the length of a received frame, in bytes (16 MiB).
pub const DEFAULT_MAX_FRAME: usize = 16 * 1024 * 1024;

/// Exclusive upper bound for the length of a request in bytes (4 MiB).
///
/// A request, its terminator included, must be shorter than this value. OpenOCD drops a
/// request at this length and sends an error text without a terminator. That reply would
/// break the frame sequence. Thus the client refuses the request.
pub const MAX_REQUEST: usize = 4 * 1024 * 1024;

/// Number of bytes that one read call requests from the stream.
const READ_CHUNK: usize = 4096;

/// Splits a byte stream into frames.
///
/// The reader keeps incomplete frames in its buffer. Thus a caller can drop
/// [`FrameReader::read_frame`] at each await point and lose no bytes.
///
/// The buffer is bounded. The reader reads only while the buffer holds no complete frame,
/// and it fails when the buffer holds more than `max_frame` bytes without a terminator.
/// Thus the buffer holds at most `max_frame` bytes and one read chunk, and the bytes that
/// stay behind a returned frame are less than one read chunk.
#[derive(Debug)]
pub(crate) struct FrameReader {
    /// Received bytes that are not yet returned as a frame.
    buffer: Vec<u8>,
    /// Number of bytes at the start of `buffer` that contain no terminator.
    scanned: usize,
    /// Largest permitted frame length in bytes, the terminator excluded.
    max_frame: usize,
}

impl FrameReader {
    /// Makes a reader that refuses frames longer than `max_frame` bytes.
    pub(crate) fn new(max_frame: usize) -> Self {
        Self {
            buffer: Vec::new(),
            scanned: 0,
            max_frame,
        }
    }

    /// Reads the next frame and returns it without the terminator.
    ///
    /// Returns `None` when the stream ends at a frame boundary.
    ///
    /// # Errors
    ///
    /// - [`Error::Disconnected`] when the stream ends in the middle of a frame.
    /// - [`Error::FrameTooLarge`] when the frame is longer than the limit.
    /// - [`Error::Io`] when the stream fails.
    pub(crate) async fn read_frame<S>(&mut self, stream: &mut S) -> Result<Option<Vec<u8>>, Error>
    where
        S: AsyncRead + Unpin,
    {
        loop {
            if let Some(frame) = self.take_frame()? {
                return Ok(Some(frame));
            }

            let mut chunk = [0_u8; READ_CHUNK];
            let count = stream.read(&mut chunk).await?;

            if count == 0 {
                return if self.buffer.is_empty() {
                    Ok(None)
                } else {
                    Err(Error::Disconnected)
                };
            }

            let received = chunk
                .get(..count)
                .ok_or_else(|| io::Error::other("the stream returned an invalid byte count"))?;
            self.buffer.extend_from_slice(received);
        }
    }

    /// Removes the first complete frame from the buffer, if there is one.
    ///
    /// # Errors
    ///
    /// [`Error::FrameTooLarge`] when the frame, complete or not, is longer than the limit.
    fn take_frame(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let position = self
            .buffer
            .iter()
            .skip(self.scanned)
            .position(|&byte| byte == TERMINATOR)
            .map(|offset| offset.saturating_add(self.scanned));
        let frame_len = position.unwrap_or(self.buffer.len());

        if frame_len > self.max_frame {
            return Err(Error::FrameTooLarge {
                limit: self.max_frame,
            });
        }

        let Some(position) = position else {
            self.scanned = self.buffer.len();
            return Ok(None);
        };

        let mut frame: Vec<u8> = self.buffer.drain(..=position).collect();
        frame.pop();
        self.scanned = 0;

        Ok(Some(frame))
    }
}

/// Writes `payload` and the terminator to the stream, then flushes the stream.
///
/// # Errors
///
/// [`Error::Io`] when the stream fails.
pub(crate) async fn write_frame<S>(stream: &mut S, payload: &[u8]) -> Result<(), Error>
where
    S: AsyncWrite + Unpin,
{
    let mut frame = Vec::with_capacity(payload.len().saturating_add(1));
    frame.extend_from_slice(payload);
    frame.push(TERMINATOR);

    stream.write_all(&frame).await?;
    stream.flush().await?;

    Ok(())
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;
    use crate::tcl::script::ScriptedStream;

    /// Reads one frame from `stream` with a limit of 16 bytes.
    fn read_one(
        reader: &mut FrameReader,
        stream: &mut ScriptedStream,
    ) -> Result<Option<Vec<u8>>, Error> {
        block_on(reader.read_frame(stream))
    }

    /// A frame that arrives one byte at a time is returned complete.
    #[test]
    fn fragmented_frame() {
        let mut stream = ScriptedStream::default();
        for byte in b"abc\x1a" {
            stream.push_data(&[*byte]);
        }

        let mut reader = FrameReader::new(16);

        assert_eq!(read_one(&mut reader, &mut stream).unwrap().unwrap(), b"abc");
        assert!(read_one(&mut reader, &mut stream).unwrap().is_none());
    }

    /// Two frames in one read are returned one after the other.
    #[test]
    fn coalesced_frames() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"one\x1a\x1atwo\x1a");
        let mut reader = FrameReader::new(16);

        assert_eq!(read_one(&mut reader, &mut stream).unwrap().unwrap(), b"one");
        assert_eq!(read_one(&mut reader, &mut stream).unwrap().unwrap(), b"");
        assert_eq!(read_one(&mut reader, &mut stream).unwrap().unwrap(), b"two");
    }

    /// A frame of exactly the limit is accepted. A longer frame is refused.
    #[test]
    fn frame_limit() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"1234\x1a12345\x1a");
        let mut reader = FrameReader::new(4);

        assert_eq!(
            read_one(&mut reader, &mut stream).unwrap().unwrap(),
            b"1234"
        );
        assert!(matches!(
            read_one(&mut reader, &mut stream),
            Err(Error::FrameTooLarge { limit: 4 })
        ));
    }

    /// A frame without a terminator is refused when it grows above the limit.
    #[test]
    fn unterminated_frame_limit() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"12345");
        let mut reader = FrameReader::new(4);

        assert!(matches!(
            read_one(&mut reader, &mut stream),
            Err(Error::FrameTooLarge { limit: 4 })
        ));
    }

    /// The end of the stream in the middle of a frame is an error.
    #[test]
    fn eof_in_frame() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"abc");
        let mut reader = FrameReader::new(16);

        assert!(matches!(
            read_one(&mut reader, &mut stream),
            Err(Error::Disconnected)
        ));
    }

    /// The written frame is the payload and the terminator.
    #[test]
    fn write_appends_terminator() {
        let mut stream = ScriptedStream::default();

        block_on(write_frame(&mut stream, b"version")).unwrap();

        assert_eq!(stream.written, b"version\x1a");
    }
}
