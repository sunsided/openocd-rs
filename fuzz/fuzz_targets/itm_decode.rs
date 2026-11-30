//! Fuzz target for the ITM decoder.
//!
//! Input: one control byte, then the trace bytes. The control byte selects the size of
//! the pieces (1 to 256 bytes) in which the bytes reach the decoder. The target compares
//! the result with one push of all bytes, and checks the bounds of each write.

#![no_main]

use libfuzzer_sys::fuzz_target;
use openocd::itm::{ItmDecoder, PORTS, StimulusWrite};

fuzz_target!(|data: &[u8]| {
    if let Some((control, trace)) = data.split_first() {
        check(usize::from(*control).saturating_add(1), trace);
    }
});

/// Decodes `trace` in one piece and in pieces of `piece` bytes, and compares the results.
fn check(piece: usize, trace: &[u8]) {
    let (whole, whole_decoder) = decode(trace.chunks(trace.len().max(1)));
    let (split, split_decoder) = decode(trace.chunks(piece));

    assert_eq!(whole, split, "the pieces changed the writes");
    assert_eq!(whole_decoder, split_decoder, "the pieces changed the state");

    let payload = whole
        .iter()
        .fold(0_usize, |sum, write| sum.saturating_add(write.data().len()));
    let bytes = u64::try_from(trace.len()).unwrap_or(u64::MAX);

    assert!(payload <= trace.len(), "more payload than input");
    assert!(
        whole_decoder.skipped() <= bytes,
        "more skipped bytes than input"
    );

    for write in &whole {
        assert!(write.port() < PORTS, "port {}", write.port());
        assert!(
            matches!(write.data().len(), 1 | 2 | 4),
            "length {}",
            write.data().len()
        );
        assert_eq!(
            StimulusWrite::new(write.port(), write.data()).as_ref(),
            Some(write),
            "the write does not round-trip"
        );
    }
}

/// Pushes each piece to a new decoder. Returns the writes and the decoder.
fn decode<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> (Vec<StimulusWrite>, ItmDecoder) {
    let mut decoder = ItmDecoder::new();
    let mut writes = Vec::new();

    for piece in pieces {
        decoder.push(piece, &mut writes);
    }

    (writes, decoder)
}
