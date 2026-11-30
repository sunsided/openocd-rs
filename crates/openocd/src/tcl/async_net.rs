//! TCP connections and timeouts that work with each executor.
//!
//! This module is available with the feature `async-net`. It uses the crates `async-net`
//! and `async-io`, which bring their own reactor thread. Thus the functions work in each
//! executor, the tokio runtime included.
//!
//! ```no_run
//! # futures_lite::future::block_on(async {
//! use std::time::Duration;
//!
//! use openocd::tcl::async_net::{connect, timeout};
//!
//! let mut client = connect("127.0.0.1:6666").await?;
//! let version = timeout(Duration::from_secs(2), client.execute("version")).await?;
//! # Ok::<(), openocd::tcl::Error>(())
//! # });
//! ```

use std::future::Future;
use std::time::Duration;

use async_io::Timer;
use async_net::{AsyncToSocketAddrs, TcpStream};
use futures_lite::future;

use super::{Error, Notifications, TclClient};

/// Opens a command connection to the Tcl port at `address`.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails.
///
/// # Examples
///
/// ```no_run
/// # futures_lite::future::block_on(async {
/// let mut client = openocd::tcl::async_net::connect("127.0.0.1:6666").await?;
/// let version = client.execute("version").await?;
/// # Ok::<(), openocd::tcl::Error>(())
/// # });
/// ```
pub async fn connect(address: impl AsyncToSocketAddrs) -> Result<TclClient<TcpStream>, Error> {
    Ok(TclClient::new(open(address).await?))
}

/// Opens a notification connection to the Tcl port at `address`.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails, and the errors of [`Notifications::subscribe`].
pub async fn subscribe(
    address: impl AsyncToSocketAddrs,
) -> Result<Notifications<TcpStream>, Error> {
    Notifications::subscribe(open(address).await?).await
}

/// Opens a notification connection that also receives trace data.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails, and the errors of
/// [`Notifications::subscribe_trace`].
pub async fn subscribe_trace(
    address: impl AsyncToSocketAddrs,
) -> Result<Notifications<TcpStream>, Error> {
    Notifications::subscribe_trace(open(address).await?).await
}

/// Runs `operation` and stops it when `limit` is over.
///
/// # Errors
///
/// [`Error::Timeout`] when the time is over, and the errors of `operation`.
pub async fn timeout<T>(
    limit: Duration,
    operation: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let expiry = async {
        Timer::after(limit).await;
        Err(Error::Timeout)
    };

    future::or(operation, expiry).await
}

/// Connects a TCP stream and turns off the send delay.
///
/// Requests and replies are small. Without `TCP_NODELAY` the operating system can hold
/// a request back while it waits for more data.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails.
async fn open(address: impl AsyncToSocketAddrs) -> Result<TcpStream, Error> {
    let stream = TcpStream::connect(address).await?;
    stream.set_nodelay(true)?;

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;
    use crate::tcl::test_server::TestServer;

    /// A connected client gets the reply of the server.
    #[test]
    fn connect_and_execute() {
        let server = TestServer::start();

        block_on(async {
            let mut client = connect(server.address()).await.unwrap();

            assert_eq!(client.execute_raw("version").await.unwrap(), "version");
        });
    }

    /// A subscription is accepted and the stream ends when the server closes.
    #[test]
    fn subscribe_and_close() {
        let server = TestServer::start();

        block_on(async {
            let mut events = subscribe(server.address()).await.unwrap();
            drop(server);

            assert_eq!(events.next().await.unwrap(), None);
        });
    }

    /// A reply that comes too late gives a timeout. A reply in time passes.
    #[test]
    fn timeout_expires() {
        let server = TestServer::start();

        block_on(async {
            let mut client = connect(server.address()).await.unwrap();

            let fast = timeout(Duration::from_secs(5), client.execute_raw("fast")).await;
            assert_eq!(fast.unwrap(), "fast");

            let slow = timeout(Duration::from_millis(20), client.execute_raw("slow")).await;
            assert!(matches!(slow, Err(Error::Timeout)));
        });
    }

    /// A connection to a closed port fails with an I/O error.
    #[test]
    fn connect_fails() {
        let address = TestServer::start().into_closed_address();

        assert!(matches!(block_on(connect(address)), Err(Error::Io(_))));
    }
}
