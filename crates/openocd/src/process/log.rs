//! The log of a session: lines, the retained tail and the reader of the pipes.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use async_channel::{Receiver, Sender, TrySendError};
use futures_lite::future;
use futures_lite::io::{AsyncRead, AsyncReadExt};

use super::ports::{self, Ports, Service};
use super::version::Version;

/// The largest number of lines that the tail of a session holds.
pub const TAIL_LINES: usize = 200;

/// The largest number of text bytes that the tail of a session holds.
pub const TAIL_BYTES: usize = 64 * 1024;

/// The largest number of lines that wait for the consumer of [`LogLines`].
pub const QUEUE_LINES: usize = 1024;

/// The largest number of bytes in one line. A longer line arrives in pieces of this length.
pub const MAX_LINE_BYTES: usize = 4096;

/// The pipe from which a log line came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogStream {
    /// The standard output of OpenOCD. OpenOCD writes almost nothing to it.
    Stdout,
    /// The standard error of OpenOCD. OpenOCD writes its log to it.
    Stderr,
}

/// One line that OpenOCD wrote.
///
/// Bytes that are not valid UTF-8 are replaced with `U+FFFD`. The line has no line end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// The pipe from which the line came.
    stream: LogStream,
    /// The text of the line without the line end. At most [`MAX_LINE_BYTES`] source bytes.
    text: String,
}

impl LogLine {
    /// Returns the pipe from which the line came.
    #[must_use]
    pub fn stream(&self) -> LogStream {
        self.stream
    }

    /// Returns the text of the line without the line end.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for LogLine {
    /// Writes the text of the line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The log lines of one session, in the sequence in which OpenOCD wrote them.
///
/// The queue behind this value starts at the start of OpenOCD and holds at most
/// [`QUEUE_LINES`] lines. When the queue is full, the session discards the oldest line
/// in it and counts the loss. Thus a consumer that is slow or absent gets the newest
/// lines, and OpenOCD is never stopped.
///
/// All values of one session share one queue: each line goes to one of them.
#[derive(Debug, Clone)]
pub struct LogLines {
    /// The read end of the queue.
    receiver: Receiver<LogLine>,
    /// The state of the session, for the loss counter.
    shared: Arc<Shared>,
}

impl LogLines {
    /// Makes the consumer end of a queue.
    pub(super) fn new(receiver: Receiver<LogLine>, shared: Arc<Shared>) -> Self {
        Self { receiver, shared }
    }

    /// Waits for the subsequent line.
    ///
    /// Returns `None` when OpenOCD and its descendants closed both pipes and the queue is
    /// empty. This is usually the moment at which the OpenOCD process ends.
    pub async fn next(&mut self) -> Option<LogLine> {
        self.receiver.recv().await.ok()
    }

    /// Returns the subsequent line if one waits in the queue.
    #[must_use]
    pub fn try_next(&mut self) -> Option<LogLine> {
        self.receiver.try_recv().ok()
    }

    /// Returns the number of lines that the session discarded because the queue was full.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
}

/// The last lines of the log, limited by [`TAIL_LINES`] and [`TAIL_BYTES`].
#[derive(Debug, Default)]
struct Tail {
    /// The retained lines, the oldest first.
    lines: VecDeque<LogLine>,
    /// The sum of the text lengths of `lines` in bytes.
    bytes: usize,
}

impl Tail {
    /// Adds a line and removes the oldest lines until the limits hold.
    fn push(&mut self, line: LogLine) {
        self.bytes = self.bytes.saturating_add(line.text.len());
        self.lines.push_back(line);

        while self.lines.len() > TAIL_LINES || self.bytes > TAIL_BYTES {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };

            self.bytes = self.bytes.saturating_sub(oldest.text.len());
        }
    }
}

/// What the reader thread learned from the log.
#[derive(Debug, Default)]
struct State {
    /// The last lines of the log.
    tail: Tail,
    /// The ports that OpenOCD reported.
    ports: Ports,
    /// The version from the first line that has the product name.
    version: Option<Version>,
}

/// The state that the reader thread and the session share.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// The data from the log.
    state: Mutex<State>,
    /// The number of lines that the queue lost.
    dropped: AtomicU64,
}

impl Shared {
    /// Locks the state.
    ///
    /// A poisoned lock is used as it is: each update of the state is complete in itself.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns a copy of the retained tail, the oldest line first.
    pub(super) fn tail(&self) -> Vec<LogLine> {
        self.state().tail.lines.iter().cloned().collect()
    }

    /// Returns the ports that OpenOCD reported until now.
    pub(super) fn ports(&self) -> Ports {
        self.state().ports
    }

    /// Returns the version that OpenOCD wrote at its start, when the log had one.
    pub(super) fn version(&self) -> Option<Version> {
        self.state().version.clone()
    }

    /// Finds the last line in the tail that reports a port that OpenOCD could not bind.
    pub(super) fn bind_failure(&self) -> Option<(Service, u16)> {
        let state = self.state();

        state
            .tail
            .lines
            .iter()
            .rev()
            .find_map(|line| ports::parse_bind_failure(&line.text))
    }
}

/// Cuts a byte stream into lines of at most [`MAX_LINE_BYTES`] bytes.
#[derive(Debug, Default)]
struct LineSplitter {
    /// The bytes of the line that is not complete yet. Shorter than [`MAX_LINE_BYTES`].
    partial: Vec<u8>,
}

impl LineSplitter {
    /// Adds bytes and calls `emit` for each line that becomes complete.
    fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(String)) {
        for &byte in bytes {
            if byte == b'\n' {
                emit(self.take_line());
                continue;
            }

            self.partial.push(byte);

            if self.partial.len() >= MAX_LINE_BYTES {
                emit(self.take_line());
            }
        }
    }

    /// Calls `emit` for the text after the last line end, if there is such text.
    fn finish(&mut self, mut emit: impl FnMut(String)) {
        if !self.partial.is_empty() {
            emit(self.take_line());
        }
    }

    /// Returns the collected bytes as text without a carriage return at the end.
    fn take_line(&mut self) -> String {
        let text = String::from_utf8_lossy(&self.partial);
        let line = text.strip_suffix('\r').unwrap_or(&text).to_owned();
        self.partial.clear();

        line
    }
}

/// The reader of the two pipes of one OpenOCD process.
///
/// The reader runs on its own thread until both pipes are closed. When it ends, the
/// queues close.
pub(super) struct Pump {
    /// The state that the session reads.
    shared: Arc<Shared>,
    /// The write end of the line queue.
    lines: Sender<LogLine>,
    /// A read end of the line queue, to discard the oldest line when the queue is full.
    overflow: Receiver<LogLine>,
    /// The queue that reports the Tcl port to the readiness check.
    tcl_ports: Sender<u16>,
}

/// The ends of a new [`Pump`] that the session keeps.
pub(super) struct PumpHandles {
    /// The state that the reader thread fills.
    pub(super) shared: Arc<Shared>,
    /// The read end of the line queue.
    pub(super) lines: Receiver<LogLine>,
    /// Each Tcl port that OpenOCD reports. The queue closes when the reader thread ends.
    pub(super) tcl_ports: Receiver<u16>,
}

impl Pump {
    /// Makes a reader and the ends that the session keeps.
    pub(super) fn new() -> (Self, PumpHandles) {
        let shared = Arc::new(Shared::default());
        let (lines, receiver) = async_channel::bounded(QUEUE_LINES);
        let (tcl_ports, tcl_receiver) = async_channel::bounded(1);

        let pump = Self {
            shared: Arc::clone(&shared),
            lines,
            overflow: receiver.clone(),
            tcl_ports,
        };
        let handles = PumpHandles {
            shared,
            lines: receiver,
            tcl_ports: tcl_receiver,
        };

        (pump, handles)
    }

    /// Starts the thread that reads both pipes until they are closed.
    ///
    /// # Errors
    ///
    /// The error of the operating system when it cannot start a thread.
    pub(super) fn start<O, E>(self, stdout: O, stderr: E) -> io::Result<()>
    where
        O: AsyncRead + Unpin + Send + 'static,
        E: AsyncRead + Unpin + Send + 'static,
    {
        let run = move || {
            async_io::block_on(future::zip(
                self.drain(stdout, LogStream::Stdout),
                self.drain(stderr, LogStream::Stderr),
            ));
        };

        // The thread is not joined: it ends by itself when the pipes close.
        thread::Builder::new()
            .name("openocd-log".to_owned())
            .spawn(run)
            .map(drop)
    }

    /// Reads one pipe until it is closed and records each line.
    async fn drain(&self, mut pipe: impl AsyncRead + Unpin, stream: LogStream) {
        let mut splitter = LineSplitter::default();
        let mut buffer = [0_u8; 4096];

        loop {
            let length = match pipe.read(&mut buffer).await {
                Ok(0) => break,
                Ok(length) => length,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let Some(bytes) = buffer.get(..length) else {
                break;
            };

            splitter.feed(bytes, |text| self.record(LogLine { stream, text }));
        }

        splitter.finish(|text| self.record(LogLine { stream, text }));
    }

    /// Stores a line with the given text, as if OpenOCD wrote it.
    #[cfg(test)]
    pub(super) fn record_text(&self, stream: LogStream, text: String) {
        self.record(LogLine { stream, text });
    }

    /// Stores one line in the state and in the line queue.
    fn record(&self, line: LogLine) {
        let tcl_port = self.update_state(&line);

        if let Some(port) = tcl_port {
            // A full queue holds a port already, and nobody reads a closed queue.
            self.tcl_ports.try_send(port).unwrap_or_default();
        }

        self.enqueue(line);
    }

    /// Updates the shared state from one line. Returns the Tcl port if the line reports it.
    fn update_state(&self, line: &LogLine) -> Option<u16> {
        let listening = ports::parse_listening(&line.text);
        let mut state = self.shared.state();

        if state.version.is_none() {
            state.version = Version::parse(&line.text);
        }

        if let Some((service, port)) = listening {
            state.ports.set(service, port);
        }

        state.tail.push(line.clone());

        match listening {
            Some((Service::Tcl, port)) => Some(port),
            _ => None,
        }
    }

    /// Puts a line into the queue. Discards the oldest line when the queue is full.
    fn enqueue(&self, line: LogLine) {
        let Err(TrySendError::Full(line)) = self.lines.try_send(line) else {
            return;
        };

        if self.overflow.try_recv().is_ok() {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }

        if self.lines.try_send(line).is_err() {
            // A consumer cannot fill the queue, so this occurs only for a closed queue.
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collects the lines that a splitter emits for the given chunks.
    fn split(chunks: &[&[u8]]) -> Vec<String> {
        let mut splitter = LineSplitter::default();
        let mut lines = Vec::new();

        for chunk in chunks {
            splitter.feed(chunk, |line| lines.push(line));
        }

        splitter.finish(|line| lines.push(line));

        lines
    }

    /// Makes a line from the standard error pipe.
    fn line(text: &str) -> LogLine {
        LogLine {
            stream: LogStream::Stderr,
            text: text.to_owned(),
        }
    }

    /// Lines can cross chunk limits, end with CR LF, or have no line end at the end.
    #[test]
    fn splitter_finds_lines() {
        let lines = split(&[b"one\ntw", b"o\r\n\nthree"]);

        assert_eq!(lines, ["one", "two", "", "three"]);
    }

    /// A long line arrives in pieces, and bad UTF-8 becomes the replacement character.
    #[test]
    fn splitter_limits_and_repairs_lines() {
        let long = vec![b'x'; MAX_LINE_BYTES + 10];
        let lines = split(&[&long, b"\n", b"a\xffb\n"]);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), MAX_LINE_BYTES);
        assert_eq!(lines[1].len(), 10);
        assert_eq!(lines[2], "a\u{fffd}b");
    }

    /// The tail keeps the newest lines inside both limits.
    #[test]
    fn tail_is_bounded() {
        let mut tail = Tail::default();

        for index in 0..TAIL_LINES + 50 {
            tail.push(line(&format!("line {index}")));
        }

        assert_eq!(tail.lines.len(), TAIL_LINES);
        assert_eq!(tail.lines.front().unwrap().text(), "line 50");

        for _ in 0..100 {
            tail.push(line(&"y".repeat(MAX_LINE_BYTES)));
        }

        assert!(tail.bytes <= TAIL_BYTES, "{} bytes", tail.bytes);
        assert_eq!(tail.lines.len(), TAIL_BYTES / MAX_LINE_BYTES);
    }

    /// The reader stores the version, the ports and the lines, and reports the Tcl port.
    #[test]
    fn pump_records_state() {
        let (pump, handles) = Pump::new();

        pump.record(line("Open On-Chip Debugger 0.12.0"));
        pump.record(line("Info : Listening on port 1234 for tcl connections"));
        pump.record(line("Info : Listening on port 4444 for telnet connections"));
        pump.record(line(
            "Error: couldn't bind gdb to socket on port 3333: Address already in use",
        ));

        assert_eq!(handles.tcl_ports.try_recv().unwrap(), 1234);
        assert_eq!(handles.shared.ports().tcl, Some(1234));
        assert_eq!(handles.shared.ports().telnet, Some(4444));
        assert_eq!(handles.shared.ports().gdb, None);
        assert!(handles.shared.version().unwrap().is_plain_release());
        assert_eq!(handles.shared.bind_failure(), Some((Service::Gdb, 3333)));
        assert_eq!(handles.shared.tail().len(), 4);
        assert_eq!(
            handles.lines.try_recv().unwrap().stream(),
            LogStream::Stderr
        );
    }

    /// A full queue loses its oldest lines, and the consumer sees the count.
    #[test]
    fn queue_drops_oldest() {
        let (pump, handles) = Pump::new();
        let mut lines = LogLines::new(handles.lines, handles.shared);

        for index in 0..QUEUE_LINES + 3 {
            pump.record(line(&index.to_string()));
        }

        assert_eq!(lines.dropped(), 3);
        assert_eq!(lines.try_next().unwrap().to_string(), "3");

        drop(pump);
        let rest = std::iter::from_fn(|| lines.try_next()).count();
        assert_eq!(rest, QUEUE_LINES - 1);
        assert_eq!(futures_lite::future::block_on(lines.next()), None);
    }

    /// The reader thread reads both pipes to their end and then closes the queues.
    #[test]
    fn pump_drains_both_pipes() {
        let (pump, handles) = Pump::new();
        let stdout = futures_lite::io::Cursor::new(b"out\n".to_vec());
        let stderr = futures_lite::io::Cursor::new(b"err 1\nerr 2".to_vec());

        pump.start(stdout, stderr).unwrap();

        let mut lines = LogLines::new(handles.lines, handles.shared);
        let mut texts = Vec::new();
        while let Some(line) = futures_lite::future::block_on(lines.next()) {
            texts.push((line.stream(), line.text().to_owned()));
        }

        texts.sort_by(|left, right| left.1.cmp(&right.1));
        assert_eq!(
            texts,
            [
                (LogStream::Stderr, "err 1".to_owned()),
                (LogStream::Stderr, "err 2".to_owned()),
                (LogStream::Stdout, "out".to_owned()),
            ]
        );
        // The thread closes the two queues one after the other, so wait for this one.
        assert!(futures_lite::future::block_on(handles.tcl_ports.recv()).is_err());
    }
}
