//! Property tests for the notification parser.

use std::fmt::Write;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

use super::*;

/// Makes a payload token: one or more characters, none of them whitespace.
fn token() -> impl Strategy<Value = String> {
    r"\S{1,24}"
}

/// Returns the hexadecimal text of `bytes`, in upper case when `upper` is `true`.
fn encode_hex(bytes: &[u8], upper: bool) -> String {
    let mut hex = String::new();

    for byte in bytes {
        if upper {
            write!(hex, "{byte:02X}").unwrap();
        } else {
            write!(hex, "{byte:02x}").unwrap();
        }
    }

    hex
}

proptest! {
    /// Each text gives a notification. Unknown text is kept without changes.
    #[test]
    fn parse_accepts_each_text(text in any::<String>()) {
        if let Notification::Unknown(raw) = parse(&text) {
            prop_assert_eq!(raw, text);
        }
    }

    /// A well-formed frame of each text type gives its variant with the payload token.
    #[test]
    fn parse_keeps_the_token(token in token()) {
        prop_assert_eq!(
            parse(&format!("type target_event event {token}\r\n")),
            Notification::TargetEvent(token.clone())
        );
        prop_assert_eq!(
            parse(&format!("type target_state state {token}\r\n")),
            Notification::TargetState(token.clone())
        );
        prop_assert_eq!(
            parse(&format!("type target_reset mode {token}\r\n")),
            Notification::TargetReset(token)
        );
    }

    /// A well-formed trace frame gives the bytes, for each letter case and length.
    #[test]
    fn parse_decodes_trace_data(bytes in vec(any::<u8>(), 0..64), upper in any::<bool>()) {
        let text = format!("type target_trace data {}\r\n", encode_hex(&bytes, upper));

        prop_assert_eq!(parse(&text), Notification::Trace(bytes));
    }

    /// Hexadecimal text of each letter case decodes to the bytes that it was made from.
    #[test]
    fn decode_hex_round_trip(bytes in vec(any::<u8>(), 0..64), upper in any::<bool>()) {
        prop_assert_eq!(decode_hex(&encode_hex(&bytes, upper)), Some(bytes));
    }

    /// Text with an odd number of hexadecimal digits is refused.
    #[test]
    fn decode_hex_refuses_odd_length(bytes in vec(any::<u8>(), 0..64), digit in "[0-9a-fA-F]") {
        let hex = encode_hex(&bytes, false) + &digit;

        prop_assert_eq!(decode_hex(&hex), None);
    }

    /// Text with one character that is not a hexadecimal digit is refused.
    #[test]
    fn decode_hex_refuses_other_characters(
        bytes in vec(any::<u8>(), 1..64),
        position in any::<Index>(),
        other in any::<char>().prop_filter("not a digit", |c| !c.is_ascii_hexdigit()),
    ) {
        let mut characters: Vec<char> = encode_hex(&bytes, false).chars().collect();
        let position = position.index(characters.len());
        characters[position] = other;
        let hex: String = characters.into_iter().collect();

        prop_assert_eq!(decode_hex(&hex), None);
    }
}
