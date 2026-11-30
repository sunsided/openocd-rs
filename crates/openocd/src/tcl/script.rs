//! Scripted in-memory stream for tests.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_lite::io::{AsyncRead, AsyncWrite};

/// One scripted result of a read call.
#[derive(Debug)]
enum Step {
    /// The read returns these bytes. Bytes that do not fit stay for the next read.
    Data(Vec<u8>),
    /// The read returns `Poll::Pending` one time and wakes the task.
    Pending,
    /// The read returns an I/O error.
    Fail,
}

/// A stream that returns scripted read results and records all written bytes.
///
/// When the script is empty, a read reports the end of the stream.
#[derive(Debug, Default)]
pub(crate) struct ScriptedStream {
    /// The read results that are not yet used, in order.
    steps: VecDeque<Step>,
    /// All bytes that were written to the stream.
    pub(crate) written: Vec<u8>,
    /// `true` when the next write must be pending one time.
    write_blocked: bool,
}

impl ScriptedStream {
    /// Adds a read that returns `data`.
    pub(crate) fn push_data(&mut self, data: &[u8]) {
        self.steps.push_back(Step::Data(data.to_vec()));
    }

    /// Adds a read that is pending one time.
    pub(crate) fn push_pending(&mut self) {
        self.steps.push_back(Step::Pending);
    }

    /// Makes the next write pending one time. That write accepts no bytes.
    pub(crate) fn block_next_write(&mut self) {
        self.write_blocked = true;
    }

    /// Adds a read that fails.
    pub(crate) fn push_fail(&mut self) {
        self.steps.push_back(Step::Fail);
    }
}

impl AsyncRead for ScriptedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        match self.steps.pop_front() {
            None => Poll::Ready(Ok(0)),
            Some(Step::Fail) => Poll::Ready(Err(io::Error::other("scripted failure"))),
            Some(Step::Pending) => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            Some(Step::Data(mut data)) => {
                let count = data.len().min(buf.len());
                let rest = data.split_off(count);

                for (target, source) in buf.iter_mut().zip(&data) {
                    *target = *source;
                }

                if !rest.is_empty() {
                    self.steps.push_front(Step::Data(rest));
                }

                Poll::Ready(Ok(count))
            }
        }
    }
}

impl AsyncWrite for ScriptedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.write_blocked {
            self.write_blocked = false;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }

        self.written.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
