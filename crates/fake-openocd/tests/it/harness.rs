//! The test helpers of `openocd::control::harness`, with the stand-in in the place of
//! OpenOCD.
//!
//! The stand-in does not understand the commands that the typed client sends. Thus the
//! tests here send raw commands. The tests of the trait methods use scripted replies and
//! are in the package `openocd`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use futures_lite::future::block_on;
use openocd::control::harness::{wait_for_log_marker, with_target};
use openocd::process::{Error, LogLine, LogStream, Session};

use super::lifecycle::{PATIENCE, SHORT, accepts, assert_send, fake, fake_with, wait_until};

/// Makes the stand-in write `text` as one line to its log.
async fn write_log(session: &Session, text: &str) {
    let mut client = session.tcl().await.unwrap();

    client
        .execute_raw(&format!("fake log {text}"))
        .await
        .unwrap();
}

/// The test gets a target on a ready session, its value comes back, and the OpenOCD
/// instance is stopped after that.
#[test]
fn test_runs_and_instance_stops() {
    block_on(async {
        let port = assert_send(with_target(&fake(), async |target, session| {
            let reply = target.client().tcl().execute_raw("ping").await.unwrap();
            assert_eq!(reply, "ping");

            session.tcl_port()
        }))
        .await
        .unwrap();

        wait_until("the instance is gone", || !accepts(port)).await;
    });
}

/// A test that returns an error value still stops the OpenOCD instance, and the error
/// value comes back.
#[test]
fn error_value_still_stops_the_instance() {
    block_on(async {
        let port = AtomicU16::new(0);

        let result = with_target(&fake(), async |_target, session| {
            port.store(session.tcl_port(), Ordering::Relaxed);

            Err::<(), &str>("the firmware reported a failure")
        })
        .await
        .unwrap();

        assert_eq!(result, Err("the firmware reported a failure"));
        wait_until("the instance is gone", || {
            !accepts(port.load(Ordering::Relaxed))
        })
        .await;
    });
}

/// A test that panics still leaves no OpenOCD instance behind.
#[test]
fn panic_still_stops_the_instance() {
    let port = AtomicU16::new(0);

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        block_on(with_target(&fake(), async |_target, session| {
            port.store(session.tcl_port(), Ordering::Relaxed);

            panic!("the test body fails on purpose");
        }))
    }));

    assert!(outcome.is_err(), "the panic reaches the caller");
    let port = port.load(Ordering::Relaxed);
    assert_ne!(port, 0, "the test body ran");
    block_on(wait_until("the instance is gone", || !accepts(port)));
}

/// When OpenOCD does not start, the error comes back and the test does not run.
#[test]
fn start_failure_does_not_run_the_test() {
    block_on(async {
        let ran = AtomicBool::new(false);

        let result = with_target(&fake_with("exit-early"), async |_target, _session| {
            ran.store(true, Ordering::Relaxed);
        })
        .await;

        assert!(matches!(result, Err(Error::ExitedBeforeReady { .. })));
        assert!(!ran.load(Ordering::Relaxed), "the test body did not run");
    });
}

/// The wait returns the line with the marker, also when the line arrived before the
/// wait started. A second wait does not see the lines that the first one read.
#[test]
fn marker_is_found() {
    block_on(async {
        with_target(&fake(), async |_target, session| {
            write_log(session, "boot").await;
            write_log(session, "TEST OK: 3 passed").await;
            write_log(session, "second marker").await;

            let line = wait_for_log_marker(session, "TEST OK", PATIENCE)
                .await
                .unwrap();
            assert_eq!(line.text(), "TEST OK: 3 passed");
            assert_eq!(line.stream(), LogStream::Stderr);

            let line = wait_for_log_marker(session, "second", PATIENCE)
                .await
                .unwrap();
            assert_eq!(line.text(), "second marker");

            let again = wait_for_log_marker(session, "boot", SHORT).await;
            assert!(again.is_err(), "the first wait removed the line");
        })
        .await
        .unwrap();
    });
}

/// A marker that does not come ends the wait at the time limit. The error has the
/// lines that the wait read.
#[test]
fn marker_timeout_returns_the_lines() {
    block_on(async {
        with_target(&fake(), async |_target, session| {
            write_log(session, "TEST FAILED: 1 failed").await;

            let error = wait_for_log_marker(session, "TEST OK", SHORT)
                .await
                .unwrap_err();

            assert!(!error.closed);
            assert!(
                error
                    .lines
                    .iter()
                    .any(|line| line.text().contains("TEST FAILED")),
                "{error}"
            );
            assert!(
                error
                    .lines
                    .iter()
                    .any(|line| line.text().contains("for tcl connections")),
                "{error}"
            );
            assert!(error.to_string().starts_with("the time limit ended"));
        })
        .await
        .unwrap();
    });
}

/// When OpenOCD ends before the marker, the wait ends before its time limit. The error
/// has the lines up to the end of the log.
#[test]
fn marker_wait_ends_when_the_log_closes() {
    block_on(async {
        with_target(&fake(), async |_target, session| {
            write_log(session, "alpha").await;
            write_log(session, "beta").await;
            // The stand-in ends before the reply is complete on some runs.
            drop(session.tcl().await.unwrap().execute_raw("shutdown").await);

            let error = wait_for_log_marker(session, "never written", PATIENCE)
                .await
                .unwrap_err();
            let texts: Vec<&str> = error.lines.iter().map(LogLine::text).collect();

            assert!(error.closed);
            assert!(
                texts.ends_with(&["alpha", "beta", "shutdown command invoked"]),
                "{texts:?}"
            );
        })
        .await
        .unwrap();
    });
}
