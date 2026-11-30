//! Shared parts of the fuzz targets for the `openocd` crate.
//!
//! The targets use only the public API of `openocd`. The frame reader has no public entry
//! point, thus the targets reach it through a client on a [`ReplayStream`].

#![forbid(unsafe_code)]

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_lite::io::{AsyncRead, AsyncWrite};

/// The byte that ends each Tcl-RPC frame.
pub const TERMINATOR: u8 = 0x1a;

/// Bit of the control byte that makes the stream pending one time before each read.
const PENDING_BIT: u8 = 0x80;

/// A stream that replays fixed bytes in small reads and discards all written bytes.
///
/// A control byte from the fuzz input selects the size of the reads. Thus the fuzzer also
/// controls how the bytes of a frame are split.
#[derive(Debug)]
pub struct ReplayStream {
    /// The bytes that the reads return, in order.
    data: Vec<u8>,
    /// Number of bytes of `data` that the reads returned. Never larger than its length.
    position: usize,
    /// Largest number of bytes that one read returns. From 1 to 128.
    chunk: usize,
    /// `true` when the stream is pending one time before each read.
    pending: bool,
    /// `true` when the stream was pending for the read that comes next.
    waited: bool,
}

impl ReplayStream {
    /// Makes a stream that returns `data`, then reports the end of the stream.
    ///
    /// The low 7 bits of `control` plus 1 give the read size in bytes. The high bit makes
    /// the stream pending one time before each read.
    #[must_use]
    pub fn new(control: u8, data: Vec<u8>) -> Self {
        Self {
            data,
            position: 0,
            chunk: usize::from(control & !PENDING_BIT).saturating_add(1),
            pending: control & PENDING_BIT != 0,
            waited: false,
        }
    }
}

// A read into an empty buffer returns 0, which a caller reads as the end of the stream.
// The targets read into buffers that are not empty.
impl AsyncRead for ReplayStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.pending && !self.waited {
            self.waited = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }

        self.waited = false;

        let rest = self.data.get(self.position..).unwrap_or_default();
        let count = rest.len().min(self.chunk).min(buf.len());

        for (target, source) in buf.iter_mut().zip(rest.iter().take(count)) {
            *target = *source;
        }

        self.position = self.position.saturating_add(count);

        Poll::Ready(Ok(count))
    }
}

impl AsyncWrite for ReplayStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Splits the bytes of a stream into the complete frames and the bytes after the last
/// terminator.
///
/// This is the model that the targets compare the frame reader with.
#[must_use]
pub fn split_frames(wire: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    let mut frames: Vec<&[u8]> = wire.split(|byte| *byte == TERMINATOR).collect();
    let tail = frames.pop().unwrap_or_default();

    (frames, tail)
}
