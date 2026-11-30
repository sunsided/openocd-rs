//! The lifecycle of a session, with the stand-in in the place of OpenOCD.
//!
//! A test knows that a process is gone when nothing accepts connections on its port.
//! This works on each platform and needs no process list.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::future::block_on;
use openocd::process::{
    Builder, DebugLevel, Error, LogStream, OpenOcd, Port, QUEUE_LINES, Service, Session,
    TAIL_BYTES, TAIL_LINES,
};

/// The path of the stand-in binary. Cargo builds it before it builds this test.
const FAKE: &str = env!("CARGO_BIN_EXE_fake-openocd");

/// The time that a step on a busy CI machine can use before a test fails.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);

/// A time limit that is short, for the steps that a test wants to fail.
pub(crate) const SHORT: Duration = Duration::from_millis(300);

/// The time in which the stand-in must start and write its first lines, in the test
/// that waits for a timeout. A slow machine needs more than a moment for this.
const START: Duration = Duration::from_secs(5);

/// Returns a builder that starts the stand-in with generous time limits.
pub(crate) fn fake() -> Builder {
    OpenOcd::builder()
        .binary(FAKE)
        .ready_timeout(PATIENCE)
        .shutdown_timeout(PATIENCE)
        .terminate_timeout(PATIENCE)
        .kill_timeout(PATIENCE)
}

/// Returns a builder for a stand-in with the given failure cases.
pub(crate) fn fake_with(behaviour: &str) -> Builder {
    fake().env("FAKE_OPENOCD", behaviour)
}

/// Reports if a process accepts connections on `port` of localhost.
pub(crate) fn accepts(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Waits until `condition` holds. Panics when it does not hold after [`PATIENCE`].
pub(crate) async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();

    while !condition() {
        assert!(start.elapsed() < PATIENCE, "timeout: {what}");
        Timer::after(Duration::from_millis(20)).await;
    }
}

/// Starts a descendant of the stand-in and returns the port on which it listens.
async fn start_grandchild(session: &Session) -> u16 {
    let mut client = session.tcl().await.unwrap();
    let reply = client.execute_raw("fake grandchild").await.unwrap();
    let port = reply.parse().expect(&reply);

    assert!(accepts(port), "the grandchild listens");

    port
}

/// A value that can move to another thread, as a multi-thread executor needs it.
pub(crate) fn assert_send<T: Send>(value: T) -> T {
    value
}

/// Start, ready, command, notifications and a clean stop with exit code 0.
#[test]
fn round_trip() {
    block_on(async {
        let session = assert_send(fake().spawn()).await.unwrap();

        assert_ne!(session.pid(), 0);
        assert_ne!(session.tcl_port(), 0);
        assert_eq!(session.tcl_address().port(), session.tcl_port());
        assert_eq!(session.gdb_port(), None);
        assert_eq!(session.telnet_port(), None);

        let version = session.version().unwrap();
        assert_eq!(version.number().unwrap().to_string(), "0.12.0");
        assert_eq!(version.suffix(), Some("+fake"));
        assert!(!version.is_plain_release());

        let mut client = assert_send(session.tcl()).await.unwrap();
        assert_eq!(client.execute_raw("version").await.unwrap(), "version");

        let events = session.notifications().await.unwrap();
        let trace = session.trace_notifications().await.unwrap();
        drop((events, trace));

        let status = assert_send(session.shutdown()).await.unwrap();
        assert_eq!(status.code(), Some(0));
    });
}

/// The session works in the tokio runtime without tokio features of this crate.
#[test]
fn works_in_tokio() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

    runtime.block_on(async {
        let session = fake().spawn().await.unwrap();
        let mut client = session.tcl().await.unwrap();

        assert_eq!(client.execute_raw("ping").await.unwrap(), "ping");
        assert!(session.shutdown().await.unwrap().success());
    });
}

/// The process gets the command line in the documented sequence, the working directory
/// and the added environment.
#[test]
fn command_line_reaches_the_process() {
    block_on(async {
        let directory = std::env::temp_dir();
        let session = fake()
            .debug_level(DebugLevel::Info)
            .search_dir("scripts")
            .command("adapter driver dummy")
            .config("board.cfg")
            .command("init")
            .arg("--extra")
            .current_dir(&directory)
            .env("FAKE_VALUE", "from the builder")
            .spawn()
            .await
            .unwrap();
        let mut client = session.tcl().await.unwrap();

        let arguments = client.execute_raw("fake args").await.unwrap();
        assert_eq!(
            arguments.lines().collect::<Vec<_>>(),
            [
                "-d2",
                "-s",
                "scripts",
                "-c",
                "tcl_port 0",
                "-c",
                "gdb_port disabled",
                "-c",
                "telnet_port disabled",
                "-c",
                "adapter driver dummy",
                "-f",
                "board.cfg",
                "-c",
                "init",
                "--extra"
            ]
        );

        let cwd = client.execute_raw("fake cwd").await.unwrap();
        assert_eq!(
            std::path::Path::new(&cwd).canonicalize().unwrap(),
            directory.canonicalize().unwrap()
        );
        assert_eq!(
            client.execute_raw("fake env FAKE_VALUE").await.unwrap(),
            "from the builder"
        );

        session.shutdown().await.unwrap();
    });
}

/// The GDB port and the Telnet port are reported when the builder turns them on.
#[test]
fn optional_ports_are_reported() {
    block_on(async {
        let session = fake()
            .gdb_port(Port::Any)
            .telnet_port(Port::Fixed(0))
            .spawn()
            .await
            .unwrap();

        // The lines for these ports can come after the session is ready.
        wait_until("both ports are in the log", || {
            session.gdb_port().is_some() && session.telnet_port().is_some()
        })
        .await;

        let gdb = session.gdb_port().unwrap();
        let telnet = session.telnet_port().unwrap();
        assert!(accepts(gdb) && accepts(telnet));
        assert_ne!(gdb, telnet);
        assert_ne!(gdb, session.tcl_port());

        session.shutdown().await.unwrap();
    });
}

/// A process that ends before it is ready gives its exit code and its log.
#[test]
fn exit_before_ready() {
    block_on(async {
        let error = fake_with("exit-early").spawn().await.unwrap_err();

        let Error::ExitedBeforeReady { status, log } = &error else {
            panic!("unexpected error: {error}");
        };
        assert_eq!(status.code(), Some(3));
        assert!(log[0].text().starts_with("Open On-Chip Debugger"));
        assert!(log[1].text().contains("Debug Adapter has to be specified"));
        assert_eq!(log[1].stream(), LogStream::Stderr);
        assert!(error.to_string().contains("Debug Adapter"), "{error}");
        assert_eq!(error.log().len(), 2);
    });
}

/// A process that does not open its Tcl port gives a timeout with the log, and the
/// process is killed.
#[test]
fn readiness_timeout() {
    block_on(async {
        let error = fake_with("never-ready")
            .telnet_port(Port::Any)
            .ready_timeout(START)
            .spawn()
            .await
            .unwrap_err();

        let Error::ReadyTimeout { limit, log } = &error else {
            panic!("unexpected error: {error}");
        };
        assert_eq!(*limit, START);

        // The Telnet port of the stand-in shows if the process still exists.
        let port: u16 = log
            .iter()
            .find_map(|line| {
                let (_, rest) = line.text().split_once("Listening on port ")?;
                rest.split_once(' ')?.0.parse().ok()
            })
            .expect("the stand-in wrote its Telnet port before the time limit");
        wait_until("the process is gone", || !accepts(port)).await;
    });
}

/// A binary that does not exist gives the typed error, and so does a bad working
/// directory, but with another type.
#[test]
fn start_failures() {
    block_on(async {
        let missing = OpenOcd::builder().binary("/nonexistent/openocd");
        let error = missing.spawn().await.unwrap_err();
        assert!(matches!(error, Error::BinaryNotFound { .. }), "{error}");

        let error = fake()
            .current_dir("/nonexistent/directory")
            .spawn()
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Io(_)), "{error}");
    });
}

/// The version request runs the binary with `--version`.
#[test]
fn version_of_binary() {
    block_on(async {
        let binary = OpenOcd::at(FAKE);
        let version = binary.version().await.unwrap();

        assert_eq!(
            version.raw(),
            "Open On-Chip Debugger 0.12.0+fake (stand-in)"
        );
        assert_eq!(version.build(), Some("stand-in"));
    });
}

/// When the command `shutdown` has no effect, the terminate request ends the process on
/// Unix, and the kill ends it on Windows.
#[test]
fn shutdown_falls_back_to_terminate() {
    block_on(async {
        let session = fake_with("ignore-shutdown")
            .shutdown_timeout(SHORT)
            .spawn()
            .await
            .unwrap();
        let port = session.tcl_port();

        let status = session.shutdown().await.unwrap();

        assert!(!status.success());
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(15),
            "SIGTERM ended the process"
        );
        assert!(!accepts(port));
    });
}

/// When the command `shutdown` and the terminate request have no effect, the kill ends
/// the process.
#[test]
fn shutdown_falls_back_to_kill() {
    block_on(async {
        let session = fake_with("ignore-shutdown,ignore-terminate")
            .shutdown_timeout(SHORT)
            .terminate_timeout(SHORT)
            .spawn()
            .await
            .unwrap();
        let port = session.tcl_port();

        let status = session.shutdown().await.unwrap();

        assert!(!status.success());
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "SIGKILL ended the process"
        );
        assert!(!accepts(port));
    });
}

/// A process that ends by itself is seen by `wait`, and `shutdown` then returns the
/// same status.
#[test]
fn wait_sees_the_exit() {
    block_on(async {
        let mut session = fake().spawn().await.unwrap();
        assert_eq!(session.try_wait().unwrap(), None);

        // The stand-in can close the connection before the reply is read.
        let mut client = session.tcl().await.unwrap();
        drop(client.execute_raw("shutdown").await);

        let status = session.wait().await.unwrap();
        assert_eq!(status.code(), Some(0));
        assert_eq!(session.try_wait().unwrap(), Some(status));
        assert_eq!(session.shutdown().await.unwrap(), status);
    });
}

/// A session that is dropped leaves no process behind.
#[test]
fn drop_kills_the_process() {
    block_on(async {
        let session = fake().spawn().await.unwrap();
        let port = session.tcl_port();
        assert!(accepts(port));

        drop(session);

        wait_until("the process is gone", || !accepts(port)).await;
    });
}

/// A session that is dropped also kills a process that the stand-in started.
#[test]
fn drop_kills_descendants() {
    block_on(async {
        let session = fake().spawn().await.unwrap();
        let port = session.tcl_port();
        let grandchild = start_grandchild(&session).await;

        drop(session);

        wait_until("the process is gone", || !accepts(port)).await;
        wait_until("the grandchild is gone", || !accepts(grandchild)).await;
    });
}

/// A clean stop also removes a process that the stand-in started.
#[test]
fn shutdown_kills_descendants() {
    block_on(async {
        let session = fake().spawn().await.unwrap();
        let grandchild = start_grandchild(&session).await;

        assert_eq!(session.shutdown().await.unwrap().code(), Some(0));

        wait_until("the grandchild is gone", || !accepts(grandchild)).await;
    });
}

/// Two sessions at the same time get different ports and different processes.
#[test]
fn two_sessions() {
    block_on(async {
        let builder = fake();
        let first = builder.spawn().await.unwrap();
        let second = builder.spawn().await.unwrap();

        assert_ne!(first.tcl_port(), second.tcl_port());
        assert_ne!(first.pid(), second.pid());

        let mut client = second.tcl().await.unwrap();
        assert_eq!(client.execute_raw("second").await.unwrap(), "second");

        assert!(first.shutdown().await.unwrap().success());
        assert!(accepts(second.tcl_port()), "the other session still runs");
        assert!(second.shutdown().await.unwrap().success());
    });
}

/// A fixed Tcl port that another process uses gives the typed error.
#[test]
fn fixed_port_in_use() {
    block_on(async {
        let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();

        let error = fake().tcl_port(port).spawn().await.unwrap_err();

        let Error::PortUnavailable {
            service,
            port: reported,
            status,
            log,
        } = &error
        else {
            panic!("unexpected error: {error}");
        };
        assert_eq!(*service, Service::Tcl);
        assert_eq!(*reported, port);
        assert_eq!(status.code(), Some(1));
        assert!(log.iter().any(|line| line.text().contains("couldn't bind")));
    });
}

/// The log lines reach the consumer from the first line, and the tail has them too.
#[test]
fn log_lines_reach_the_consumer() {
    block_on(async {
        let session = fake().spawn().await.unwrap();
        let mut lines = session.log_lines();

        let first = lines.next().await.unwrap();
        assert!(first.text().starts_with("Open On-Chip Debugger"), "{first}");
        assert_eq!(first.stream(), LogStream::Stderr);

        let second = lines.next().await.unwrap();
        let expected = format!(
            "Info : Listening on port {} for tcl connections",
            session.tcl_port()
        );
        assert_eq!(second.text(), expected);
        assert_eq!(lines.dropped(), 0);

        let tail = session.log_tail();
        assert_eq!(tail[0], first);
        assert_eq!(tail[1], second);

        // The queue closes when the process is gone.
        session.shutdown().await.unwrap();
        while lines.next().await.is_some() {}
    });
}

/// A process that writes much more than a pipe holds becomes ready when nobody reads
/// the lines. The tail and the queue stay inside their limits.
#[test]
fn log_flood_does_not_block() {
    block_on(async {
        let session = fake_with("flood").spawn().await.unwrap();
        let mut lines = session.log_lines();

        let tail = session.log_tail();
        let bytes: usize = tail.iter().map(|line| line.text().len()).sum();
        assert!(tail.len() <= TAIL_LINES, "{} lines", tail.len());
        assert!(bytes <= TAIL_BYTES, "{bytes} bytes");
        // No check that the port line is in the tail: the reader reads both pipes at
        // the same time, so lines of the standard output can come after the port line
        // and push it out of the tail (seen once on Windows, #118).

        assert!(lines.dropped() > 0, "the queue lost its oldest lines");
        let queued = std::iter::from_fn(|| lines.try_next()).count();
        assert!(queued <= QUEUE_LINES, "{queued} lines");
        assert!(queued > 0);

        assert!(session.shutdown().await.unwrap().success());
    });
}
