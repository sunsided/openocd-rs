//! Property tests for the ITM decoder.

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

use super::*;

/// Makes a stimulus port write: a port and 1, 2 or 4 bytes.
fn write() -> impl Strategy<Value = StimulusWrite> {
    (0..PORTS, prop_oneof![Just(1_usize), Just(2), Just(4)])
        .prop_flat_map(|(port, length)| (Just(port), vec(any::<u8>(), length)))
        .prop_map(|(port, data)| StimulusWrite::new(port, &data).unwrap())
}

/// Makes a packet that is not a stimulus port write: a complete one, so that the next
/// header follows it.
fn other_packet() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        Just(vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x80]),
        Just(vec![0x70]),
        (1_u8..7).prop_map(|ts| vec![ts << 4]),
        (0_u8..4, vec(0x80_u8..=0xFF, 0..4), 0_u8..0x80).prop_map(|(tc, mut more, last)| {
            let mut packet = vec![0xC0 | (tc << 4)];
            packet.append(&mut more);
            packet.push(last);
            packet
        }),
        (vec(0x80_u8..=0xFF, 0..5), 0_u8..0x80).prop_map(|(mut more, last)| {
            let mut packet = vec![0xB4];
            packet.append(&mut more);
            packet.push(last);
            packet
        }),
        (
            0_u8..32,
            prop_oneof![Just(1_u8), Just(2), Just(3)],
            vec(any::<u8>(), 4)
        )
            .prop_map(|(id, size, payload)| {
                let length = if size == 3 { 4 } else { usize::from(size) };
                let mut packet = vec![(id << 3) | 0b100 | size];
                packet.extend_from_slice(&payload[..length]);
                packet
            }),
    ]
}

/// A write, or another packet between the writes.
#[derive(Debug, Clone)]
enum Item {
    /// A stimulus port write.
    Write(StimulusWrite),
    /// The bytes of another packet.
    Other(Vec<u8>),
}

/// Makes a stream item.
fn item() -> impl Strategy<Value = Item> {
    prop_oneof![
        3 => write().prop_map(Item::Write),
        1 => other_packet().prop_map(Item::Other),
    ]
}

/// Decodes `bytes` in the pieces that the split points `cuts` give.
fn decode_split(bytes: &[u8], cuts: &[Index]) -> (Vec<StimulusWrite>, ItmDecoder) {
    let mut points: Vec<usize> = cuts
        .iter()
        .map(|cut| cut.index(bytes.len().saturating_add(1)))
        .collect();
    points.sort_unstable();

    let mut decoder = ItmDecoder::new();
    let mut writes = Vec::new();
    let mut start = 0;

    for point in points {
        decoder.push(&bytes[start..point], &mut writes);
        start = point;
    }

    decoder.push(&bytes[start..], &mut writes);

    (writes, decoder)
}

proptest! {
    /// Each split of each byte stream gives the same writes and the same counts as one
    /// push. Thus no input panics, and the state between pushes is complete.
    #[test]
    fn splits_do_not_change_the_result(
        bytes in vec(any::<u8>(), 0..512),
        cuts in vec(any::<Index>(), 0..16),
    ) {
        let (whole, whole_decoder) = decode_split(&bytes, &[]);
        let (split, split_decoder) = decode_split(&bytes, &cuts);

        prop_assert_eq!(whole, split);
        prop_assert_eq!(whole_decoder, split_decoder);
    }

    /// Encoded writes with other packets between them decode to the same writes.
    #[test]
    fn encoded_writes_round_trip(
        items in vec(item(), 0..64),
        cuts in vec(any::<Index>(), 0..8),
    ) {
        let mut bytes = Vec::new();
        let mut expected = Vec::new();

        for item in &items {
            match item {
                Item::Write(write) => {
                    bytes.extend_from_slice(&write.encode());
                    expected.push(*write);
                }
                Item::Other(packet) => bytes.extend_from_slice(packet),
            }
        }

        let (writes, decoder) = decode_split(&bytes, &cuts);

        prop_assert_eq!(writes, expected);
        prop_assert!(decoder.is_idle(), "a packet is pending");
    }
}
