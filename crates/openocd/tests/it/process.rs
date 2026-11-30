//! Tests that start a real OpenOCD with the dummy adapter.
//!
//! The tests find the binary by the discovery rules: the environment variable `OPENOCD`,
//! then `openocd` on `PATH`. They select free ports, so they need no OpenOCD that runs
//! already and do not disturb one.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use openocd::process::{Builder, Error, OpenOcd, Service};

/// The time that a step on a busy machine can use before a test fails.
const PATIENCE: Duration = Duration::from_secs(60);

/// Returns a builder for an OpenOCD with the dummy adapter and a generous time limit.
fn dummy() -> Builder {
    OpenOcd::builder()
        .command("adapter driver dummy")
        .ready_timeout(PATIENCE)
}

/// Reports if a process accepts connections on `port` of localhost.
fn accepts(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// The binary reports a version with numbers.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn binary_reports_version() {
    let version = block_on(OpenOcd::locate().version()).unwrap();

    assert!(version.number().is_some(), "{version}");
}

/// Start, ready, a command through the session, and a clean stop with exit code 0.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn session_round_trip() {
    block_on(async {
        let session = dummy().spawn().await.unwrap();

        assert!(session.version().unwrap().number().is_some());
        assert_eq!(session.gdb_port(), None);
        assert_eq!(session.telnet_port(), None);

        let mut client = session.tcl().await.unwrap();
        let version = client.execute("version").await.unwrap();
        assert!(version.starts_with("Open On-Chip Debugger"), "{version}");

        let events = session.notifications().await.unwrap();
        drop(events);

        let status = session.shutdown().await.unwrap();
        assert_eq!(status.code(), Some(0));
    });
}

/// A session that is dropped leaves no OpenOCD process behind.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn drop_kills_the_instance() {
    block_on(async {
        let session = dummy().spawn().await.unwrap();
        let port = session.tcl_port();
        assert!(accepts(port));

        drop(session);

        let start = Instant::now();
        while accepts(port) {
            assert!(start.elapsed() < PATIENCE, "OpenOCD still runs");
            thread::sleep(Duration::from_millis(20));
        }
    });
}

/// OpenOCD without an adapter opens its Tcl port and then ends. The session is not
/// ready then: the error has the exit status and the log.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn start_without_adapter_fails() {
    block_on(async {
        let builder = OpenOcd::builder().ready_timeout(PATIENCE);
        let error = builder.spawn().await.unwrap_err();

        let Error::ExitedBeforeReady { status, log } = &error else {
            panic!("unexpected error: {error}");
        };
        assert_eq!(status.code(), Some(1));
        assert!(
            log.iter().any(|line| line.text().contains("Debug Adapter")),
            "{error}"
        );
    });
}

/// Two sessions at the same time get different Tcl ports, and both reply.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn two_sessions() {
    block_on(async {
        let builder = dummy();
        let first = builder.spawn().await.unwrap();
        let second = builder.spawn().await.unwrap();

        assert_ne!(first.tcl_port(), second.tcl_port());

        for session in [&first, &second] {
            let mut client = session.tcl().await.unwrap();
            assert_eq!(client.execute("expr {1 + 1}").await.unwrap(), "2");
        }

        assert_eq!(first.shutdown().await.unwrap().code(), Some(0));
        assert_eq!(second.shutdown().await.unwrap().code(), Some(0));
    });
}

/// A fixed Tcl port that another process uses gives the typed error with the port.
#[test]
#[ignore = "needs the OpenOCD binary"]
fn fixed_port_in_use() {
    block_on(async {
        let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();

        let error = dummy().tcl_port(port).spawn().await.unwrap_err();

        assert!(
            matches!(
                &error,
                Error::PortUnavailable { service: Service::Tcl, port: reported, .. }
                    if *reported == port
            ),
            "{error}"
        );
    });
}
