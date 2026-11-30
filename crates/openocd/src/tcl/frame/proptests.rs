//! Property tests for the frame layer.

use futures_lite::future::block_on;
use proptest::collection::vec;
use proptest::prelude::*;

use super::*;
use crate::tcl::props::{config, cuts, poll_limited, scripted};
use crate::tcl::script::ScriptedStream;

/// Makes a byte that is not the terminator.
fn payload_byte() -> impl Strategy<Value = u8> {
    any::<u8>().prop_map(|byte| if byte == TERMINATOR { 0 } else { byte })
}

/// Makes a frame payload. Some payloads are longer than one read chunk.
fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        9 => vec(payload_byte(), 0..48),
        1 => vec(payload_byte(), 4000..9000),
    ]
}

/// Makes the payloads of a sequence of frames.
fn payloads() -> impl Strategy<Value = Vec<Vec<u8>>> {
    vec(payload(), 0..6)
}

/// Returns the bytes that [`write_frame`] writes for `payloads`.
fn wire(payloads: &[Vec<u8>]) -> Vec<u8> {
    let mut stream = ScriptedStream::default();

    for payload in payloads {
        block_on(write_frame(&mut stream, payload)).unwrap();
    }

    stream.written
}

/// The parts of a stream that holds a frame above the limit.
#[derive(Debug)]
struct Oversize {
    /// The frame limit of the reader.
    max_frame: usize,
    /// Payloads of the frames before the oversize frame. Each one is in the limit.
    good: Vec<Vec<u8>>,
    /// The payload of the oversize frame.
    large: Vec<u8>,
    /// `true` when the oversize frame has a terminator.
    terminated: bool,
}

impl Oversize {
    /// Returns the bytes of the stream.
    fn wire(&self) -> Vec<u8> {
        let mut wire = wire(&self.good);
        wire.extend_from_slice(&self.large);

        if self.terminated {
            wire.push(TERMINATOR);
        }

        wire
    }
}

/// Largest number of bytes by which an oversize frame is above the limit: three read chunks.
const LARGEST_EXCESS: usize = READ_CHUNK.saturating_mul(3);

/// Makes streams with a small frame limit and a frame of up to three read chunks above it.
fn oversize() -> impl Strategy<Value = Oversize> {
    (0_usize..64)
        .prop_flat_map(|max_frame| {
            (
                Just(max_frame),
                vec(vec(payload_byte(), 0..=max_frame), 0..4),
                vec(
                    payload_byte(),
                    max_frame.saturating_add(1)..max_frame.saturating_add(LARGEST_EXCESS),
                ),
                any::<bool>(),
            )
        })
        .prop_map(|(max_frame, good, large, terminated)| Oversize {
            max_frame,
            good,
            large,
            terminated,
        })
}

/// Makes sure that the buffer of `reader` is in the documented bound.
///
/// The length is at most the limit and one read chunk. The capacity is at most two times
/// that value, because a vector grows by a factor of two.
fn assert_bounded(reader: &FrameReader) -> Result<(), TestCaseError> {
    let bound = reader.max_frame.saturating_add(READ_CHUNK);

    prop_assert!(reader.buffer.len() <= bound);
    prop_assert!(reader.buffer.capacity() <= bound.saturating_mul(2));

    Ok(())
}

proptest! {
    #![proptest_config(config(128))]

    /// Frames come back complete and in order for each split of the bytes into reads.
    #[test]
    fn frames_do_not_depend_on_the_chunks(payloads in payloads(), cuts in cuts()) {
        let mut stream = scripted(&wire(&payloads), &cuts);
        let mut reader = FrameReader::new(DEFAULT_MAX_FRAME);

        for payload in &payloads {
            let frame = block_on(reader.read_frame(&mut stream)).unwrap();

            prop_assert_eq!(frame.as_ref(), Some(payload));
        }

        prop_assert!(block_on(reader.read_frame(&mut stream)).unwrap().is_none());
    }

    /// A frame above the limit is refused for each split, and the buffer stays bounded.
    #[test]
    fn oversize_frame_is_refused(oversize in oversize(), cuts in cuts()) {
        let mut stream = scripted(&oversize.wire(), &cuts);
        let mut reader = FrameReader::new(oversize.max_frame);

        for payload in &oversize.good {
            let frame = block_on(reader.read_frame(&mut stream)).unwrap();

            prop_assert_eq!(frame.as_ref(), Some(payload));
            assert_bounded(&reader)?;
        }

        let refused = block_on(reader.read_frame(&mut stream));
        let limit = match refused {
            Err(Error::FrameTooLarge { limit }) => Some(limit),
            _ => None,
        };

        prop_assert_eq!(limit, Some(oversize.max_frame));
        assert_bounded(&reader)?;
    }

    /// A read that the caller drops after some polls loses no bytes.
    #[test]
    fn dropped_reads_lose_no_bytes(
        payloads in payloads(),
        cuts in cuts(),
        polls in vec(1_usize..=4, 1..16),
    ) {
        let mut stream = scripted(&wire(&payloads), &cuts);
        let mut reader = FrameReader::new(DEFAULT_MAX_FRAME);
        let mut polls = polls.iter().cycle();
        let mut frames = Vec::new();

        loop {
            let budget = polls.next().copied().unwrap_or(1);

            match poll_limited(reader.read_frame(&mut stream), budget) {
                None => {}
                Some(Ok(Some(frame))) => frames.push(frame),
                Some(Ok(None)) => break,
                Some(Err(error)) => prop_assert!(false, "{error}"),
            }
        }

        prop_assert_eq!(frames, payloads);
    }
}
