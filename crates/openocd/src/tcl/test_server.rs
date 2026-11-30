//! A small Tcl-RPC server on localhost for tests of the connection features.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::frame::TERMINATOR;

/// The time that the server waits before it replies to the command `slow`.
const SLOW_REPLY: Duration = Duration::from_millis(500);

/// A server that accepts one connection and replies to each request.
///
/// The reply is the text of the request. The requests that enable notifications get an
/// empty reply, as OpenOCD sends it. The request `slow` gets its reply after a delay.
/// The connection closes when the value is dropped.
pub(crate) struct TestServer {
    /// The address on which the server listens.
    address: SocketAddr,
    /// The accepted connection, when there is one. Used to close it on drop.
    connection: Arc<Mutex<Option<TcpStream>>>,
}

impl TestServer {
    /// Starts the server on a free port of localhost.
    pub(crate) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("localhost has a free port");
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");
        let connection = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&connection);

        thread::spawn(move || {
            if let Ok((stream, _peer)) = listener.accept() {
                *shared.lock().expect("no thread panics with the lock") = stream.try_clone().ok();
                serve(stream);
            }
        });

        Self {
            address,
            connection,
        }
    }

    /// Returns the address on which the server listens.
    pub(crate) fn address(&self) -> SocketAddr {
        self.address
    }

    /// Stops the server and returns its address, on which nothing listens then.
    pub(crate) fn into_closed_address(self) -> SocketAddr {
        // One connection makes the server thread leave `accept` and drop the listener.
        drop(TcpStream::connect(self.address));
        thread::sleep(Duration::from_millis(50));

        self.address
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(stream) = self
            .connection
            .lock()
            .expect("no thread panics with the lock")
            .take()
        {
            // The peer can be gone already. Then there is nothing to close.
            drop(stream.shutdown(Shutdown::Both));
        }
    }
}

/// Replies to each request on `stream` until the peer closes the connection.
fn serve(mut stream: TcpStream) {
    let mut request = Vec::new();
    let mut byte = [0_u8; 1];

    while matches!(stream.read(&mut byte), Ok(1)) {
        let [value] = byte;
        if value != TERMINATOR {
            request.push(value);
            continue;
        }

        let reply = reply_to(&request);
        request.clear();

        if stream.write_all(&reply).is_err() {
            return;
        }
    }
}

/// Builds the reply frame for one request.
fn reply_to(request: &[u8]) -> Vec<u8> {
    if request == b"slow" {
        thread::sleep(SLOW_REPLY);
    }

    let mut reply = if request.starts_with(b"tcl_notifications") {
        Vec::new()
    } else {
        request.to_vec()
    };
    reply.push(TERMINATOR);

    reply
}
