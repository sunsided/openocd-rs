//! Property tests for the command connection.

use futures_lite::future::block_on;
use proptest::collection::vec;
use proptest::prelude::*;

use super::*;
use crate::tcl::props::{config, cuts, poll_limited, scripted};

/// One request of a sequence: the text of its reply, and the number of polls after which
/// the caller drops it. `None` means that the caller waits for the reply.
type Request = (String, Option<usize>);

/// Makes sequences of requests. The caller drops a part of them.
fn requests() -> impl Strategy<Value = Vec<Request>> {
    let dropped_after = prop_oneof![Just(None), (1_usize..=3).prop_map(Some)];

    vec((r"[^\x1a]{0,12}", dropped_after), 0..8)
}

/// Returns the reply of request `index`. The index makes each reply different.
fn reply(index: usize, text: &str) -> String {
    format!("{index}:{text}")
}

/// Returns the bytes that OpenOCD sends: one reply for each request and for a last request.
fn wire(requests: &[Request]) -> Vec<u8> {
    let mut wire = Vec::new();

    for (index, (text, _)) in requests.iter().enumerate() {
        wire.extend_from_slice(reply(index, text).as_bytes());
        wire.push(TERMINATOR);
    }

    wire.extend_from_slice(b"last");
    wire.push(TERMINATOR);

    wire
}

proptest! {
    #![proptest_config(config(128))]

    /// Each request that completes gets its own reply, for each set of dropped requests.
    ///
    /// The stream never blocks a write, thus each dropped request is fully written.
    #[test]
    fn completed_requests_get_their_reply(requests in requests(), cuts in cuts()) {
        let mut client = TclClient::new(scripted(&wire(&requests), &cuts));

        for (index, (text, dropped_after)) in requests.iter().enumerate() {
            let request = client.execute_raw("version");
            let outcome = match dropped_after {
                Some(polls) => poll_limited(request, *polls),
                None => Some(block_on(request)),
            };

            if let Some(result) = outcome {
                prop_assert_eq!(result.unwrap(), reply(index, text));
            }

            prop_assert!(!client.is_poisoned());
        }

        prop_assert_eq!(block_on(client.execute_raw("version")).unwrap(), "last");
        prop_assert!(!client.is_poisoned());
    }
}
