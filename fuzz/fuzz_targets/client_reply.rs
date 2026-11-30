//! Fuzz target for the replies of wrapped commands.
//!
//! Input: one control byte for the [`ReplayStream`], then the bytes that OpenOCD sends as
//! replies. The target runs `TclClient::execute` for each reply. Thus it reaches the code
//! that splits a reply into the return code and the text.

#![no_main]

use futures_lite::future::block_on;
use libfuzzer_sys::fuzz_target;
use openocd::tcl::{Error, TclClient};
use openocd_fuzz::{ReplayStream, split_frames};

fuzz_target!(|data: &[u8]| check(data));

/// Runs one command for each reply in `data` and makes sure that each result is correct.
fn check(data: &[u8]) {
    let Some((control, wire)) = data.split_first() else {
        return;
    };

    let mut client = TclClient::new(ReplayStream::new(*control, wire.to_vec()));
    let (frames, _) = split_frames(wire);

    for frame in frames {
        check_result(&block_on(client.execute("version")), frame);
        assert!(!client.is_poisoned(), "a complete reply does not poison");
    }

    let end = block_on(client.execute("version"));

    assert!(matches!(end, Err(Error::Disconnected)), "{end:?}");
    assert!(client.is_poisoned(), "the end of the stream poisons");
}

/// Compares `result` with `frame`, the bytes that the stream holds for one reply.
///
/// The model is the documented reply format: a return code, one space, and the text. The
/// codes 0 and 2 give the text. Each other code gives a command error. A reply without a
/// return code comes back complete as a protocol error.
fn check_result(result: &Result<String, Error>, frame: &[u8]) {
    let correct = match (result, std::str::from_utf8(frame).map(code_and_text)) {
        (Ok(text), Ok(Some((0 | 2, expected)))) => text == expected,
        (Err(Error::Command { code, message }), Ok(Some((expected, text)))) => {
            *code == expected && message == text && expected != 0 && expected != 2
        }
        (Err(Error::Protocol(raw)), Ok(None)) => frame == raw.as_bytes(),
        (Err(Error::InvalidUtf8(_)), Err(_)) => true,
        _ => false,
    };

    assert!(correct, "wrong result for the frame {frame:?}: {result:?}");
}

/// Splits `reply` at the first space into the return code and the text.
///
/// Returns `None` when the reply has no space or does not start with a number.
fn code_and_text(reply: &str) -> Option<(i32, &str)> {
    let (code, text) = reply.split_once(' ')?;

    Some((code.parse().ok()?, text))
}
