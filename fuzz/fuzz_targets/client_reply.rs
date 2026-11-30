//! Fuzz target for the replies of wrapped commands.
//!
//! Input: one control byte for the [`ReplayStream`], then the bytes that OpenOCD sends as
//! replies. The target runs `TclClient::execute` for each reply. Thus it reaches the code
//! that splits a reply into the return code and the text.

#![no_main]

use futures_lite::future::block_on;
use libfuzzer_sys::fuzz_target;
use openocd::tcl::{Error, TclClient, parse_list};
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
/// codes 0 and 2 give the text. Each other code has the `errorCode` word and one space
/// before the text, and gives a command error. A reply without a return code, or a
/// failure without the word, comes back complete as a protocol error.
fn check_result(result: &Result<String, Error>, frame: &[u8]) {
    let correct = match (result, std::str::from_utf8(frame).map(code_and_text)) {
        (Ok(text), Ok(Some((0 | 2, expected)))) => text == expected,
        (_, Ok(Some((0 | 2, _)))) => false,
        (
            Err(Error::Command {
                code,
                error_code,
                message,
            }),
            Ok(Some((expected, text))),
        ) => *code == expected && is_split(text, error_code, message),
        (Err(Error::Protocol(raw)), Ok(Some((_, text)))) => {
            frame == raw.as_bytes() && simple_split(text).is_none()
        }
        (Err(Error::Protocol(raw)), Ok(None)) => frame == raw.as_bytes(),
        (Err(Error::InvalidUtf8(_)), Err(_)) => true,
        _ => false,
    };

    assert!(correct, "wrong result for the frame {frame:?}: {result:?}");
}

/// Reports if `<errorCode> <text>` in `text` gives `error_code` and `message`.
///
/// A word without escapes and braces must give exactly its own split. For each other
/// word, the text before the message must be one list element with the value
/// `error_code`.
fn is_split(text: &str, error_code: &str, message: &str) -> bool {
    if let Some((word, rest)) = simple_split(text) {
        return error_code == word && message == rest;
    }

    let Some(prefix) = text
        .strip_suffix(message)
        .and_then(|prefix| prefix.strip_suffix(' '))
    else {
        return false;
    };

    !prefix.starts_with([' ', '\t', '\n', '\r', '\x0b', '\x0c'])
        && parse_list(prefix).is_ok_and(|elements| elements == [error_code])
}

/// Splits `<word> <text>` for a simple word: letters, digits and `_:+-.`, or braces
/// around text without braces and backslashes.
///
/// Returns the value of the word and the text.
fn simple_split(text: &str) -> Option<(&str, &str)> {
    if let Some(braced) = text.strip_prefix('{') {
        let (word, rest) = braced.split_once('}')?;

        if word.contains(['\\', '{']) {
            return None;
        }

        return Some((word, rest.strip_prefix(' ')?));
    }

    let (word, rest) = text.split_once(' ')?;
    let simple = |character: char| character.is_ascii_alphanumeric() || "_:+-.".contains(character);

    (!word.is_empty() && word.chars().all(simple)).then_some((word, rest))
}

/// Splits `reply` at the first space into the return code and the text.
///
/// Returns `None` when the reply has no space or does not start with a number.
fn code_and_text(reply: &str) -> Option<(i32, &str)> {
    let (code, text) = reply.split_once(' ')?;

    Some((code.parse().ok()?, text))
}
