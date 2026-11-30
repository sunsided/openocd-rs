//! Fuzz target for the frame reader.
//!
//! Input: one control byte for the [`ReplayStream`], one byte for the frame limit, then
//! the bytes of the stream. The target reads replies until the stream ends and compares
//! each result with a split of the bytes at the terminator.

#![no_main]

use futures_lite::future::block_on;
use libfuzzer_sys::fuzz_target;
use openocd::tcl::{Error, TclClient};
use openocd_fuzz::{ReplayStream, split_frames};

fuzz_target!(|data: &[u8]| check(data));

/// Reads all replies from the stream in `data` and makes sure that each one is correct.
fn check(data: &[u8]) {
    let [control, limit, wire @ ..] = data else {
        return;
    };

    let max_frame = usize::from(*limit);
    let stream = ReplayStream::new(*control, wire.to_vec());
    let mut client = TclClient::with_max_frame(stream, max_frame);
    let (frames, tail) = split_frames(wire);

    for frame in frames {
        if !check_reply(&mut client, frame, max_frame) {
            return;
        }
    }

    let end = block_on(client.execute_raw("version"));

    if tail.len() > max_frame {
        assert!(matches!(end, Err(Error::FrameTooLarge { .. })), "{end:?}");
    } else {
        assert!(matches!(end, Err(Error::Disconnected)), "{end:?}");
    }

    assert!(client.is_poisoned(), "the end of the stream poisons");
}

/// Reads one reply and compares it with `frame`, the bytes that the stream holds for it.
///
/// Returns `false` when the frame is above the limit. The client is then poisoned.
fn check_reply(client: &mut TclClient<ReplayStream>, frame: &[u8], max_frame: usize) -> bool {
    let reply = block_on(client.execute_raw("version"));

    if frame.len() > max_frame {
        assert!(
            matches!(reply, Err(Error::FrameTooLarge { limit }) if limit == max_frame),
            "{reply:?}"
        );
        assert!(client.is_poisoned(), "an oversize frame poisons");

        return false;
    }

    let correct = match (&reply, std::str::from_utf8(frame)) {
        (Ok(reply), Ok(text)) => reply == text,
        (Err(Error::InvalidUtf8(_)), Err(_)) => true,
        _ => false,
    };

    assert!(correct, "wrong result for the frame {frame:?}: {reply:?}");
    assert!(!client.is_poisoned(), "a complete frame does not poison");

    true
}
