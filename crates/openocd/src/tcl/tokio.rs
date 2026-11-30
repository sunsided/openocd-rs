//! TCP connections and timeouts for the tokio runtime.
//!
//! This module is available with the feature `tokio`. Call its functions inside a tokio
//! runtime that has the I/O driver and the time driver.
//!
//! ```no_run
//! # async fn example() -> Result<(), openocd::tcl::Error> {
//! use std::time::Duration;
//!
//! use openocd::tcl::tokio::{connect, timeout};
//!
//! let mut client = connect("127.0.0.1:6666").await?;
//! let version = timeout(Duration::from_secs(2), client.execute("version")).await?;
//! # Ok(())
//! # }
//! ```

use std::future::Future;
use std::time::Duration;

use ::tokio::net::{TcpStream, ToSocketAddrs};
use tokio_util::compat::{Compat, TokioAsyncReadCompatExt};

use super::{Error, Notifications, TclClient};

/// A tokio TCP stream with the I/O traits that this crate uses.
pub type Stream = Compat<TcpStream>;

/// Opens a command connection to the Tcl port at `address`.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails.
pub async fn connect(address: impl ToSocketAddrs) -> Result<TclClient<Stream>, Error> {
    Ok(TclClient::new(open(address).await?))
}

/// Opens a notification connection to the Tcl port at `address`.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails, and the errors of [`Notifications::subscribe`].
pub async fn subscribe(address: impl ToSocketAddrs) -> Result<Notifications<Stream>, Error> {
    Notifications::subscribe(open(address).await?).await
}

/// Opens a notification connection that also receives trace data.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails, and the errors of
/// [`Notifications::subscribe_trace`].
pub async fn subscribe_trace(address: impl ToSocketAddrs) -> Result<Notifications<Stream>, Error> {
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
    match ::tokio::time::timeout(limit, operation).await {
        Ok(result) => result,
        Err(_elapsed) => Err(Error::Timeout),
    }
}

/// Connects a TCP stream and turns off the send delay.
///
/// Requests and replies are small. Without `TCP_NODELAY` the operating system can hold
/// a request back while it waits for more data.
///
/// # Errors
///
/// [`Error::Io`] when the connection fails.
async fn open(address: impl ToSocketAddrs) -> Result<Stream, Error> {
    let stream = TcpStream::connect(address).await?;
    stream.set_nodelay(true)?;

    Ok(stream.compat())
}

#[cfg(test)]
mod tests {
    use ::tokio::runtime::{Builder, Runtime};

    use super::*;
    use crate::tcl::test_server::TestServer;

    /// Makes a runtime with the I/O driver and the time driver on the current thread.
    fn runtime() -> Runtime {
        Builder::new_current_thread().enable_all().build().unwrap()
    }

    /// A connected client gets the reply of the server.
    #[test]
    fn connect_and_execute() {
        let server = TestServer::start();

        runtime().block_on(async {
            let mut client = connect(server.address()).await.unwrap();

            assert_eq!(client.execute_raw("version").await.unwrap(), "version");
        });
    }

    /// A subscription is accepted and the stream ends when the server closes.
    #[test]
    fn subscribe_and_close() {
        let server = TestServer::start();

        runtime().block_on(async {
            let mut events = subscribe(server.address()).await.unwrap();
            drop(server);

            assert_eq!(events.next().await.unwrap(), None);
        });
    }

    /// A reply that comes too late gives a timeout. A reply in time passes.
    #[test]
    fn timeout_expires() {
        let server = TestServer::start();

        runtime().block_on(async {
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

        assert!(matches!(
            runtime().block_on(connect(address)),
            Err(Error::Io(_))
        ));
    }
}
