//! Shared strategies and helpers for the property tests.

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use proptest::collection::vec;
use proptest::prelude::*;

use super::script::ScriptedStream;

/// One scripted read: the largest number of bytes that it returns, and `true` when the
/// stream is pending one time before it.
pub(crate) type Cut = (usize, bool);

/// Returns the test configuration with `cases` cases for each property.
///
/// The environment variable `PROPTEST_CASES` has priority, thus `task test:prop` can raise
/// the count of each property.
pub(crate) fn config(cases: u32) -> ProptestConfig {
    if std::env::var_os("PROPTEST_CASES").is_some() {
        ProptestConfig::default()
    } else {
        ProptestConfig::with_cases(cases)
    }
}

/// Makes read plans. Most reads are short. Some reads are longer than the read buffer of
/// the frame reader.
pub(crate) fn cuts() -> impl Strategy<Value = Vec<Cut>> {
    let len = prop_oneof![8 => 1_usize..=16, 1 => 17_usize..=6000];

    vec((len, any::<bool>()), 0..24)
}

/// Makes a stream that returns `wire` in the reads that `cuts` gives, then ends.
///
/// The plan starts again from its first read when it is used up. An empty plan gives all
/// bytes in one read.
pub(crate) fn scripted(wire: &[u8], cuts: &[Cut]) -> ScriptedStream {
    let mut stream = ScriptedStream::default();
    let mut plan = cuts.iter().cycle();
    let mut rest = wire;

    while !rest.is_empty() {
        let (len, pending) = plan.next().copied().unwrap_or((rest.len(), false));
        let (head, tail) = rest.split_at(len.min(rest.len()));

        if pending {
            stream.push_pending();
        }

        stream.push_data(head);
        rest = tail;
    }

    stream
}

/// Polls `future` at most `polls` times, then drops it.
///
/// Returns `None` when the future is still pending after the last poll.
pub(crate) fn poll_limited<F: Future>(future: F, polls: usize) -> Option<F::Output> {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());

    for _ in 0..polls {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return Some(output);
        }
    }

    None
}
