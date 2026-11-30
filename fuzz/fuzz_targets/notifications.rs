//! Fuzz target for the notification connection and its parser.
//!
//! Input: one control byte for the [`ReplayStream`], then the bytes that OpenOCD sends
//! after it accepted the subscription. The target reads notifications until the stream
//! ends and compares each result with a split of the bytes at the terminator.

#![no_main]

use futures_lite::future::block_on;
use libfuzzer_sys::fuzz_target;
use openocd::tcl::{Error, Notification, Notifications};
use openocd_fuzz::{ReplayStream, TERMINATOR, split_frames};

fuzz_target!(|data: &[u8]| check(data));

/// Reads all notifications from the stream in `data` and makes sure that each one is
/// correct.
fn check(data: &[u8]) {
    let Some((control, wire)) = data.split_first() else {
        return;
    };

    // The empty first frame is the reply that accepts the subscription.
    let mut replay = vec![TERMINATOR];
    replay.extend_from_slice(wire);

    let stream = ReplayStream::new(*control, replay);
    let subscription = block_on(Notifications::subscribe(stream));
    assert!(subscription.is_ok(), "the subscription failed");
    let Ok(mut notifications) = subscription else {
        return;
    };

    let (frames, tail) = split_frames(wire);

    for frame in frames {
        check_notification(&block_on(notifications.next()), frame);
    }

    let end = block_on(notifications.next());

    if tail.is_empty() {
        assert!(matches!(end, Ok(None)), "{end:?}");
    } else {
        assert!(matches!(end, Err(Error::Disconnected)), "{end:?}");
    }
}

/// Compares `result` with `frame`, the bytes that the stream holds for one notification.
fn check_notification(result: &Result<Option<Notification>, Error>, frame: &[u8]) {
    let correct = match (result, std::str::from_utf8(frame)) {
        // Unknown text stays as it is.
        (Ok(Some(Notification::Unknown(raw))), Ok(text)) => raw == text,
        (Ok(Some(_)), Ok(_)) | (Err(Error::InvalidUtf8(_)), Err(_)) => true,
        _ => false,
    };

    assert!(correct, "wrong result for the frame {frame:?}: {result:?}");
}
